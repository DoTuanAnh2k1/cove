<script lang="ts">
  import { openExternal } from '$lib/api';
  import AnchoredPopover from '$lib/components/AnchoredPopover.svelte';
  import { emailAuth, emailMessageView, linkMismatch } from '$lib/email';
  import { buildEmailDocument } from '$lib/emailHtml';
  import { imagesAllowed, mailPrefs, shownImages } from '$lib/mailPrefs.svelte';
  import type { Message } from '$lib/types';

  interface Props {
    msg: Message;
    html?: string | null;
    plain: string;
  }

  let { msg, html = null, plain }: Props = $props();

  /** How far outside the reading pane a mail keeps its frame. */
  const FRAME_MARGIN = '2000px 0px';

  let height = $state(96);
  let near = $state(true);
  /** A link whose text names another host, waiting to be confirmed. */
  let asking = $state<{ href: string; host: string; anchor: HTMLElement } | null>(null);

  const blockRemoteImages = $derived(!imagesAllowed(msg));
  const emailDocument = $derived(html ? buildEmailDocument(html, blockRemoteImages) : null);
  const sender = $derived(emailMessageView(msg).from[0]?.email.toLowerCase() ?? '');
  const trustableSender = $derived(
    !!sender && emailAuth(msg)?.dmarc !== 'fail' && msg.metadata?.email_self_spoof !== true
  );

  function alwaysShow() {
    if (!mailPrefs.imageSenders.includes(sender)) mailPrefs.imageSenders = [...mailPrefs.imageSenders, sender];
    mailPrefs.onallowsender?.(sender);
  }

  /** Stands in for the link inside the frame, so the popover opens beside it. */
  function besideLink(frame: HTMLIFrameElement, link: Element): HTMLElement {
    return {
      getBoundingClientRect: () => {
        const outer = frame.getBoundingClientRect();
        const inner = link.getBoundingClientRect();
        return new DOMRect(outer.left + inner.left, outer.top + inner.top, inner.width, inner.height);
      },
      contains: () => false,
    } as unknown as HTMLElement;
  }

  /** Sizes the frame and handles its links from the moment its content is parsed, not at `load`. */
  function frameContent(frame: HTMLIFrameElement) {
    let doc: Document | null = null;
    let raf = 0;
    let poll: number | undefined;
    let observer: ResizeObserver | undefined;

    const measure = () => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(() => {
        const body = doc?.body;
        if (!body) return;
        const next = Math.max(body.scrollHeight, doc!.documentElement.scrollHeight, body.offsetHeight, 56);
        height = Math.min(24000, Math.ceil(next));
      });
    };
    const onClick = (event: MouseEvent) => {
      asking = null;
      const target = event.target as Node | null;
      if (!target || target.nodeType !== 1) return;
      const link = (target as Element).closest('a, area');
      if (!link) return;
      event.preventDefault();
      const plainLeft =
        event.type === 'click' && event.button === 0 && !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey;
      if (!plainLeft && !(event.type === 'auxclick' && event.button === 1)) return;
      const href = link.getAttribute('href') || '';
      if (!/^(https?:|mailto:|tel:)/i.test(href)) return;
      const host = linkMismatch(link.textContent ?? '', href);
      if (host) asking = { href, host, anchor: besideLink(frame, link) };
      else void openExternal(href);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') asking = null;
    };
    const attach = () => {
      const next = frame.contentDocument;
      if (!next?.body || next === doc || next.URL !== 'about:srcdoc' || next.readyState === 'loading') return false;
      doc = next;
      doc.addEventListener('click', onClick, true);
      doc.addEventListener('auxclick', onClick, true);
      doc.addEventListener('keydown', onKey, true);
      doc.addEventListener('load', measure, true);
      doc.addEventListener('error', measure, true);
      if (typeof ResizeObserver !== 'undefined') {
        observer = new ResizeObserver(measure);
        observer.observe(doc.body);
      }
      measure();
      return true;
    };
    const wait = () => {
      if (!attach()) poll = window.setTimeout(wait, 30);
    };
    const onLoad = () => {
      window.clearTimeout(poll);
      attach();
      measure();
    };
    frame.addEventListener('load', onLoad);
    window.addEventListener('resize', measure);
    wait();

    return {
      destroy() {
        window.clearTimeout(poll);
        cancelAnimationFrame(raf);
        frame.removeEventListener('load', onLoad);
        window.removeEventListener('resize', measure);
        observer?.disconnect();
        asking = null;
      },
    };
  }

  /** Drops the frame of a mail far off screen; the space it took stays, so scrolling does not jump. */
  function watchNearby(node: HTMLElement) {
    if (typeof IntersectionObserver === 'undefined') return;
    let root: HTMLElement | null = node.parentElement;
    while (root && !/(auto|scroll)/.test(getComputedStyle(root).overflowY)) root = root.parentElement;
    const observer = new IntersectionObserver(
      (entries) => (near = entries[entries.length - 1].isIntersecting),
      { root, rootMargin: FRAME_MARGIN }
    );
    observer.observe(node);
    return { destroy: () => observer.disconnect() };
  }

  const plainBlocks = $derived(
    plain
      .replace(/\r\n/g, '\n')
      .split(/\n{2,}/)
      .map((block) => block.trim())
      .filter(Boolean)
  );

  function plainSegments(block: string): Array<{ text: string; url?: string }> {
    const out: Array<{ text: string; url?: string }> = [];
    const re = /\bhttps?:\/\/[^\s<>"']+/gi;
    let last = 0;
    let match: RegExpExecArray | null;
    while ((match = re.exec(block))) {
      if (match.index > last) out.push({ text: block.slice(last, match.index) });
      const raw = match[0].replace(/[.,;:!?)\]}'"]+$/, '');
      out.push({ text: raw, url: raw });
      last = match.index + raw.length;
      re.lastIndex = last;
    }
    if (last < block.length) out.push({ text: block.slice(last) });
    return out;
  }
</script>

{#if emailDocument}
  <div class="email-body html-body" use:watchNearby>
    {#if emailDocument.blocked}
      <div class="remote-images-blocked" role="note">
        <span>Remote images are blocked for privacy.</span>
        <span class="image-choices">
          <button type="button" onclick={() => shownImages.add(msg.id)}>Show images</button>
          {#if trustableSender}
            <button type="button" onclick={alwaysShow} title={sender}>Always show from this sender</button>
          {/if}
        </span>
      </div>
    {/if}
    {#if near}
      {#key emailDocument.html}
        <iframe
          use:frameContent
          title={`Email content ${msg.id}`}
          srcdoc={emailDocument.html}
          sandbox="allow-same-origin"
          referrerpolicy="no-referrer"
          loading="eager"
          style:height="{height}px"
        ></iframe>
      {/key}
    {:else}
      <div style:height="{height}px"></div>
    {/if}
  </div>
  {#if asking}
    <AnchoredPopover anchor={asking.anchor} title="Check this link" onclose={() => (asking = null)}>
      <div class="pop-body">
        <p>The link text names another address. It really opens:</p>
        <strong>{asking.host}</strong>
        <div class="pop-actions">
          <button type="button" onclick={() => (asking = null)}>Cancel</button>
          <button
            type="button"
            onclick={() => {
              if (asking) void openExternal(asking.href);
              asking = null;
            }}>Open link</button>
        </div>
      </div>
    </AnchoredPopover>
  {/if}
{:else}
  <div class="email-body plain-body">
    {#if plainBlocks.length}
      {#each plainBlocks as block, i (i)}
        <p>{#each plainSegments(block) as seg, j (j)}{#if seg.url}<a href={seg.url} onclick={(e) => { e.preventDefault(); if (seg.url) void openExternal(seg.url); }}>{seg.text}</a>{:else}{seg.text}{/if}{/each}</p>
      {/each}
    {:else}
      <p class="empty-body">(This email has no text body.)</p>
    {/if}
  </div>
{/if}

<style>
  .email-body {
    background: #ffffff;
    color: #1f2328;
    border-bottom-left-radius: 13px;
    border-bottom-right-radius: 13px;
    overflow: hidden;
    color-scheme: light;
  }

  .remote-images-blocked {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 14px;
    border-bottom: 1px solid #e5e7eb;
    background: #f7f7fa;
    color: #52525b;
    font-size: 12px;
  }

  .image-choices {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 6px;
  }

  .remote-images-blocked button {
    flex: 0 0 auto;
    border: 1px solid #d4d4d8;
    border-radius: 6px;
    background: #ffffff;
    color: #1f2328;
    padding: 4px 9px;
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }

  .remote-images-blocked button:hover {
    background: #f0f0f4;
  }

  .html-body iframe {
    display: block;
    width: 100%;
    border: 0;
    background: #ffffff;
    color-scheme: light;
    overflow: hidden;
  }

  .plain-body {
    padding: 16px 18px 18px;
    font-size: 14px;
    line-height: 1.6;
    overflow-wrap: anywhere;
  }

  .plain-body p {
    margin: 0 0 0.85em;
    white-space: pre-wrap;
  }

  .plain-body p:last-child {
    margin-bottom: 0;
  }

  .plain-body a {
    color: #0b57d0;
    text-decoration: underline;
    text-underline-offset: 2px;
  }

  .empty-body {
    color: #71717a;
    font-style: italic;
  }
</style>

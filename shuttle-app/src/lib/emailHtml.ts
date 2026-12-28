/**
 * Email HTML helpers. Incoming mail is rendered inside a sandboxed same-origin iframe with a
 * strict CSP and a cleaned DOM (no scripts, forms, or remote page navigation). Outgoing mail is
 * cleaned again so the editor cannot leak executable markup or unsafe URLs.
 */

const COMPOSE_TAGS = new Set([
  'P', 'BR', 'DIV', 'SPAN', 'B', 'STRONG', 'I', 'EM', 'U', 'S', 'STRIKE', 'DEL', 'A',
  'UL', 'OL', 'LI', 'BLOCKQUOTE', 'PRE', 'CODE', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6',
  'IMG', 'FONT', 'HR',
  'TABLE', 'THEAD', 'TBODY', 'TFOOT', 'TR', 'TD', 'TH', 'CAPTION', 'COLGROUP', 'COL',
]);

const TABLE_TAGS = new Set(['TABLE', 'THEAD', 'TBODY', 'TFOOT', 'TR', 'TD', 'TH', 'CAPTION', 'COLGROUP', 'COL']);

const COMPOSE_STYLES = new Set([
  'color', 'background-color', 'font-weight', 'font-style', 'text-decoration',
  'text-decoration-line', 'text-align', 'font-size', 'font-family',
]);

const CELL_STYLES =
  /^(border(-(top|right|bottom|left))?(-(color|style|width))?|border-(collapse|spacing|radius)|padding(-(top|right|bottom|left))?|vertical-align|width|height|white-space)$/;

const DROP_TAGS = new Set([
  'SCRIPT', 'STYLE', 'IFRAME', 'FRAME', 'FRAMESET', 'OBJECT', 'EMBED', 'APPLET',
  'INPUT', 'BUTTON', 'SELECT', 'TEXTAREA', 'OPTION', 'META', 'LINK', 'BASE', 'TITLE',
  'NOSCRIPT', 'TEMPLATE', 'CANVAS', 'AUDIO', 'VIDEO', 'SOURCE', 'TRACK', 'MAP', 'AREA',
  'SVG', 'MATH',
]);

const INCOMING_ALLOWED = new Set([
  'HTML', 'HEAD', 'BODY', 'DIV', 'SPAN', 'P', 'BR', 'HR', 'IMG', 'A',
  'TABLE', 'THEAD', 'TBODY', 'TFOOT', 'TR', 'TD', 'TH', 'COLGROUP', 'COL', 'CAPTION',
  'UL', 'OL', 'LI', 'DL', 'DT', 'DD', 'BLOCKQUOTE', 'PRE', 'CODE', 'B', 'STRONG', 'I', 'EM',
  'U', 'S', 'STRIKE', 'DEL', 'INS', 'SUB', 'SUP', 'SMALL', 'BIG', 'FONT', 'CENTER',
  'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'FIGURE', 'FIGCAPTION', 'SECTION', 'ARTICLE',
  'HEADER', 'FOOTER', 'MAIN', 'ASIDE', 'ADDRESS', 'MARK', 'WBR',
]);

const SAFE_URL = /^(https?:|mailto:|tel:)/i;
const SAFE_IMAGE = /^(https?:|data:image\/|blob:)/i;

const EMAIL_BASE_CSS = `
html,body{margin:0!important;padding:0!important;width:100%;min-width:0;box-sizing:border-box;overflow-x:hidden;}
body{padding:16px 18px!important;background:#fff;color:#1f2328;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Helvetica,Arial,sans-serif;font-size:14px;line-height:1.55;overflow-wrap:anywhere;word-break:break-word;}
img{max-width:100%!important;height:auto!important;}
table{max-width:100%!important;}
a{color:#0b57d0;}
pre{white-space:pre-wrap;overflow-wrap:anywhere;}
img[data-cid-missing],img[data-blocked-src]{display:none!important;}
`;

function cleanStyle(style: string, compose: boolean, cell = false): string {
  let value = style
    .replace(/expression\s*\(/gi, '')
    .replace(/javascript\s*:/gi, '')
    .replace(/behavior\s*:/gi, '')
    .replace(/@import/gi, '')
    .replace(/<\/style/gi, '<\\/style');
  if (compose) {
    const kept: string[] = [];
    for (const part of value.split(';')) {
      const colon = part.indexOf(':');
      if (colon < 0) continue;
      const prop = part.slice(0, colon).trim().toLowerCase();
      const val = part.slice(colon + 1).trim();
      // Nothing that could fetch a resource or hide one behind a CSS escape.
      if (/url\s*\(|image-set|expression|[\\<@{}]/i.test(val)) continue;
      if (COMPOSE_STYLES.has(prop) || (cell && CELL_STYLES.test(prop))) kept.push(`${prop}:${val}`);
    }
    value = kept.join(';');
  } else {
    value = value.replace(/position\s*:\s*fixed/gi, '');
  }
  return value.trim();
}

function safeHref(raw: string, base?: string | null): string | null {
  const value = raw.trim();
  if (!value) return null;
  if (SAFE_URL.test(value)) return value;
  if (value.startsWith('#') || value.startsWith('cid:')) return null;
  if (base) {
    try {
      const url = new URL(value, base);
      if (url.protocol === 'http:' || url.protocol === 'https:' || url.protocol === 'mailto:') {
        return url.href;
      }
    } catch {
      return null;
    }
  }
  return null;
}

function safeImageSrc(raw: string, base?: string | null): string | null {
  let value = raw.trim();
  if (!value) return null;
  if (value.startsWith('cid:')) return null;
  if (value.startsWith('//')) value = `https:${value}`;
  if (SAFE_IMAGE.test(value)) {
    if (value.startsWith('data:') && !/^data:image\/[a-z0-9.+-]+;base64,/i.test(value)) return null;
    return value;
  }
  // A relative address means nothing without the mail's own base; it is never guessed.
  if (base) {
    try {
      const url = new URL(value, base);
      if (url.protocol === 'http:' || url.protocol === 'https:') return url.href;
    } catch {
      return null;
    }
  }
  return null;
}

const REMOTE_URL = /^https?:\/\//i;

function unwrap(el: Element): void {
  const parent = el.parentNode;
  if (!parent) return;
  while (el.firstChild) parent.insertBefore(el.firstChild, el);
  parent.removeChild(el);
}

/**
 * Mail or draft HTML, parsed with no `name`, `id` or `form` left on anything. Such attributes
 * can name a control after a DOM property (childNodes, attributes, body) and so hide whatever
 * is under it from every check that follows.
 */
function parseHtml(html: string): Document {
  const doc = new DOMParser().parseFromString(html, 'text/html');
  for (const el of Array.from(Document.prototype.querySelectorAll.call(doc, '*'))) {
    for (const name of ['name', 'id', 'form']) Element.prototype.removeAttribute.call(el, name);
  }
  return doc;
}

/** Comments go first; the elements are listed before any is touched, children before parents. */
function snapshot(root: Element): Element[] {
  const walker = root.ownerDocument.createTreeWalker(root, NodeFilter.SHOW_COMMENT);
  const comments: ChildNode[] = [];
  while (walker.nextNode()) comments.push(walker.currentNode as ChildNode);
  for (const comment of comments) comment.remove();
  return Array.from(root.querySelectorAll('*')).reverse();
}

function sanitizeComposeTree(root: Element, inertRemote: boolean): void {
  for (const el of snapshot(root)) {
    const tag = el.tagName.toUpperCase();
    if (DROP_TAGS.has(tag)) {
      el.remove();
      continue;
    }
    if (!COMPOSE_TAGS.has(tag)) {
      unwrap(el);
      continue;
    }
    const table = TABLE_TAGS.has(tag);
    let held = '';
    for (const attr of Array.from(el.attributes)) {
      const name = attr.name.toLowerCase();
      if (name === 'href' && tag === 'A') {
        const href = safeHref(attr.value);
        if (!href) el.removeAttribute('href');
        else el.setAttribute('href', href);
      } else if (name === 'src' && tag === 'IMG') {
        const src = safeImageSrc(attr.value);
        if (!src) el.removeAttribute('src');
        else if (inertRemote && REMOTE_URL.test(src)) {
          held = src;
          el.removeAttribute('src');
        } else el.setAttribute('src', src);
      } else if (name === 'data-shuttle-src' && tag === 'IMG') {
        const src = safeImageSrc(attr.value);
        if (src && REMOTE_URL.test(src)) held = src;
        else el.removeAttribute(attr.name);
      } else if (name === 'data-shuttle-signature' && tag === 'DIV') {
        el.setAttribute(attr.name, '');
      } else if (name === 'style') {
        const style = cleanStyle(attr.value, true, table);
        if (style) el.setAttribute('style', style);
        else el.removeAttribute('style');
      } else if (name === 'alt' && tag === 'IMG') {
        el.setAttribute('alt', attr.value);
      } else if ((name === 'align' || name === 'valign') && (table || tag === 'P' || tag === 'DIV')) {
        if (!/^(left|right|center|top|middle|bottom|justify|baseline)$/i.test(attr.value.trim())) {
          el.removeAttribute(attr.name);
        }
      } else if ((name === 'border' || name === 'cellpadding' || name === 'cellspacing' || name === 'span') && table) {
        if (!/^\d+$/.test(attr.value.trim())) el.removeAttribute(attr.name);
      } else if ((name === 'color' || name === 'face' || name === 'size') && tag === 'FONT') {
        if (name === 'color' && !/^(#[0-9a-f]{3,8}|rgb\(|rgba\(|[a-z]+$)/i.test(attr.value.trim())) {
          el.removeAttribute(name);
        } else {
          el.setAttribute(name, attr.value);
        }
      } else if (name === 'colspan' || name === 'rowspan' || name === 'width' || name === 'height') {
        if (/^\d+%?$/.test(attr.value.trim())) el.setAttribute(name, attr.value.trim());
        else el.removeAttribute(name);
      } else {
        el.removeAttribute(attr.name);
      }
    }
    if (tag === 'IMG') {
      if (held) el.setAttribute('data-shuttle-src', held);
      if (!held && !el.getAttribute('src')) el.remove();
      else if (held) el.removeAttribute('src');
    }
  }
}

/**
 * `inertRemote` keeps remote images as `data-shuttle-src`, so the editor requests nothing;
 * `restoreRemoteImages` puts them back into the mail that is sent.
 */
export function sanitizeComposeHtml(html: string, inertRemote = false): string {
  if (!html.trim()) return '';
  if (typeof DOMParser === 'undefined') return html.replace(/<[^>]*>/g, '');
  const doc = parseHtml(`<body>${html}</body>`);
  sanitizeComposeTree(doc.body, inertRemote);
  return doc.body.innerHTML.trim();
}

export function restoreRemoteImages(html: string): string {
  if (!html.includes('data-shuttle-src') || typeof DOMParser === 'undefined') return html;
  const doc = parseHtml(`<body>${html}</body>`);
  for (const img of Array.from(doc.body.querySelectorAll('img[data-shuttle-src]'))) {
    img.setAttribute('src', img.getAttribute('data-shuttle-src') ?? '');
    img.removeAttribute('data-shuttle-src');
  }
  return doc.body.innerHTML;
}

export function escapeHtml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

export function plainTextToEmailHtml(text: string): string {
  const clean = text.replace(/\r\n/g, '\n');
  if (!clean) return '';
  return clean
    .split(/\n{2,}/)
    .map((para) => `<p>${escapeHtml(para).replace(/\n/g, '<br>')}</p>`)
    .join('');
}

export function emailDraftHtml(draft: string): string {
  if (!draft) return '';
  if (/<[a-z][\s\S]*>/i.test(draft)) return sanitizeComposeHtml(draft);
  return plainTextToEmailHtml(draft);
}

export function emailHtmlHasContent(html: string): boolean {
  if (!html.trim()) return false;
  if (typeof DOMParser !== 'undefined') {
    const doc = parseHtml(`<body>${html}</body>`);
    if (doc.body.querySelector('img[src],img[data-shuttle-src]')) return true;
    return (doc.body.textContent || '').replace(/\u200b/g, '').trim().length > 0;
  }
  const text = html.replace(/<[^>]*>/g, '').replace(/&nbsp;/g, ' ').trim();
  return text.length > 0 || /<img/i.test(html);
}

export function emailHtmlToPlainText(html: string): string {
  if (!html.trim()) return '';
  if (typeof DOMParser === 'undefined') {
    return html
      .replace(/<br\s*\/?>/gi, '\n')
      .replace(/<\/(p|div|li|h[1-6]|blockquote|tr)>/gi, '\n')
      .replace(/<[^>]*>/g, '')
      .replace(/&nbsp;/g, ' ')
      .replace(/&amp;/g, '&')
      .replace(/&lt;/g, '<')
      .replace(/&gt;/g, '>')
      .trim();
  }
  const doc = parseHtml(`<body>${html}</body>`);
  const out: string[] = [];
  const blocks = new Set(['P', 'DIV', 'LI', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'BLOCKQUOTE', 'PRE', 'TR']);
  const walk = (node: Node, listDepth = 0) => {
    if (node.nodeType === Node.TEXT_NODE) {
      out.push(node.textContent || '');
      return;
    }
    if (node.nodeType !== Node.ELEMENT_NODE) return;
    const el = node as Element;
    const tag = el.tagName.toUpperCase();
    if (tag === 'BR') {
      out.push('\n');
      return;
    }
    if (tag === 'LI') out.push(`${'  '.repeat(Math.max(0, listDepth - 1))}• `);
    const block = blocks.has(tag);
    if (block && out.length && !out[out.length - 1].endsWith('\n')) out.push('\n');
    const nextDepth = tag === 'UL' || tag === 'OL' ? listDepth + 1 : listDepth;
    for (const child of Array.from(el.childNodes)) walk(child, nextDepth);
    if (block && !out[out.length - 1]?.endsWith('\n')) out.push('\n');
  };
  walk(doc.body);
  return out
    .join('')
    .replace(/\u00a0/g, ' ')
    .replace(/[ \t]+\n/g, '\n')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
}

/** The draft's markup without the signature block, which may hold nested blocks of its own. */
export function withoutSignature(html: string): string {
  if (typeof DOMParser === 'undefined') return html.replace(/<div data-shuttle-signature[\s\S]*?<\/div>/gi, '');
  const doc = parseHtml(`<body>${html}</body>`);
  for (const block of Array.from(doc.body.querySelectorAll('div[data-shuttle-signature]'))) block.remove();
  return doc.body.innerHTML;
}

/** One line for the chat list: read from the start of the draft only, however long the quote is. */
export function emailDraftPreview(draft: string): string {
  // The signature and inline images say nothing about what is being written.
  let head = draft.slice(0, 200_000).replace(/data:[^"')\s>]+/g, '');
  const signature = head.indexOf('data-shuttle-signature');
  // Enough for the first lines, plus the whole of a signature that starts among them.
  head = head.slice(0, signature >= 0 && signature < 6000 ? signature + 60_000 : 6000);
  if (signature >= 0 && signature < 6000) head = withoutSignature(head);
  if (typeof DOMParser === 'undefined') return head.replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim().slice(0, 200);
  const doc = parseHtml(`<body>${head.replace(/<\/(p|div|li|tr|h[1-6])>|<br\s*\/?>/gi, '$& ')}</body>`);
  return (doc.body.textContent || '').replace(/\s+/g, ' ').trim().slice(0, 200);
}

function sanitizeIncomingStyleAttribute(style: string): string {
  return cleanStyle(style, false);
}

function sanitizeIncomingTree(root: Element, base: string | null, blockRemote: boolean): void {
  for (const el of snapshot(root)) {
    const tag = el.tagName.toUpperCase();
    if (tag === 'STYLE') {
      const css = cleanStyle(el.textContent || '', false);
      el.textContent = css;
      continue;
    }
    if (DROP_TAGS.has(tag)) {
      el.remove();
      continue;
    }
    if (!INCOMING_ALLOWED.has(tag)) {
      // Unknown layout tags keep their children; links/images keep their cleaned attrs below.
      if (tag === 'A' || tag === 'IMG') {
        // handled below
      } else {
        unwrap(el);
        continue;
      }
    }
    const allowedAttrs = new Set([
      'style', 'class', 'dir', 'lang', 'align', 'valign', 'bgcolor', 'width', 'height',
      'border', 'cellpadding', 'cellspacing', 'colspan', 'rowspan', 'span', 'face', 'size', 'color',
      'alt', 'href', 'src',
    ]);
    for (const attr of Array.from(el.attributes)) {
      const name = attr.name.toLowerCase();
      if (name.startsWith('on') || !allowedAttrs.has(name)) {
        el.removeAttribute(attr.name);
        continue;
      }
      if (name === 'href') {
        if (tag !== 'A') {
          el.removeAttribute(attr.name);
          continue;
        }
        const href = safeHref(attr.value, base);
        if (!href) el.removeAttribute('href');
        else {
          el.setAttribute('href', href);
          el.setAttribute('target', '_blank');
          el.setAttribute('rel', 'noopener noreferrer');
        }
      } else if (name === 'src') {
        if (tag !== 'IMG') {
          el.removeAttribute(attr.name);
          continue;
        }
        const src = safeImageSrc(attr.value, base);
        if (!src) {
          el.setAttribute('data-cid-missing', 'true');
          el.removeAttribute('src');
        } else if (blockRemote && /^https?:\/\//i.test(src)) {
          el.setAttribute('data-blocked-src', src);
          el.removeAttribute('src');
        } else {
          el.setAttribute('src', src);
        }
      } else if (name === 'style') {
        let style = sanitizeIncomingStyleAttribute(attr.value);
        if (blockRemote && style) {
          const urls: string[] = [];
          style = style.replace(/url\(\s*["']?([^)"']+)["']?\s*\)/gi, (match, url) => {
            if (/^https?:\/\//i.test(String(url).trim())) {
              urls.push(String(url).trim());
              return 'none';
            }
            return match;
          });
          if (urls.length) el.setAttribute('data-blocked-bg', urls.join(' '));
        }
        if (style) el.setAttribute('style', style);
        else el.removeAttribute('style');
      } else if (name === 'target' || name === 'rel') {
        // set only for links above
      } else if (name === 'class' || name === 'dir' || name === 'lang') {
        // keep
      } else if (['width', 'height', 'border', 'cellpadding', 'cellspacing', 'colspan', 'rowspan', 'span', 'size'].includes(name)) {
        if (!/^\d+%?$/.test(attr.value.trim())) el.removeAttribute(attr.name);
      } else if (name === 'bgcolor' || name === 'color') {
        if (!/^(#[0-9a-f]{3,8}|[a-z]+)$/i.test(attr.value.trim())) el.removeAttribute(attr.name);
      } else if (name === 'align' || name === 'valign') {
        if (!/^(left|right|center|top|middle|bottom|justify)$/i.test(attr.value.trim())) {
          el.removeAttribute(attr.name);
        }
      } else if (name === 'face' && tag !== 'FONT') {
        el.removeAttribute(attr.name);
      } else if (name === 'alt' && tag !== 'IMG') {
        el.removeAttribute(attr.name);
      }
    }
    // Hovering shows where the link really goes, never the author's own tooltip.
    if (tag === 'A' && el.hasAttribute('href')) {
      try {
        el.setAttribute('title', new URL(el.getAttribute('href')!).href);
      } catch {
        // Such as `http://` or an unfilled template: it leads nowhere.
        el.removeAttribute('href');
        el.removeAttribute('title');
      }
    }
  }
}

export interface EmailDocument {
  html: string;
  /** Something remote was held back, so there is an image for "Show images" to load. */
  blocked: boolean;
}

export function buildEmailDocument(raw: string, blockRemoteImages = false): EmailDocument {
  if (typeof DOMParser === 'undefined') {
    return {
      html: `<!doctype html><html><head><meta charset="utf-8"><style>${EMAIL_BASE_CSS}</style></head><body>${escapeHtml(raw)}</body></html>`,
      blocked: false,
    };
  }
  const parsed = parseHtml(raw);
  const baseEl = parsed.querySelector('base[href]');
  let base: string | null = null;
  if (baseEl) {
    const href = baseEl.getAttribute('href') || '';
    if (/^https?:\/\//i.test(href)) base = href;
  }
  const authorStyles: string[] = [];
  for (const style of Array.from(parsed.querySelectorAll('style'))) {
    const css = cleanStyle(style.textContent || '', false);
    if (css) authorStyles.push(css);
    style.remove();
  }
  sanitizeIncomingTree(parsed.body, base, blockRemoteImages);
  const blocked =
    blockRemoteImages &&
    (!!parsed.body.querySelector('[data-blocked-src],[data-blocked-bg]') ||
      authorStyles.some((css) => /url\(\s*["']?\s*(https?:)?\/\//i.test(css)));
  const remote = blockRemoteImages ? '' : ' https: http:';
  const csp = `default-src 'none'; img-src data: blob:${remote}; style-src 'unsafe-inline'; font-src data:${remote}; media-src data: blob:${remote}; connect-src 'none'; form-action 'none'; base-uri 'none'`;
  return {
    blocked,
    html: `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${csp}"><style>${EMAIL_BASE_CSS}</style><style>${authorStyles.join('\n')}</style></head><body>${parsed.body.innerHTML}</body></html>`,
  };
}

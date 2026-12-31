import type { EntryDraft } from './calendar/types';
import type { Message } from './types';
import { emailHtmlHasContent, escapeHtml, plainTextToEmailHtml, sanitizeComposeHtml, withoutSignature } from './emailHtml';

export interface EmailAddress {
  name: string;
  email: string;
}

export interface EmailAttachmentMeta {
  index: number;
  filename: string;
  mime?: string;
  size?: number;
  data_base64?: string;
}

export interface EmailMessageView {
  from: EmailAddress[];
  to: EmailAddress[];
  cc: EmailAddress[];
  bcc: EmailAddress[];
  replyTo: EmailAddress[];
  subject: string;
  html: string | null;
  plain: string;
  attachments: EmailAttachmentMeta[];
}

function validAddress(raw: unknown): EmailAddress | null {
  if (!raw || typeof raw !== 'object') return null;
  const record = raw as Record<string, unknown>;
  const email = typeof record.email === 'string' ? record.email.trim() : '';
  const name = typeof record.name === 'string' ? record.name.trim() : '';
  if (!email && !name) return null;
  return { name, email };
}

function addressList(raw: unknown): EmailAddress[] {
  if (!Array.isArray(raw)) return [];
  const out: EmailAddress[] = [];
  const seen = new Set<string>();
  for (const item of raw) {
    const address = validAddress(item);
    if (!address) continue;
    const key = (address.email || address.name).toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(address);
  }
  return out;
}

export function emailAddressLabel(address: EmailAddress): string {
  if (address.name && address.email && address.name.toLowerCase() !== address.email.toLowerCase()) {
    return address.name;
  }
  return address.email || address.name;
}

export function emailAddressFull(address: EmailAddress): string {
  if (!address.email) return address.name;
  if (
    address.name &&
    address.name.toLowerCase() !== address.email.toLowerCase() &&
    !/^you$/i.test(address.name)
  ) {
    return `${address.name} <${address.email}>`;
  }
  return address.email;
}

export function formatEmailAddressList(list: EmailAddress[]): string {
  return list.map(emailAddressFull).join(', ');
}

/** Subject for a thrown-together legacy thread title ("Subject — address"). */
export function legacySubjectFromTitle(title: string | null | undefined): string {
  const raw = (title || '').trim();
  if (!raw) return '';
  const marker = raw.lastIndexOf(' — ');
  if (marker > 0) {
    const tail = raw.slice(marker + 3).trim();
    if (tail.includes('@') && !tail.includes(' ')) return raw.slice(0, marker).trim();
  }
  return raw;
}

export function emailMessageView(msg: Message, conversationTitle?: string | null): EmailMessageView {
  const meta = msg.metadata ?? {};
  let from = addressList(meta.email_from);
  if (!from.length) {
    const senderEmail =
      (typeof msg.sender_id === 'string' && msg.sender_id.includes('@') && msg.sender_id) ||
      (typeof msg.sender_name === 'string' && msg.sender_name.includes('@') && msg.sender_name) ||
      '';
    const senderName =
      typeof msg.sender_name === 'string' &&
      msg.sender_name !== senderEmail &&
      !/^you$/i.test(msg.sender_name.trim())
        ? msg.sender_name.trim()
        : '';
    from = senderEmail || senderName
      ? [{ name: senderName, email: senderEmail || senderName }]
      : [];
  }

  let subject =
    typeof meta.email_subject === 'string'
      ? meta.email_subject.trim()
      : '';
  if (typeof meta.email_subject !== 'string') {
    subject = legacySubjectFromTitle(conversationTitle);
  }
  const html =
    typeof meta.email_html === 'string' && meta.email_html.trim() ? meta.email_html : null;
  const attachments: EmailAttachmentMeta[] = [];
  if (Array.isArray(meta.email_attachments)) {
    for (const raw of meta.email_attachments) {
      if (!raw || typeof raw !== 'object') continue;
      const item = raw as Record<string, unknown>;
      const filename = typeof item.filename === 'string' && item.filename.trim()
        ? item.filename.trim()
        : 'Attachment';
      const n = typeof item.index === 'number' && Number.isFinite(item.index) ? item.index : attachments.length;
      attachments.push({
        index: n,
        filename,
        mime: typeof item.mime === 'string' ? item.mime : undefined,
        size: typeof item.size === 'number' && Number.isFinite(item.size) ? item.size : undefined,
        data_base64: typeof item.data_base64 === 'string' ? item.data_base64 : undefined,
      });
    }
  }
  return {
    from,
    to: addressList(meta.email_to),
    cc: addressList(meta.email_cc),
    bcc: addressList(meta.email_bcc),
    replyTo: addressList(meta.email_reply_to),
    subject,
    html,
    plain: (msg.body || '').trim(),
    attachments,
  };
}

export function formatEmailDate(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const now = new Date();
  const sameYear = d.getFullYear() === now.getFullYear();
  return d.toLocaleString([], {
    month: 'short',
    day: 'numeric',
    year: sameYear ? undefined : 'numeric',
    hour: 'numeric',
    minute: '2-digit',
  });
}

/** Parse comma/semicolon-separated addresses, accepting `Name <a@b>` and bare addresses. */
export function parseEmailAddressList(text: string): {
  list: EmailAddress[];
  invalid: string[];
} {
  const list: EmailAddress[] = [];
  const invalid: string[] = [];
  const seen = new Set<string>();
  const add = (name: string, email: string) => {
    const clean = email.trim();
    const key = clean.toLowerCase();
    if (!clean || !/^[^\s@<>(),;:"]+@[^\s@<>(),;:"]+\.[^\s@<>(),;:"]+$/.test(clean)) {
      invalid.push(email.trim());
      return;
    }
    if (seen.has(key)) return;
    seen.add(key);
    list.push({ name: name.trim().replace(/^["']|["']$/g, ''), email: clean });
  };
  const chunks = text
    .split(/[,;\n]+/)
    .map((part) => part.trim())
    .filter(Boolean);
  for (const chunk of chunks) {
    const angle = chunk.match(/^(.*?)<([^<>]+)>$/);
    if (angle) add(angle[1], angle[2]);
    else add('', chunk);
  }
  return { list, invalid };
}

export function formatEmailAddressListInput(list: EmailAddress[]): string {
  return list.map((a) => emailAddressFull(a)).join(', ');
}

function dedupeAddresses(list: EmailAddress[], exclude: Set<string>): EmailAddress[] {
  const out: EmailAddress[] = [];
  const seen = new Set(exclude);
  for (const address of list) {
    const key = (address.email || address.name).toLowerCase();
    if (!key || seen.has(key)) continue;
    seen.add(key);
    out.push(address);
  }
  return out;
}

/**
 * Recipients for Reply / Reply all. Reply-To wins over From; own identities are removed for
 * reply-all (and when replying to a message we sent), and Cc never moves into To.
 */
export function replyRecipients(
  view: EmailMessageView,
  options: { ownEmails?: string[]; replyAll?: boolean; outbound?: boolean }
): { to: EmailAddress[]; cc: EmailAddress[] } {
  const own = new Set((options.ownEmails ?? []).map((e) => e.trim().toLowerCase()).filter(Boolean));
  if (!options.replyAll) {
    if (options.outbound) {
      const first = view.to.find((a) => !own.has(a.email.toLowerCase()));
      return { to: first ? [first] : [], cc: [] };
    }
    const primary = view.replyTo.find((a) => !own.has(a.email.toLowerCase())) ?? view.from[0];
    if (primary && !own.has(primary.email.toLowerCase())) return { to: [primary], cc: [] };
    const fallback = view.to.find((a) => !own.has(a.email.toLowerCase()));
    return { to: fallback ? [fallback] : [], cc: [] };
  }

  const sender = view.replyTo[0] ?? view.from[0];
  const senderIsOwn = !!sender && own.has(sender.email.toLowerCase());
  if (options.outbound || senderIsOwn) {
    const to = dedupeAddresses(view.to, own);
    const cc = dedupeAddresses(view.cc, new Set([...own, ...to.map((a) => a.email.toLowerCase())]));
    if (to.length) return { to, cc };
    const from = dedupeAddresses(view.from, own);
    return { to: from, cc };
  }

  const to = dedupeAddresses([sender, ...view.to].filter((a): a is EmailAddress => !!a), own);
  const toKeys = new Set([...own, ...to.map((a) => a.email.toLowerCase())]);
  const cc = dedupeAddresses(view.cc, toKeys);
  return { to, cc };
}

/** Whether Reply all offers another recipient beyond Reply. */
export function hasReplyAllRecipients(
  view: EmailMessageView,
  options: { ownEmails?: string[]; outbound?: boolean } = {}
): boolean {
  const single = replyRecipients(view, { ...options, replyAll: false });
  const all = replyRecipients(view, { ...options, replyAll: true });
  const singleKeys = new Set(single.to.map((a) => a.email.toLowerCase()));
  const addsCc = all.cc.length > 0;
  const addsTo = all.to.some((a) => !singleKeys.has(a.email.toLowerCase()));
  return addsCc || addsTo;
}

/** The signature wrapped in a marker, so a draft that already carries it never gets a second one. */
export function signatureBlock(signatureHtml: string | null | undefined): string {
  const clean = sanitizeComposeHtml(signatureHtml ?? '');
  return emailHtmlHasContent(clean) ? `<div data-shuttle-signature="">${clean}</div>` : '';
}

/** The quoted part of a generated reply or forward, without the empty line above it. */
export function quoteCore(quote: string): string {
  return quote.replace(/^<p>(?:<br\s*\/?>|\s|&nbsp;)*<\/p>/i, '');
}

/** Put the signature below what is being written and above the quote, once. */
export function withSignature(draft: string, signatureHtml: string | null | undefined, quote = ''): string {
  const block = signatureBlock(signatureHtml);
  if (!block || draft.includes('data-shuttle-signature')) return draft;
  const core = quoteCore(quote);
  const at = core ? draft.indexOf(core) : -1;
  if (at >= 0) return `${draft.slice(0, at) || '<p><br></p>'}<p><br></p>${block}<p><br></p>${draft.slice(at)}`;
  return `${draft || '<p><br></p>'}<p><br></p>${block}`;
}

/** Whether nothing but the given generated parts (quote, signature, empty lines) is left. */
export function isOnlyGenerated(draft: string): boolean {
  const written = (html: string) => /<img/i.test(html) || !!html.replace(/<[^>]*>/g, '').replace(/&nbsp;/g, '').trim();
  const signature = draft.indexOf('<div data-shuttle-signature');
  if (signature < 0) return !written(draft);
  // Text above the signature answers it without parsing a long quote.
  return !written(draft.slice(0, signature)) && !written(withoutSignature(draft));
}

/** Quoted mail keeps no signature marker, which would count as this draft's own. */
function quotedHtml(view: EmailMessageView, inertRemote: boolean): string {
  return view.html
    ? sanitizeComposeHtml(view.html, inertRemote).replaceAll(' data-shuttle-signature=""', '')
    : plainTextToEmailHtml(view.plain || '');
}

/**
 * Rich reply draft with the caret position above the quoted original mail. The first empty
 * paragraph is where the reply is written; the original stays readable inside a blockquote.
 * With `inertRemote` the quoted remote images are held back until the mail is sent.
 */
export function replyEmailDraft(
  msg: Message,
  conversationTitle?: string | null,
  inertRemote = false
): { html: string; text: string } {
  const view = emailMessageView(msg, conversationTitle);
  const originalHtml = quotedHtml(view, inertRemote);
  const sender = view.from.length
    ? view.from.map(emailAddressFull).join(', ')
    : 'Unknown sender';
  const date = formatEmailDate(msg.timestamp);
  const attribution = date
    ? `On ${date}, ${sender} wrote:`
    : `${sender} wrote:`;
  const html = sanitizeComposeHtml(
    `<p><br></p><p>${escapeHtml(attribution)}</p><blockquote>${originalHtml || '<p><br></p>'}</blockquote>`,
    inertRemote
  );
  const quotedPlain = view.plain
    ? view.plain
        .split(/\r?\n/)
        .map((line) => `> ${line}`)
        .join('\n')
    : '';
  const text = [`${attribution}`, quotedPlain].filter(Boolean).join('\n\n');
  return { html, text };
}

/** Start a new message that forwards the original mail without threading it to the old thread. */
export function forwardEmailDraft(
  msg: Message,
  conversationTitle?: string | null,
  inertRemote = false
): { subject: string; html: string; text: string } {
  const view = emailMessageView(msg, conversationTitle);
  const baseSubject = (view.subject || legacySubjectFromTitle(conversationTitle) || '').trim();
  const subject = !baseSubject
    ? 'Fwd: (no subject)'
    : /^fwd:/i.test(baseSubject)
      ? baseSubject
      : `Fwd: ${baseSubject}`;
  const from = view.from.length ? view.from.map(emailAddressFull).join(', ') : 'Unknown sender';
  const to = view.to.length ? view.to.map(emailAddressFull).join(', ') : '';
  const cc = view.cc.length ? view.cc.map(emailAddressFull).join(', ') : '';
  const date = formatEmailDate(msg.timestamp);
  const headerRows = [
    `<strong>From:</strong> ${escapeHtml(from)}`,
    to ? `<strong>To:</strong> ${escapeHtml(to)}` : '',
    cc ? `<strong>Cc:</strong> ${escapeHtml(cc)}` : '',
    date ? `<strong>Date:</strong> ${escapeHtml(date)}` : '',
    `<strong>Subject:</strong> ${escapeHtml(view.subject || '(no subject)')}`,
  ]
    .filter(Boolean)
    .join('<br>');
  const originalHtml = quotedHtml(view, inertRemote);
  const html = sanitizeComposeHtml(
    `<p><br></p><p><strong>---------- Forwarded message ----------</strong></p><p>${headerRows}</p><blockquote>${originalHtml || '<p></p>'}</blockquote>`,
    inertRemote
  );
  const text = [
    '---------- Forwarded message ----------',
    `From: ${from}`,
    to ? `To: ${to}` : '',
    cc ? `Cc: ${cc}` : '',
    date ? `Date: ${date}` : '',
    `Subject: ${view.subject || '(no subject)'}`,
    '',
    view.plain,
  ]
    .join('\n')
    .trim();
  return { subject, html, text };
}

/** A copy of a message small enough to keep with a draft: everything a reply reads but its body. */
export function messageSnapshot(msg: Message): Message {
  const meta: Record<string, unknown> = { ...(msg.metadata ?? {}) };
  for (const key of ['email_html', 'email_invite', 'media_data', 'media_inline']) delete meta[key];
  if (Array.isArray(meta.email_attachments)) {
    meta.email_attachments = meta.email_attachments.map((item) => {
      const copy = { ...(item as Record<string, unknown>) };
      delete copy.data_base64;
      return copy;
    });
  }
  return { ...msg, body: (msg.body || '').slice(0, 300), metadata: meta };
}

/** The own address the mail was sent to, so a reply leaves from the same one. */
export function replyFromAddress(
  view: EmailMessageView | null,
  identity: string | null | undefined,
  aliases: string[]
): string {
  const own = [identity ?? '', ...aliases].filter(Boolean);
  if (view) {
    for (const list of [view.to, view.cc, view.bcc, view.from]) {
      const hit = own.find((mine) => list.some((a) => a.email.toLowerCase() === mine.toLowerCase()));
      if (hit) return hit;
    }
  }
  return identity ?? '';
}

export interface EmailAuth {
  spf?: string;
  dkim?: string;
  dmarc?: string;
}

export function emailAuth(msg: Message): EmailAuth | null {
  const raw = msg.metadata?.email_auth;
  return raw && typeof raw === 'object' ? (raw as EmailAuth) : null;
}

/** Why this mail's sender should not be taken at its word, or null. */
export function senderWarning(msg: Message): string | null {
  if (msg.metadata?.email_self_spoof === true) {
    return 'This mail uses your own address, but Fedchat could not confirm that you sent it.';
  }
  if (emailAuth(msg)?.dmarc === 'fail') {
    return 'The sender could not be verified (DMARC failed). The From address may be forged.';
  }
  return null;
}

export interface EmailUnsubscribe {
  http: string | null;
  mailto: string | null;
  one_click: boolean;
}

export function emailUnsubscribe(msg: Message): EmailUnsubscribe | null {
  const raw = msg.metadata?.email_unsubscribe as EmailUnsubscribe | undefined;
  return raw && typeof raw === 'object' && (raw.http || raw.mailto) ? raw : null;
}

/** Where unsubscribing goes, picked the way the core picks it: an address, or a web host. */
export function unsubscribeTarget(u: EmailUnsubscribe): { address: string } | { host: string } | null {
  const host = u.http ? hostOf(u.http) : null;
  if (u.one_click && u.http?.startsWith('https://') && host) return { host };
  if (u.mailto && /^mailto:/i.test(u.mailto)) {
    let path = u.mailto.slice(7).split(/[?#]/)[0];
    try {
      path = decodeURIComponent(path);
    } catch {
      // Left as written.
    }
    const address = path.split(',')[0].trim().toLowerCase();
    if (/^[^\s@,;:<>"()[\]\\]+@[^\s@,;:<>"()[\]\\]+$/.test(address)) return { address };
  }
  return host ? { host } : null;
}

export interface EmailInvite {
  method?: string;
  uid?: string;
  status?: string;
  summary?: string;
  location?: string;
  organizer?: { name?: string; email?: string } | null;
  start?: string;
  end?: string;
  all_day?: boolean;
  ics?: string;
  attendees?: Array<{ name?: string; email?: string; partstat?: string }>;
  /** Set when the mail names a zone nothing knows; `start` and `end` then carry no offset. */
  time_zone_unknown?: string;
}

export function emailInvite(msg: Message): EmailInvite | null {
  const raw = msg.metadata?.email_invite as EmailInvite | undefined;
  if (!raw || typeof raw !== 'object') return null;
  // A cancellation or an answer need not repeat the time.
  return raw.start || /^(cancel|reply)$/i.test(raw.method ?? '') ? raw : null;
}

/** An invite's time in the reader's zone. All-day dates are dates, never shifted by zone. */
export function inviteWhen(invite: EmailInvite): string {
  const day: Intl.DateTimeFormatOptions = { weekday: 'short', month: 'short', day: 'numeric', year: 'numeric' };
  if (!invite.start) return '';
  if (invite.all_day) {
    const at = (iso: string, back = 0) => {
      const [y, m, d] = iso.slice(0, 10).split('-').map(Number);
      return new Date(y, m - 1, d - back);
    };
    const first = at(invite.start);
    // iCalendar's all-day end is the day after the last one.
    const last = invite.end ? at(invite.end, 1) : first;
    return last > first
      ? `${first.toLocaleDateString('en-GB', day)} – ${last.toLocaleDateString('en-GB', day)} · All day`
      : `${first.toLocaleDateString('en-GB', day)} · All day`;
  }
  const start = new Date(invite.start);
  if (Number.isNaN(start.getTime())) return '';
  const end = invite.end ? new Date(invite.end) : null;
  const time: Intl.DateTimeFormatOptions = { hour: 'numeric', minute: '2-digit' };
  // A time with no offset parses as local, so it formats as the clock time the mail gave.
  const zone =
    invite.time_zone_unknown ||
    new Intl.DateTimeFormat('en-GB', { timeZoneName: 'short' })
      .formatToParts(start)
      .find((part) => part.type === 'timeZoneName')?.value;
  let text = `${start.toLocaleDateString('en-GB', day)} · ${start.toLocaleTimeString('en-GB', time)}`;
  if (end && !Number.isNaN(end.getTime())) {
    text +=
      end.toDateString() === start.toDateString()
        ? ` – ${end.toLocaleTimeString('en-GB', time)}`
        : ` – ${end.toLocaleDateString('en-GB', day)} ${end.toLocaleTimeString('en-GB', time)}`;
  }
  return zone ? `${text} (${zone})` : text;
}

/** A calendar entry for an invite, in the reader's zone. */
export function inviteCalendarDraft(invite: EmailInvite): EntryDraft {
  const pad = (n: number) => String(n).padStart(2, '0');
  const start = new Date(invite.start ?? '');
  const end = invite.end ? new Date(invite.end) : null;
  const allDay = invite.all_day === true;
  const date = allDay
    ? (invite.start ?? '').slice(0, 10)
    : `${start.getFullYear()}-${pad(start.getMonth() + 1)}-${pad(start.getDate())}`;
  const minutes = !allDay && end ? Math.round((end.getTime() - start.getTime()) / 60000) : 0;
  return {
    kind: 'event',
    title: invite.summary || 'Invitation',
    description: invite.organizer?.email ? `Organiser: ${invite.organizer.email}` : '',
    link: '',
    place: invite.location ?? '',
    all_day: allDay,
    date,
    times: allDay ? [] : [`${pad(start.getHours())}:${pad(start.getMinutes())}`],
    duration_min: minutes > 0 ? minutes : allDay ? 0 : 30,
    repeat: { freq: 'none', interval: 1, weekdays: [], month_days: [], until: null },
    remind_before_min: null,
    people: [],
  };
}

/** Bidirectional controls can make `gpj.exe` read as `exe.jpg`; names are shown and saved without them. */
export function cleanFileName(name: string): string {
  return name.replace(/[\u061c\u200b-\u200f\u202a-\u202e\u2066-\u2069\ufeff]/g, '').replace(/[\u0000-\u001f]/g, '').trim() || 'Attachment';
}

const RISKY_EXT =
  /\.(exe|msi|bat|cmd|com|scr|ps1|vbs|js|jar|lnk|desktop|sh|app|dmg|pkg|html?|svg|iso|img|docm|dotm|xlsm|xltm|xlam|xlsb|pptm|potm|ppam|ppsm|sldm)$/i;

/** A file that can run or script when opened, or whose name hides what it is. */
export function isRiskyAttachment(name: string): boolean {
  if (cleanFileName(name) !== name.trim()) return true;
  const clean = name.trim().replace(/[. ]+$/, '');
  return RISKY_EXT.test(clean) || /\.(pdf|docx?|xlsx?|pptx?|jpe?g|png|gif|txt|mp[34])\s*\.(?!gz$|bz2$|xz$|sig$|asc$)[a-z0-9]{1,8}$/i.test(clean);
}

function hostOf(value: string): string | null {
  try {
    let url = new URL(value);
    if (url.protocol === 'mailto:') {
      const domain = decodeURIComponent(url.pathname.split('@').pop() ?? '');
      if (!domain) return null;
      url = new URL(`http://${domain}`);
    }
    return url.hostname.toLowerCase().replace(/\.$/, '') || null;
  } catch {
    return null;
  }
}

/**
 * The host to confirm before opening `href`: when the link's text reads as an address that is
 * somewhere else, when either hides a name before an `@`, or when the host is written in
 * punycode that the text does not spell out. Null opens it straight away.
 */
export function linkMismatch(text: string, href: string): string | null {
  const real = hostOf(href);
  if (!real || !/^(https?|mailto):/i.test(href)) return null;
  // `https://paypal.com@evil.com` reads as the name before the `@` and goes to the host after it.
  if (/^https?:/i.test(href)) {
    const url = new URL(href);
    if (url.username || url.password) return real;
  }
  const shown: string[] = [];
  for (const word of text.replace(/[\u200b-\u200f\u202a-\u202e\u2066-\u2069]/g, '').split(/[\s<>()\[\]"',]+/)) {
    const token = word.replace(/[.:;!?]+$/, '');
    if (/^https?:\/\/[^/?#]*@/i.test(token) || /^[^@/]+\.\p{L}{2,}@[^@/]+\//u.test(token)) return real;
    const address = /^[^@\s/]+@([\p{L}\p{N}.-]+\.\p{L}{2,})$/u.exec(token);
    const site = /^(https?:\/\/)?([^\s/?#@]+\.[\p{L}]{2,}|xn--[^\s/?#@]+)(:\d+)?([/?#].*)?$/iu.exec(token);
    // A bare "name.ext" is far more often a file than a site.
    const file = site && !site[1] && !site[4] && /\.(pdf|docx?|xlsx?|pptx?|png|jpe?g|gif|zip|txt|csv|html?|md|json|xml)$/i.test(site[2]);
    if (address) shown.push(address[1]);
    else if (site && !file) shown.push(site[2]);
  }
  const bare = (host: string) => host.toLowerCase().replace(/^www\./, '');
  if (real.split('.').some((label) => label.startsWith('xn--'))) {
    return shown.some((name) => bare(name) === bare(real)) ? null : real;
  }
  if (!shown.length) return null;
  const match = shown.some((name) => {
    const host = hostOf(`https://${name}`);
    return !!host && (bare(real) === bare(host) || bare(real).endsWith(`.${bare(host)}`));
  });
  return match ? null : real;
}

/** A listed sender's images load without asking, unless the mail failed the DMARC check. */
export function emailImagesAllowed(msg: Message, loadAll: boolean, senders: string[]): boolean {
  if (loadAll) return true;
  if (emailAuth(msg)?.dmarc === 'fail' || msg.metadata?.email_self_spoof === true) return false;
  const address = emailMessageView(msg).from[0]?.email.toLowerCase();
  return !!address && senders.includes(address);
}

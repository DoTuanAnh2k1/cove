// PROTOTYPE ONLY: made-up people and messages, so the unified inbox can be looked at without signing in.
import type { Account, Conversation, Message } from './types';

const ago = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();

const account = (id: string, connector_id: string, name: string, identity: string): Account => ({
  id, connector_id, name, identity, status: 'connected', metadata: {}, created_at: ago(9999), updated_at: ago(1),
});

export const DEMO_ACCOUNTS: Account[] = [
  account('ms-1', 'messenger', 'Messenger', 'demo.messenger'),
  account('wa-1', 'whatsapp', 'WhatsApp', '+84 900 000 000'),
  account('tg-1', 'telegram', 'Telegram', '@demo'),
  account('zl-1', 'zalo', 'Zalo', 'Demo'),
  account('ig-1', 'instagram', 'Instagram', 'demo.gram'),
  account('ai-1', 'workai', 'WorkAI', 'demo@company.example'),
];

const photo = (sky: string, land: string) =>
  'data:image/svg+xml;utf8,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="640" height="420"><rect width="640" height="420" fill="${sky}"/><circle cx="480" cy="120" r="46" fill="#ffe3b0"/><path d="M0 300 160 170 300 280 430 190 640 320V420H0Z" fill="${land}"/></svg>`);

/** [text, minutes ago, sender]; no sender means it was sent by me. A fourth item is a picture. */
type Line = [string, number, string?, string?];
interface Chat { id: string; acc: string; title: string; unread: number; group?: boolean; pinned?: boolean; theme?: { color: string; end: string; picture?: string; backdrop?: string[]; incoming?: string[]; incoming_text?: string }; lines: Line[] }

const CHATS: Chat[] = [
  { id: 'c1', acc: 'ai-1', title: 'Project A team', unread: 3, group: true, pinned: true, lines: [
    ['Could everyone update their progress?', 42, 'Mark'],
    ['The API part is done, writing tests now', 35, 'Tracy'],
    ['Finishing the interface, I will send it this afternoon', 30],
    ['Ok, quick 15 minute call at 3pm', 6, 'Mark'],
    ['The call link is pinned in the group', 5, 'Mark'],
    ['I am in', 3, 'Tracy'],
  ] },
  { id: 'c2', acc: 'ms-1', title: 'Anna', unread: 2, theme: { color: '#1ae6ff', end: '#1ae6ff', backdrop: ['#4a2fd0', '#3557e0', '#1a0a5e'], incoming: ['#1c1046'], incoming_text: '#ffffff' }, lines: [
    ['Hotpot tonight?', 25, 'Anna'],
    ['What time?', 20],
    ['7pm, the usual place', 9, 'Anna'],
    ['Bring Noah too', 8, 'Anna'],
  ] },
  { id: 'c3', acc: 'tg-1', title: 'Rust Club', unread: 12, group: true, lines: [
    ['Has anyone used Tauri 2 on Wayland?', 60, 'Henry'],
    ['I have, placing the window is the hard part', 48, 'Tom'],
    ['Running through XWayland gets it done', 14, 'Henry'],
  ] },
  { id: 'c4', acc: 'wa-1', title: 'David (client)', unread: 1, lines: [
    ['Hi, could you send the updated quotation?', 180, 'David'],
    ['Sure, I will send it this afternoon', 170],
    ['Great, thank you!', 28, 'David'],
  ] },
  { id: 'c5', acc: 'ms-1', title: 'Family', unread: 0, group: true, lines: [
    ['Are you coming home this weekend?', 300, 'Mom'],
    ['Yes, Saturday at noon', 280],
    ['Great, I will make soup', 270, 'Mom'],
  ] },
  { id: 'c6', acc: 'tg-1', title: 'Noah', unread: 0, lines: [
    ['Send me the file from the other day', 420, 'Noah'],
    ['Done, check your email', 400],
  ] },
  { id: 'c7', acc: 'ai-1', title: 'HR Department', unread: 0, lines: [
    ['Please close your timesheet before the 31st', 1500, 'HR Department'],
    ['Yes, that is done', 1440],
  ] },
  { id: 'c8', acc: 'wa-1', title: 'Mountain Trip', unread: 0, group: true, lines: [
    ['The rooms are booked, all done', 2900, 'Holly'],
    ['view-1.jpg', 2895, 'Holly', photo('#7fb2d6', '#2f5d50')],
    ['view-2.jpg', 2894, 'Holly', photo('#d99a7c', '#4b3f63')],
    ['Wonderful!', 2880],
  ] },
  { id: 'c9', acc: 'zl-1', title: 'Building 7 Residents', unread: 4, group: true, lines: [
    ['The lift is fixed, thanks for waiting', 3000, 'Bella'],
    ['Water will be off on Sunday morning', 2960, 'Oscar'],
  ] },
  { id: 'c10', acc: 'ig-1', title: 'studio.maya', unread: 0, lines: [
    ['Is the blue print still available?', 3100],
    ['It is! I can ship it on Monday', 3050, 'studio.maya'],
  ] },
];

// `/#many`: long chats full of large pictures, for measuring how smoothly they open.
if (typeof location !== 'undefined' && location.hash === '#many') {
  for (const [n, c] of CHATS.entries()) {
    const last = c.lines[0][1];
    c.lines.unshift(...Array.from({ length: 60 }, (_, i): Line =>
      i % 6 === 5
        ? [`big-${i}.jpg`, last + 60 - i, c.title, `/big-${(n + i) % 12}.jpg`]
        : [`Message ${i + 1} of this chat, just long enough to wrap onto a second line`, last + 60 - i, i % 3 ? c.title : undefined]));
  }
}

export const DEMO_CONVERSATIONS: Conversation[] = CHATS.map((c) => {
  const [text, minutes, sender] = c.lines[c.lines.length - 1];
  return {
    id: c.id, account_id: c.acc, remote_id: `r-${c.id}`, contact_id: null, title: c.title,
    conversation_type: c.group ? 'group' : 'direct', unread_count: c.unread,
    last_message_at: ago(minutes), last_message_preview: text, last_message_from_me: !sender,
    ...(c.group && sender ? { last_message_sender_id: `u-${sender}`, last_message_sender_name: sender } : {}),
    pinned: !!c.pinned, archived: false, muted: false, metadata: c.theme ? { theme: c.theme } : {},
  };
});

const FACES: Record<string, string> = {
  'Mark': 'data:image/svg+xml;utf8,' + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 60 60"><rect width="60" height="60" fill="#5b7f95"/><circle cx="30" cy="24" r="11" fill="#f1cfae"/><path d="M8 60c2-16 12-21 22-21s20 5 22 21Z" fill="#26384a"/><path d="M19 22c0-9 5-13 11-13s11 4 11 13c-4-5-16-6-22 0Z" fill="#2b2320"/></svg>'),
};

export const DEMO_MESSAGES: Record<string, Message[]> = Object.fromEntries(
  CHATS.map((c) => [c.id, c.lines.map(([body, minutes, sender, image], i): Message => ({
    id: `${c.id}-${i}`, conversation_id: c.id, remote_id: `r-${c.id}-${i}`, sender_id: sender ? `u-${sender}` : null,
    sender_name: sender ?? 'You', direction: sender ? 'inbound' : 'outbound', body, timestamp: ago(minutes),
    status: sender ? 'delivered' : 'read',
    metadata: sender && FACES[sender] ? { sender_avatar: FACES[sender] } : image ? { media_type: 'image', [image.startsWith('/') ? 'media_path' : 'media_data']: image, mime: 'image/svg+xml', filename: body } : {},
  }))])
);

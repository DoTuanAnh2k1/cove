import type {
  EmailAccountSettings,
  EmailSendPayload,
  Account,
  AccountPatch,
  AppConfig,
  AttachmentPayload,
  ChatTodo,
  ConnectorInfo,
  Conversation,
  Contact,
  ConversationPatch,
  ForwardRule,
  ForwardRuleDraft,
  ForwardRulePatch,
  ForwardResult,
  ForwardTarget,
  Message,
  MessageActions,
  MessageAnchor,
  MessageOp,
  MessageOpResult,
  MessagePage,
  PriorityGroup,
  BackupManifest,
  ChatNote,
  ComponentsOverview,
  DiagnosticsLogEntry,
  DiagnosticsLogs,
  DiagnosticsReport,
  NoteSchedule,
  ScheduledMessage,
  ScheduleMessageDraft,
  SenderContact,
  SearchEvent,
  SearchMessageHit,
  SessionRevokeOutcome,
  ShuttleEvent,
  StatusItem,
  Translation,
  Workspace,
} from './types';
import { DEMO_ACCOUNTS, DEMO_CONVERSATIONS, DEMO_MESSAGES } from './demoData';
import { offeredActions, withMyReaction } from './messageActions';
import { captionText, mediaFilename } from './messageMedia';

const DEMO_PHOTO =
  'data:image/svg+xml;utf8,' +
  encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200"><defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#f6a35b"/><stop offset="1" stop-color="#6b4fa3"/></linearGradient></defs><rect width="320" height="200" fill="url(#g)"/><circle cx="160" cy="130" r="34" fill="#ffd27a"/><rect y="150" width="320" height="50" fill="#2d3c66"/></svg>'
  );

const DEMO_STICKER =
  'data:image/svg+xml;utf8,' +
  encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" width="160" height="160"><g fill="none" stroke="#e11d48" stroke-width="9" stroke-linecap="round"><path d="M46 118c22-4 40-22 44-44"/><path d="M56 58l-6 14M88 46l-2 16M108 62l-12 10"/></g><circle cx="44" cy="120" r="19" fill="#f59e0b"/><circle cx="116" cy="118" r="9" fill="#22d3ee"/><circle cx="98" cy="96" r="6" fill="#a855f7"/></svg>'
  );



/** Inline pictures for the mock statuses, so a preview shows without a real media file. */
function demoShot(from: string, to: string, label: string): string {
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="240" height="360">` +
    `<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">` +
    `<stop offset="0" stop-color="${from}"/><stop offset="1" stop-color="${to}"/>` +
    `</linearGradient></defs>` +
    `<rect width="240" height="360" fill="url(#g)"/>` +
    `<circle cx="186" cy="74" r="48" fill="rgba(255,255,255,0.26)"/>` +
    `<rect x="26" y="256" width="132" height="14" rx="7" fill="rgba(255,255,255,0.8)"/>` +
    `<rect x="26" y="284" width="82" height="10" rx="5" fill="rgba(255,255,255,0.5)"/>` +
    `<text x="26" y="58" font-family="sans-serif" font-size="19" fill="rgba(255,255,255,0.92)">${label}</text>` +
    `</svg>`;
  return `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`;
}

const DEMO_STATUSES: StatusItem[] = [];


/** The mock's forward: the same rules the core applies, delivered at once. */
async function mockForwardOne(target: ForwardTarget, msg: Message, sendAt: string | null): Promise<ForwardResult> {
  const base = { ...target, message_id: msg.id };
  const kind = typeof msg.metadata?.media_type === 'string' ? msg.metadata.media_type : null;
  if (msg.metadata?.revoked_at) return { ...base, status: 'not_forwardable', reason: 'The message was deleted' };
  if (kind === 'location') return { ...base, status: 'not_forwardable', reason: 'Locations cannot be forwarded' };
  if (kind === 'poll') return { ...base, status: 'not_forwardable', reason: 'Polls cannot be forwarded' };
  if (kind && msg.metadata?.media_error) {
    return { ...base, status: 'failed', error: `The media could not be downloaded: ${msg.metadata.media_error}` };
  }
  if (sendAt) {
    await mockApi.scheduleMessage({
      dest_account_id: target.account_id,
      dest_conversation_id: target.conversation_id,
      source_conversation_id: msg.conversation_id,
      source_message_id: msg.id,
      body: kind ? captionText(msg) || `[${kind}]` : msg.body,
      send_at: sendAt,
    });
    scheduledMessages = scheduledMessages.map((s, i) => (i === scheduledMessages.length - 1 ? { ...s, forward: true } : s));
    return { ...base, status: 'scheduled' };
  }
  const sent = await mockApi.sendMessage(target.account_id, target.conversation_id, kind ? captionText(msg) || `[${kind}]` : msg.body);
  const media = kind
    ? { media_type: kind, media_data: msg.metadata.media_data, mime: msg.metadata.mime, filename: msg.metadata.filename }
    : {};
  messages[target.conversation_id] = (messages[target.conversation_id] ?? []).map((m) =>
    m.id === sent.id ? { ...m, metadata: { ...media, forwarded: true } } : m
  );
  return { ...base, status: 'sent' };
}

const NO_ACTIONS: MessageActions = {
  react: false,
  edit: false,
  delete: false,
  delete_everyone: false,
  edit_window_secs: null,
  delete_everyone_window_secs: null,
};

const CONNECTORS: ConnectorInfo[] = [
  {
    id: 'whatsapp',
    name: 'WhatsApp',
    description: 'Scan QR code with WhatsApp on your phone',
    auth_type: 'qr',
    capabilities: ['text', 'media', 'read_receipts', 'groups', 'calls:audio', 'calls:video'],
    actions: {
      react: true,
      edit: true,
      delete: true,
      delete_everyone: true,
      edit_window_secs: 15 * 60,
      delete_everyone_window_secs: 2 * 24 * 60 * 60,
    },
  },
  {
    id: 'telegram',
    name: 'Telegram',
    description: 'Log in with your phone number',
    needs_api_keys: true,
    auth_type: 'phone',
    capabilities: ['text', 'media', 'read_receipts', 'groups', 'channels', 'calls:audio'],
    actions: NO_ACTIONS,
  },
  {
    id: 'signal',
    name: 'Signal',
    description: 'Register with your phone number',
    auth_type: 'phone',
    capabilities: ['text', 'media', 'read_receipts', 'groups'],
    actions: NO_ACTIONS,
  },
  {
    id: 'messenger',
    name: 'Messenger',
    description: 'Sign in with your Facebook account',
    auth_type: 'web',
    capabilities: ['text', 'media', 'read_receipts', 'groups'],
    actions: NO_ACTIONS,
  },
  {
    id: 'zalo',
    name: 'Zalo',
    description: 'Scan QR code with Zalo on your phone',
    auth_type: 'qr',
    capabilities: ['text', 'media', 'read_receipts', 'groups'],
    actions: NO_ACTIONS,
  },
  {
    id: 'workai',
    name: 'WorkAI',
    description: 'Sign in with your company account',
    auth_type: 'web',
    capabilities: ['text', 'media', 'groups'],
    actions: NO_ACTIONS,
  },
  {
    id: 'instagram',
    name: 'Instagram',
    description: 'Sign in on Instagram\'s own page',
    auth_type: 'web',
    capabilities: ['text', 'media', 'read_receipts', 'groups'],
    actions: NO_ACTIONS,
  },
  {
    id: 'email',
    name: 'Email',
    description: 'Gmail, Microsoft 365 or IMAP and SMTP',
    auth_type: 'email',
    capabilities: ['text'],
    actions: NO_ACTIONS,
  },
];

let accounts = [...DEMO_ACCOUNTS];
// Match a typo in a complete name or word in the standalone demo.
function demoMessageHits(query: string, scoped: Conversation[]): SearchMessageHit[] {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  const has = (text: string) => words.every((word) => text.toLowerCase().includes(word));
  return scoped.flatMap((conversation) => (messages[conversation.id] ?? []).flatMap((message) => {
    const filename = mediaFilename(message);
    const text = has(message.body) && message.body.replace(/^📎\s*/, '').trim() !== filename;
    const matched_filename = !text && filename && has(filename) ? filename : null;
    return text || matched_filename ? [{ message, conversation, matched_filename, typo: false }] : [];
  })).sort((a, b) => Date.parse(b.message.timestamp) - Date.parse(a.message.timestamp)).slice(0, 50);
}

function demoNameTypo(query: string, name: string): boolean {
  if (Math.abs(query.length - name.length) > 1) return false;
  let i = 0;
  while (i < query.length && query[i] === name[i]) i++;
  return query.slice(i + 1) === name.slice(i) ||
    query.slice(i) === name.slice(i + 1) ||
    query.slice(i + 1) === name.slice(i + 1) ||
    (query[i] === name[i + 1] && query[i + 1] === name[i] && query.slice(i + 2) === name.slice(i + 2));
}

let conversations = [...DEMO_CONVERSATIONS];
const messages = { ...DEMO_MESSAGES };
let workspaces: Workspace[] = [{ id: 'default', name: 'Default', builtin: true, sort_order: 0 }];
let priorityGroups: PriorityGroup[] = [];
function mockSchedule(schedule?: NoteSchedule): Pick<ChatNote, 'fire_at' | 'kind'> {
  if (schedule?.timer_secs) {
    return { fire_at: new Date(Date.now() + schedule.timer_secs * 1000).toISOString(), kind: 'timer' };
  }
  if (schedule?.alarm_at) return { fire_at: new Date(schedule.alarm_at).toISOString(), kind: 'alarm' };
  return { fire_at: null, kind: null };
}

let todos: ChatTodo[] = [];
let notes: ChatNote[] = [];
let forwardRules: ForwardRule[] = [];
let scheduledMessages: ScheduledMessage[] = [];
let appConfig: AppConfig = {
  appearance: { color_scheme: 'dark', theme_id: 'shuttle', datetime_format: '24h_full', font_scale: 1, tweakcn_css: null },
  notifications: {
    enabled: true,
    quiet_hours_enabled: false,
    quiet_hours_start: '22:00',
    quiet_hours_end: '08:00',
  },
  privacy: {
    crash_reports: false,
    usage_diagnostics: false,
    email_remote_images: false,
    email_image_senders: [],
  },
  email_undo_send_seconds: 5,
  sleep: {
    enabled: false,
    after_minutes: 5,
    check_minutes: 15,
  },
  channel_styles: {
    whatsapp: { tag: '#25D366' },
    telegram: { tag: '#2AABEE' },
    signal: { tag: '#3A76F0' },
    messenger: { tag: '#0084FF' },
    zalo: { tag: '#0068FF' },
    workai: { tag: '#7C3AED' },
    instagram: { tag: '#E1306C' },
    email: { tag: '#EA4335' },
  },
  media: { save_dir: null, ask_each_time: false, keep_days: 60 },
  ai: { openrouter_key_hint: '', model: '' },
  integrations: { giphy_key_hint: '' },
};

const listeners = new Set<(event: ShuttleEvent) => void>();

/** Deliver an event the way the core would, a moment after the action that caused it. */
function emitLater(event: ShuttleEvent) {
  setTimeout(() => listeners.forEach((fn) => fn(event)), 120);
}

/** "Anna" stands for an encrypted Messenger chat whose older messages wait for PIN 123456. */
const SECRET_CHAT = 'c2';
let mockHistory = 'locked';

export function syncConversation(accountId: string, conversationId: string) {
  if (conversationId !== SECRET_CHAT) return;
  const remote_id = conversations.find((c) => c.id === conversationId)?.remote_id;
  emitLater({ kind: 'history.state', payload: { account_id: accountId, remote_id, state: mockHistory } });
  const list = messages[conversationId] ?? [];
  if (mockHistory === 'open' && list[0] && !list.some((m) => m.id === 'old-0')) {
    const start = Date.parse(list[0].timestamp);
    const older = Array.from({ length: 30 }, (_, i): Message => ({
      ...list[0], id: `old-${i}`, remote_id: `old-${i}`, body: `Older message ${i + 1}`, metadata: {},
      timestamp: new Date(start - (30 - i) * 3_600_000).toISOString(),
    }));
    messages[conversationId] = [...older, ...list];
  }
  emitLater({ kind: 'chat.synced', payload: { account_id: accountId, remote_id, has_more: false } });
}

export async function unlockHistory(accountId: string, secret: string): Promise<void> {
  if (secret === '123456') mockHistory = 'open';
  emitLater({
    kind: 'history.state',
    payload: { account_id: accountId, state: mockHistory, error: mockHistory === 'open' ? undefined : 'Wrong PIN. Attempts left: 4' },
  });
}

function applyMockOp(conversationId: string, msg: Message, op: MessageOp): string | undefined {
  const conv = conversations.find((c) => c.id === conversationId);
  const account = accounts.find((a) => a.id === conv?.account_id);
  const actions = CONNECTORS.find((c) => c.id === account?.connector_id)?.actions;
  const offered = offeredActions(actions, msg);
  const allowed =
    op.kind === 'react' ? offered.react
    : op.kind === 'edit' ? offered.edit && op.text.trim() !== ''
    : op.kind === 'delete_for_everyone' ? offered.deleteForEveryone
    : offered.deleteForMe;
  if (!allowed) return 'Not allowed for this message';
  const list = messages[conversationId] ?? [];
  const base = { account_id: conv?.account_id, conversation_id: conversationId };
  if (op.kind === 'react') {
    const reactions = withMyReaction(msg.reactions, op.emoji);
    messages[conversationId] = list.map((m) => (m.id === msg.id ? { ...m, reactions } : m));
    emitLater({ kind: 'message.reactions', payload: { ...base, updates: [{ remote_id: msg.remote_id, reactions }] } });
  } else if (op.kind === 'delete_for_me') {
    messages[conversationId] = list.filter((m) => m.id !== msg.id);
    emitLater({ kind: 'message.removed', payload: { ...base, message_id: msg.id } });
  } else {
    const now = new Date().toISOString();
    const next: Message =
      op.kind === 'edit'
        ? { ...msg, body: op.text, metadata: { ...msg.metadata, edited_at: now } }
        : { ...msg, body: '', metadata: { revoked_at: now }, reactions: [] };
    messages[conversationId] = list.map((m) => (m.id === msg.id ? next : m));
    emitLater({ kind: 'message.updated', payload: { ...base, message: next } });
  }
  return undefined;
}

/** Browser preview of Settings, About: the same shape the Rust command returns. */
const MOCK_COMPONENTS: ComponentsOverview = {
  platform: 'linux-x86_64',
  expected_version: '0.0.0-dev',
  manifest_version: null,
  manifest_available: false,
  connectors: [
    {
      connector_id: 'whatsapp',
      connector_label: 'WhatsApp',
      components: [
        { id: 'script:whatsapp', label: 'Whatsapp connector', installed: true, optional: false, version: '0.0.0-dev', size: 18_400, source: 'managed' },
        { id: 'native:gowa', label: 'WhatsApp helper (GOWA)', installed: false, optional: false, version: null, size: 24_800_000, source: null },
      ],
    },
    {
      connector_id: 'telegram',
      connector_label: 'Telegram',
      components: [
        { id: 'script:telegram', label: 'Telegram connector', installed: false, optional: false, version: null, size: 21_000, source: null },
        { id: 'native:tdlib', label: 'Telegram library (TDLib)', installed: false, optional: false, version: null, size: 9_600_000, source: null },
      ],
    },
    {
      connector_id: 'signal',
      connector_label: 'Signal',
      components: [
        { id: 'script:signal', label: 'Signal connector', installed: false, optional: false, version: null, size: 19_500, source: null },
        { id: 'native:signal-cli', label: 'Signal CLI', installed: false, optional: false, version: null, size: 61_000_000, source: null },
      ],
    },
    {
      connector_id: 'messenger',
      connector_label: 'Messenger',
      components: [
        { id: 'program:messenger', label: 'Messenger connector', installed: true, optional: false, version: null, size: null, source: null },
      ],
    },
    {
      connector_id: 'zalo',
      connector_label: 'Zalo',
      components: [
        { id: 'program:zalo', label: 'Zalo connector', installed: true, optional: false, version: null, size: null, source: null },
      ],
    },
    {
      connector_id: 'instagram',
      connector_label: 'Instagram',
      components: [
        { id: 'program:instagram', label: 'Instagram connector', installed: true, optional: false, version: null, size: null, source: null },
      ],
    },
    {
      connector_id: 'email',
      connector_label: 'Email',
      components: [
        { id: 'native:email', label: 'Email connector', installed: false, optional: false, version: null, size: 4_000_000, source: null },
      ],
    },
  ],
};

function mockNetworkFilter<T extends { account_id: string }>(list: T[], connectorIds?: string[]): T[] {
  if (!connectorIds?.length) return list;
  const ok = new Set(accounts.filter((a) => connectorIds.includes(a.connector_id)).map((a) => a.id));
  return list.filter((c) => ok.has(c.account_id));
}

let composeDrafts: string | null = null;
const emailSettings: Record<string, EmailAccountSettings> = {};

export const mockApi = {
  listAccounts: async () => accounts,
  listConnectors: async () => CONNECTORS,
  diagnosticsReport: async (): Promise<DiagnosticsReport> => {
    const networks = CONNECTORS.map((connector) => {
      const list = accounts.filter((account) => account.connector_id === connector.id);
      const count = (status: Account['status']) => list.filter((account) => account.status === status).length;
      return {
        connector_id: connector.id,
        label: connector.name,
        total: list.length,
        connected: count('connected'),
        awaiting_auth: count('awaiting_auth'),
        error: count('error'),
        sleeping: count('sleeping'),
        disconnected: count('disconnected'),
        connecting: count('connecting'),
        disabled: list.filter((account) => account.disabled).length,
      };
    });
    const sum = (key: keyof (typeof networks)[number]) =>
      networks.reduce((total, network) => total + (network[key] as number), 0);
    const messageCount = Object.values(messages).reduce((total, list) => total + list.length, 0);
    return {
      generated_at: new Date().toISOString(),
      app: {
        version: '0.0.0-dev',
        build_channel: 'testing',
        git_commit: null,
        platform: 'web',
        uptime_seconds: 3720,
        process_cpu_percent: 4.2,
        process_memory_bytes: 180 * 1024 * 1024,
        sidecar_count: 2,
        sidecar_cpu_percent: 6.8,
        sidecar_memory_bytes: 240 * 1024 * 1024,
      },
      os: {
        name: 'Preview (web)',
        family: 'web',
        version: null,
        kernel: null,
        architecture: 'browser',
        distribution: null,
        session_type: null,
      },
      cpu: {
        brand: 'Preview CPU',
        vendor: null,
        physical_cores: 6,
        logical_cores: 12,
        usage_percent: 18.4,
        per_core_percent: [10, 20, 15, 25, 12, 17],
        frequency_mhz: 2600,
      },
      memory: {
        total_bytes: 16 * 1024 ** 3,
        used_bytes: 9 * 1024 ** 3,
        available_bytes: 7 * 1024 ** 3,
        free_bytes: 3 * 1024 ** 3,
        swap_total_bytes: 8 * 1024 ** 3,
        swap_used_bytes: 512 * 1024 ** 2,
        swap_free_bytes: 8 * 1024 ** 3 - 512 * 1024 ** 2,
      },
      storage: {
        app_data_bytes: 420 * 1024 ** 2,
        media_cache_bytes: 190 * 1024 ** 2,
        media_cache_files: 84,
        disks: [
          { name: 'Preview disk', mount: '/', file_system: 'ext4', total_bytes: 250 * 1024 ** 3, available_bytes: 90 * 1024 ** 3, used_bytes: 160 * 1024 ** 3, removable: false },
        ],
      },
      accounts: {
        total: sum('total'),
        connected: sum('connected'),
        awaiting_auth: sum('awaiting_auth'),
        error: sum('error'),
        sleeping: sum('sleeping'),
        disconnected: sum('disconnected'),
        connecting: sum('connecting'),
        disabled: sum('disabled'),
        networks,
      },
      data: { conversations: conversations.length, messages: messageCount },
      components: [
        { id: 'python-runtime', version: '3.13.2', source: 'system' },
        { id: 'script:whatsapp', version: '0.0.0-dev', source: 'managed' },
      ],
      logs: { last_30m: 4, last_60m: 6, oldest: new Date(Date.now() - 59 * 60_000).toISOString(), newest: new Date().toISOString() },
    };
  },
  diagnosticsLogs: async (minutes = 30, limit?: number): Promise<DiagnosticsLogs> => {
    const window = Math.max(1, Math.min(60, Math.round(minutes)));
    const count = window >= 60 ? 6 : 4;
    const all: DiagnosticsLogEntry[] = Array.from({ length: count }, (_, index) => ({
      at: new Date(Date.now() - (count - index) * 5 * 60_000).toISOString(),
      level: index === count - 1 ? 'WARN' : 'INFO',
      target: index % 2 === 0 ? 'connector' : 'shuttle_lib::connectors',
      message:
        index === count - 1
          ? 'sample warning: reconnect finished, no private data included'
          : 'sample log line: session connected',
    }));
    const entries = limit && all.length > limit ? all.slice(all.length - limit) : all;
    return { window_minutes: window, total: all.length, entries };
  },
  diagnosticsReportText: async (logMinutes = 30): Promise<string> => {
    const report = await mockApi.diagnosticsReport();
    const lines = [
      'Fedchat diagnostics report',
      `Generated: ${report.generated_at}`,
      '',
      '== Application ==',
      `Version: ${report.app.version}`,
      `Platform: ${report.app.platform}`,
      '',
      '== Operating system ==',
      `OS: ${report.os.name}`,
      '',
      '== Memory ==',
      `RAM: ${(report.memory.total_bytes / 1024 ** 3).toFixed(1)} GB total, ${(report.memory.available_bytes / 1024 ** 3).toFixed(1)} GB available`,
      '',
      '== Accounts ==',
      `Total: ${report.accounts.total}`,
    ];
    if (logMinutes > 0) {
      const logs = await mockApi.diagnosticsLogs(logMinutes);
      lines.push('', `== Redacted logs (last ${logs.window_minutes} minutes) ==`);
      for (const entry of logs.entries) lines.push(`${entry.at} ${entry.level} ${entry.target}: ${entry.message}`);
    }
    return lines.join('\n') + '\n';
  },
  componentsOverview: async () => MOCK_COMPONENTS,
  createAccount: async (connectorId: string, name: string) => {
    const a: Account = {
      id: crypto.randomUUID(),
      connector_id: connectorId,
      name,
      identity: null,
      status: 'awaiting_auth',
      metadata: {},
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
      disabled: false,
      muted: false,
      send_receipts: false,
    };
    accounts = [...accounts, a];
    return a;
  },
  deleteAccount: async (id: string) => {
    accounts = accounts.filter((a) => a.id !== id);
    conversations = conversations.filter((c) => c.account_id !== id);
  },
  // Answers like each network really does, so every result state can be seen in the demo.
  revokeAccountSession: async (
    id: string,
    options: { terminateOtherSessions?: boolean; deleteChats?: boolean } = {}
  ): Promise<SessionRevokeOutcome> => {
    await new Promise((r) => setTimeout(r, 250));
    const account = accounts.find((a) => a.id === id);
    accounts = accounts.map((a) => (a.id === id ? { ...a, status: 'disconnected' as const } : a));
    if (options.deleteChats) conversations = conversations.filter((c) => c.account_id !== id);
    emitLater({ kind: 'account.session.revoked', payload: { account_id: id } });
    // A banner can only be exercised by hand otherwise; this one fires on demand.
    emitLater({
      kind: 'account.session.alert',
      payload: {
        account_id: id,
        alert: 'session_opened_elsewhere',
        message:
          'This account was opened somewhere else. If that was not you, sign out everywhere.',
      },
    });
    switch (account?.connector_id) {
      case 'whatsapp':
        return {
          status: 'revoked',
          message: 'WhatsApp unlinked this device and its session keys were removed from this computer.',
        };
      case 'telegram':
        return {
          status: 'revoked',
          message: 'Telegram ended this app’s session. A copy of it no longer works.',
        };
      case 'instagram':
        return {
          status: 'requested',
          message:
            'Instagram accepted the sign-out request, but it cannot confirm that another copy of this login stops working. Check Meta Accounts Center.',
        };
      case 'messenger':
        return {
          status: 'requested',
          message:
            'Facebook accepted the sign-out request, but it cannot confirm that another copy of this login stops working. Check Meta Accounts Center.',
        };
      default:
        return {
          status: 'unsupported',
          message:
            'Fedchat removes your saved login from this computer. Revoke access or rotate the app password at your mail provider to end remote access.',
        };
    }
  },
  updateAccount: async (id: string, patch: AccountPatch) => {
    accounts = accounts.map((a) => (a.id === id ? { ...a, ...patch, metadata: { ...a.metadata, ...(patch.mail_sync_months != null ? { mail_sync_months: patch.mail_sync_months } : {}), ...(patch.accent_color ? { accent_color: patch.accent_color } : {}) } } : a));
    return accounts.find((a) => a.id === id)!;
  },
  reorderAccounts: async (ids: string[]) => {
    const rank = (id: string) => (ids.includes(id) ? ids.indexOf(id) : ids.length);
    accounts = [...accounts].sort((a, b) => rank(a.id) - rank(b.id));
  },
  wakeAccount: async (_accountId: string) => 'already running',
  setActiveAccount: async (_accountId: string | null) => {},
  connectAccount: async (_accountId?: string) => 'ok',
  listConversations: async (
    accountId?: string,
    workspaceId?: string,
    priorityGroup?: string,
    archivedOnly?: boolean,
    offset = 0,
    limit = 30,
    connectorIds?: string[]
  ) => {
    let list = accountId ? conversations.filter((c) => c.account_id === accountId) : conversations;
    list = mockNetworkFilter(list, connectorIds);
    list = list.filter((c) => (archivedOnly ? c.archived : !c.archived));
    if (workspaceId) list = list.filter((c) => (c.workspace_id ?? 'default') === workspaceId);
    if (priorityGroup) list = list.filter((c) => c.priority_group === priorityGroup);
    return list.slice(offset, offset + limit);
  },
  countConversations: async (
    accountId?: string,
    workspaceId?: string,
    priorityGroup?: string,
    archivedOnly?: boolean,
    connectorIds?: string[]
  ) => {
    let list = accountId ? conversations.filter((c) => c.account_id === accountId) : conversations;
    list = mockNetworkFilter(list, connectorIds);
    list = list.filter((c) => (archivedOnly ? c.archived : !c.archived));
    if (workspaceId) list = list.filter((c) => (c.workspace_id ?? 'default') === workspaceId);
    if (priorityGroup) list = list.filter((c) => c.priority_group === priorityGroup);
    return list.length;
  },
  listContacts: async (accountId: string): Promise<Contact[]> =>
    conversations
      .filter((c) => c.account_id === accountId && c.conversation_type === 'direct')
      .map((c) => ({
        id: c.id,
        account_id: c.account_id,
        remote_id: c.remote_id,
        display_name: c.title,
        avatar_url: null,
        metadata: { saved: true, has_chat: true },
      })),
  startConversation: async (accountId: string, remoteId: string, title: string) => {
    const existing = conversations.find((c) => c.account_id === accountId && c.remote_id === remoteId);
    if (existing) return existing;
    const conv: Conversation = {
      id: crypto.randomUUID(),
      account_id: accountId,
      remote_id: remoteId,
      contact_id: null,
      title: title || remoteId,
      conversation_type: 'direct',
      unread_count: 0,
      last_message_at: new Date().toISOString(),
      last_message_preview: '',
      pinned: false,
      archived: false,
      muted: false,
      metadata: {},
    };
    conversations = [conv, ...conversations];
    return conv;
  },
  checkWhatsappNumber: async (_phone: string): Promise<boolean | null> => true,
  createGroup: async (accountId: string, title: string, _participants: string[]) => {
    const conv: Conversation = {
      id: crypto.randomUUID(),
      account_id: accountId,
      remote_id: `g-${crypto.randomUUID()}`,
      contact_id: null,
      title,
      conversation_type: 'group',
      unread_count: 0,
      last_message_at: new Date().toISOString(),
      last_message_preview: '',
      pinned: false,
      archived: false,
      muted: false,
      metadata: {},
    };
    conversations = [conv, ...conversations];
  },
  updateConversation: async (id: string, patch: ConversationPatch) => {
    conversations = conversations.map((c) => {
      if (c.id !== id) return c;
      if (patch.nickname === undefined) return { ...c, ...patch };
      const real = c.network_title ?? c.title;
      const nickname = patch.nickname.trim() || null;
      return { ...c, nickname, title: nickname ?? real, network_title: nickname ? real : null };
    });
    return conversations.find((c) => c.id === id)!;
  },
  setChatBackground: async (id: string, choice: { color: string; end: string; picture: string | null; keep_picture: boolean }) => {
    conversations = conversations.map((c) => {
      if (c.id !== id) return c;
      const old = (c.metadata.background as { picture?: string } | undefined)?.picture ?? '';
      const picture = choice.picture ? `data:image/jpeg;base64,${choice.picture}` : choice.keep_picture ? old : '';
      const background = choice.color || picture ? { color: choice.color, end: choice.end, picture } : false;
      return { ...c, metadata: { ...c.metadata, background } };
    });
    return conversations.find((c) => c.id === id)!;
  },
  getMessagePage: async (
    conversationId: string,
    anchor: MessageAnchor = { kind: 'newest' },
    limit = 50
  ): Promise<MessagePage> => {
    const all = messages[conversationId] ?? [];
    const at = (id: string) => all.findIndex((m) => m.id === id);
    const unread = anchor.kind === 'open'
      ? conversations.find((c) => c.id === conversationId)?.unread_count ?? 0
      : 0;
    const firstUnread = unread > 0
      ? all.filter((m) => m.direction === 'inbound').at(-unread)
      : undefined;
    const messageId = 'message_id' in anchor ? anchor.message_id : firstUnread?.id;
    if (!messageId) {
      return {
        messages: all.slice(-limit),
        has_older: all.length > limit,
        has_newer: false,
      };
    }
    const index = at(messageId);
    if (index < 0) return { messages: [], has_older: false, has_newer: false };
    if (anchor.kind === 'before') {
      const end = index;
      const start = Math.max(0, end - limit);
      return {
        messages: all.slice(start, end),
        has_older: start > 0,
        has_newer: true,
      };
    }
    if (anchor.kind === 'after') {
      const start = index + 1;
      const end = Math.min(all.length, start + limit);
      return {
        messages: all.slice(start, end),
        has_older: true,
        has_newer: end < all.length,
      };
    }
    if (anchor.kind === 'from') {
      const start = Math.max(0, index - limit + 1);
      return {
        messages: all.slice(start, index + 1),
        has_older: start > 0,
        has_newer: index < all.length - 1,
      };
    }
    const half = Math.max(1, Math.floor(limit / 2));
    const start = Math.max(0, index - half + 1);
    const end = Math.min(all.length, index + (limit - half) + 1);
    return {
      messages: all.slice(start, end),
      has_older: start > 0,
      has_newer: end < all.length,
      first_unread_message_id: firstUnread?.id,
    };
  },
  sendMessage: async (
    _accountId: string,
    conversationId: string,
    text: string,
    replyToMessageId: string | null = null
  ) => {
    const original = replyToMessageId
      ? (messages[conversationId] ?? []).find((m) => m.id === replyToMessageId)
      : undefined;
    const id = crypto.randomUUID();
    const msg: Message = {
      id,
      conversation_id: conversationId,
      // The mock "sends" at once, so the message has a network id like an echoed send.
      remote_id: `mock-${id}`,
      sender_id: null,
      sender_name: 'You',
      direction: 'outbound',
      body: text,
      timestamp: new Date().toISOString(),
      status: 'sent',
      metadata: original?.remote_id ? { reply_to: { remote_id: original.remote_id } } : {},
      reply: original?.remote_id
        ? {
            remote_id: original.remote_id,
            message_id: original.id,
            sender_name: original.direction === 'outbound' ? 'You' : (original.sender_name ?? undefined),
            from_me: original.direction === 'outbound',
            snippet: original.body.slice(0, 160),
            available: true,
          }
        : undefined,
    };
    messages[conversationId] = [...(messages[conversationId] ?? []), msg];
    conversations = conversations.map((c) =>
      c.id === conversationId
        ? {
            ...c,
            last_message_preview: text,
            last_message_at: msg.timestamp,
            last_message_from_me: true,
            last_message_sender_id: null,
            last_message_sender_name: null,
          }
        : c
    );
    return msg;
  },
  sendAttachment: async (accountId: string, conversationId: string, attachment: AttachmentPayload) => {
    await new Promise((resolve) => setTimeout(resolve, 150)); // roughly what an upload feels like
    const body = attachment.caption || attachment.filename || `[${attachment.kind}]`;
    const msg = await mockApi.sendMessage(accountId, conversationId, body, attachment.reply_to_message_id ?? null);
    if (attachment.data_base64) {
      msg.metadata = {
        ...msg.metadata,
        media_type: attachment.kind,
        media_data: `data:${attachment.mime};base64,${attachment.data_base64}`,
        mime: attachment.mime,
        filename: attachment.filename,
      };
    }
    if (attachment.kind === 'image' && !attachment.caption) {
      conversations = conversations.map((c) => (c.id === conversationId ? { ...c, last_message_preview: '[image]' } : c));
    }
    return msg;
  },
  sendEmailMessage: async (_accountId: string, conversationId: string, payload: EmailSendPayload) =>
    mockApi.sendMessage(_accountId, conversationId, payload.text, payload.reply_to_message_id ?? null),
  loadComposeDrafts: async () => composeDrafts,
  setAsideComposeDrafts: async () => {
    composeDrafts = null;
    return 'compose-drafts.enc.damaged';
  },
  findSentMessage: async (_accountId: string, _messageId: string): Promise<Message | null> => null,
  getEmailSharedMailbox: async (_accountId: string): Promise<string | null> => null,
  saveEmailDraft: async (
    _accountId: string,
    _conversationId: string,
    _payload: EmailSendPayload
  ): Promise<string | null> => null,

  deleteEmailDraft: async (_accountId: string, _conversationId: string) => {},

  discardEmailCompose: async (_accountId: string, _conversationId: string) => false,

  saveComposeDrafts: async (json: string) => {
    composeDrafts = json;
  },
  getEmailAccountSettings: async (accountId: string): Promise<EmailAccountSettings> =>
    emailSettings[accountId] ?? { display_name: '', signature_html: '', signature_on_reply: true, aliases: [] },
  setEmailAccountSettings: async (accountId: string, settings: EmailAccountSettings) => {
    emailSettings[accountId] = settings;
  },
  respondEmailInvite: async (conversationId: string, messageId: string, response: string) => {
    const msg = messages[conversationId]?.find((m) => m.id === messageId);
    if (msg) msg.metadata = { ...msg.metadata, email_invite_response: response };
  },
  unsubscribeEmail: async (_conversationId: string, _messageId: string) => ({ done: true, open_url: null }),
  markRead: async (conversationId: string) => {
    conversations = conversations.map((c) =>
      c.id === conversationId ? { ...c, unread_count: 0 } : c
    );
  },
  markUnread: async (conversationId: string) => {
    conversations = conversations.map((c) =>
      c.id === conversationId ? { ...c, unread_count: Math.max(1, c.unread_count) } : c
    );
  },
  searchMessages: async (query: string, conversationId: string): Promise<SearchMessageHit[]> =>
    demoMessageHits(query, conversations.filter((c) => c.id === conversationId)),
  searchInbox: async (
    query: string, accountIds: string[] | null, onEvent: (event: SearchEvent) => void
  ): Promise<void> => {
    const nameQuery = query.trim().toLowerCase().replace(/\s+/g, ' ');
    if (!nameQuery) return;
    const scoped = conversations.filter((c) => !c.remote_id.toLowerCase().startsWith('status@') &&
      (!accountIds || accountIds.includes(c.account_id)));
    const names = scoped.flatMap((conversation) => {
      const title = conversation.title.toLowerCase().trim().replace(/\s+/g, ' ');
      const typo = nameQuery.length >= 4 && [title, ...title.split(' ')].some((name) => demoNameTypo(nameQuery, name));
      const rank = title === nameQuery ? 0 : title.startsWith(nameQuery) ? 1 : title.includes(` ${nameQuery}`) ? 2 :
        nameQuery.length >= 3 && title.includes(nameQuery) ? 3 : typo ? 4 : null;
      return rank === null ? [] : [{ conversation, rank }];
    }).sort((a, b) => a.rank - b.rank || Date.parse(b.conversation.last_message_at ?? '') - Date.parse(a.conversation.last_message_at ?? ''))
      .slice(0, 50).map(({ conversation }) => ({ conversation }));
    onEvent({ kind: 'found', names, messages: [] });
    await new Promise((resolve) => setTimeout(resolve, 60));
    onEvent({ kind: 'found', names: [], messages: demoMessageHits(query, scoped) });
    onEvent({ kind: 'local_done', mail: false });
  },
  searchConversations: async (query: string) => {
    const q = query.toLowerCase();
    return conversations.filter(
      (c) =>
        c.title.toLowerCase().includes(q) ||
        (c.last_message_preview?.toLowerCase().includes(q) ?? false)
    );
  },
  totalUnread: async () =>
    conversations.reduce((s, c) => {
      if (c.archived || c.muted) return s;
      const account = accounts.find((a) => a.id === c.account_id);
      if (account?.muted) return s;
      return s + c.unread_count;
    }, 0),
  getAppConfig: async () => appConfig,
  saveAppConfig: async (cfg: AppConfig) => {
    appConfig = cfg;
    return cfg;
  },
  setApiKey: async (kind: 'openrouter' | 'giphy', value: string) => {
    const hint = value.trim() ? `${value.trim().slice(0, 3)}…${value.trim().slice(-3)}` : '';
    appConfig =
      kind === 'openrouter'
        ? { ...appConfig, ai: { model: '', ...appConfig.ai, openrouter_key_hint: hint } }
        : { ...appConfig, integrations: { giphy_key_hint: hint } };
    return appConfig;
  },
  getGiphyKey: async () => '',
  listWorkspaces: async () => workspaces,
  createWorkspace: async (name: string) => {
    const w: Workspace = { id: crypto.randomUUID(), name, builtin: false, sort_order: workspaces.length };
    workspaces = [...workspaces, w];
    return w;
  },
  renameWorkspace: async (id: string, name: string) => {
    workspaces = workspaces.map((w) => (w.id === id ? { ...w, name } : w));
  },
  deleteWorkspace: async (id: string) => {
    workspaces = workspaces.filter((w) => w.id !== id);
  },
  listPriorityGroups: async () => priorityGroups,
  createPriorityGroup: async (name: string, color?: string) => {
    const g: PriorityGroup = {
      id: crypto.randomUUID(),
      name,
      color: color ?? '#888',
      builtin: false,
      sort_order: priorityGroups.length,
    };
    priorityGroups = [...priorityGroups, g];
    return g;
  },
  listTodos: async (conversationId: string) => todos.filter((t) => t.conversation_id === conversationId),
  addTodo: async (
    conversationId: string,
    accountId: string,
    body: string,
    dueAt?: string,
    messageRef?: { id: string; snippet: string }
  ) => {
    const t: ChatTodo = {
      id: crypto.randomUUID(),
      conversation_id: conversationId,
      account_id: accountId,
      body,
      due_at: dueAt ?? null,
      done: false,
      created_at: new Date().toISOString(),
      message_id: messageRef?.id ?? null,
      message_snippet: messageRef?.snippet ?? null,
    };
    todos = [...todos, t];
    return t;
  },
  setTodoDone: async (id: string, done: boolean) => {
    todos = todos.map((t) => (t.id === id ? { ...t, done } : t));
  },
  deleteTodo: async (id: string) => {
    todos = todos.filter((t) => t.id !== id);
  },
  listNotes: async (conversationId: string) => notes.filter((n) => n.conversation_id === conversationId),
  addNote: async (
    conversationId: string,
    accountId: string,
    body: string,
    opts: { messageRef?: { id: string; snippet: string }; schedule?: NoteSchedule } = {}
  ) => {
    const n: ChatNote = {
      id: crypto.randomUUID(),
      conversation_id: conversationId,
      account_id: accountId,
      body,
      message_id: opts.messageRef?.id ?? null,
      message_snippet: opts.messageRef?.snippet ?? null,
      ...mockSchedule(opts.schedule),
      fired: false,
      created_at: new Date().toISOString(),
    };
    notes = [...notes, n];
    return n;
  },
  updateNote: async (
    id: string,
    patch: { body?: string; schedule?: NoteSchedule; clearSchedule?: boolean }
  ) => {
    let updated: ChatNote | undefined;
    notes = notes.map((n) => {
      if (n.id !== id) return n;
      updated = {
        ...n,
        body: patch.body ?? n.body,
        ...(patch.schedule
          ? { ...mockSchedule(patch.schedule), fired: false }
          : patch.clearSchedule
            ? { fire_at: null, kind: null, fired: false }
            : {}),
      };
      return updated;
    });
    if (!updated) throw new Error('note not found');
    return updated;
  },
  deleteNote: async (id: string) => {
    notes = notes.filter((n) => n.id !== id);
  },
  listForwardRules: async () => forwardRules,
  createForwardRule: async (draft: ForwardRuleDraft) => {
    const rule: ForwardRule = {
      id: crypto.randomUUID(),
      enabled: true,
      source_account_id: draft.source_account_id ?? null,
      source_conversation_id: draft.source_conversation_id ?? null,
      source_workspace_id: draft.source_workspace_id ?? null,
      dest_account_id: draft.dest_account_id,
      dest_conversation_id: draft.dest_conversation_id,
      inbound_only: draft.inbound_only ?? true,
      include_self: draft.include_self ?? false,
      keyword: draft.keyword ?? null,
      prefix: draft.prefix ?? null,
      suffix: draft.suffix ?? null,
      strip_sender: draft.strip_sender ?? false,
      skip_if_forwarded: draft.skip_if_forwarded ?? true,
      delay_seconds: draft.delay_seconds ?? 0,
      created_at: new Date().toISOString(),
    };
    forwardRules = [rule, ...forwardRules];
    return rule;
  },
  updateForwardRule: async (id: string, patch: ForwardRulePatch) => {
    forwardRules = forwardRules.map((rule) =>
      rule.id === id
        ? {
            ...rule,
            ...patch,
            source_account_id: patch.clear_source_account ? null : patch.source_account_id ?? rule.source_account_id,
            source_conversation_id: patch.clear_source_conversation ? null : patch.source_conversation_id ?? rule.source_conversation_id,
            source_workspace_id: patch.clear_source_workspace ? null : patch.source_workspace_id ?? rule.source_workspace_id,
            keyword: patch.clear_keyword ? null : patch.keyword ?? rule.keyword,
            prefix: patch.clear_prefix ? null : patch.prefix ?? rule.prefix,
            suffix: patch.clear_suffix ? null : patch.suffix ?? rule.suffix,
          }
        : rule
    );
    return forwardRules.find((rule) => rule.id === id)!;
  },
  deleteForwardRule: async (id: string) => {
    forwardRules = forwardRules.filter((rule) => rule.id !== id);
  },
  listScheduledMessages: async (includeSent = false) =>
    includeSent ? scheduledMessages : scheduledMessages.filter((msg) => !msg.sent),
  scheduleMessage: async (draft: ScheduleMessageDraft) => {
    const msg: ScheduledMessage = {
      id: crypto.randomUUID(),
      source_account_id: draft.source_account_id ?? null,
      source_conversation_id: draft.source_conversation_id ?? null,
      source_message_id: draft.source_message_id ?? null,
      dest_account_id: draft.dest_account_id,
      dest_conversation_id: draft.dest_conversation_id,
      body: draft.body,
      send_at: draft.send_at,
      sent: false,
      created_at: new Date().toISOString(),
      attempts: 0,
      last_error: null,
      failed: false,
    };
    scheduledMessages = [...scheduledMessages, msg];
    return msg;
  },
  deleteScheduledMessage: async (id: string) => {
    scheduledMessages = scheduledMessages.filter((msg) => msg.id !== id);
  },
  updateScheduledMessage: async (id: string, patch: { body?: string; send_at?: string }) => {
    scheduledMessages = scheduledMessages.map((msg) =>
      msg.id === id && !msg.sent
        ? {
            ...msg,
            body: patch.body ?? msg.body,
            send_at: patch.send_at ?? msg.send_at,
          }
        : msg
    );
    return scheduledMessages.find((msg) => msg.id === id)!;
  },
  exportBackup: async (_path: string, _password: string, includeMessages = true, includeMedia = false) =>
    ({
      exported_at: new Date().toISOString(),
      includes_messages: includeMessages,
      includes_media: includeMedia,
    }) satisfies BackupManifest,
  restoreBackup: async (_path?: string, _password?: string) => {},
  applyMessageOp: async (conversationId: string, messageIds: string[], op: MessageOp): Promise<MessageOpResult[]> =>
    messageIds.map((id) => {
      const msg = (messages[conversationId] ?? []).find((m) => m.id === id);
      const error = msg ? applyMockOp(conversationId, msg, op) : 'Message not found';
      return error ? { message_id: id, error } : { message_id: id };
    }),
  forwardMessages: async (
    sourceConversationId: string,
    messageIds: string[],
    targets: ForwardTarget[],
    sendAt: string | null
  ): Promise<ForwardResult[]> => {
    await new Promise((r) => setTimeout(r, 400));
    const stored = messages[sourceConversationId] ?? [];
    const sources = messageIds
      .map((id) => stored.find((m) => m.id === id))
      .filter((m): m is Message => !!m)
      .sort((a, b) => a.timestamp.localeCompare(b.timestamp));
    const results: ForwardResult[] = [];
    for (const target of targets) {
      for (const msg of sources) results.push(await mockForwardOne(target, msg, sendAt));
    }
    return results;
  },
  starMessage: async (messageId: string, starred: boolean): Promise<Message> => {
    for (const [conversationId, list] of Object.entries(messages)) {
      const found = list.find((m) => m.id === messageId);
      if (!found) continue;
      const next = { ...found, starred };
      messages[conversationId] = list.map((m) => (m === found ? next : m));
      return next;
    }
    throw new Error('Message not found');
  },
  senderContact: async (accountId: string, senderId: string): Promise<SenderContact> => ({
    conversation:
      conversations.find((c) => c.account_id === accountId && c.conversation_type === 'direct' && c.remote_id === senderId) ?? null,
    contact: null,
  }),
  translateText: async (conversationId: string, messageIds: string[], target: string): Promise<Translation[]> => {
    if (!appConfig.ai?.openrouter_key_hint) throw { kind: 'not_configured' };
    await new Promise((r) => setTimeout(r, 300));
    return messageIds.map((id) => {
      const body = (messages[conversationId] ?? []).find((m) => m.id === id)?.body ?? '';
      return body.trim()
        ? { message_id: id, text: `(${target}) ${body}` }
        : { message_id: id, error: 'Nothing to translate' };
    });
  },
  onShuttleEvent: async (handler: (event: ShuttleEvent) => void) => {
    listeners.add(handler);
    emitLater({
      kind: 'status.feed',
      payload: { account_id: 'wa-1', items: DEMO_STATUSES.filter((item) => item.account_id === 'wa-1') },
    });
    emitLater({
      kind: 'status.feed',
      payload: { account_id: 'tg-1', items: DEMO_STATUSES.filter((item) => item.account_id === 'tg-1') },
    });
    return () => {
      listeners.delete(handler);
    };
  },
};

export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

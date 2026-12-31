export type SettingsTab =
  | 'accounts'
  | 'workspaces'
  | 'appearance'
  | 'notifications'
  | 'keyboard'
  | 'email'
  | 'media'
  | 'routing'
  | 'privacy'
  | 'integrations'
  | 'backup'
  | 'performance'
  | 'diagnostics'
  | 'about';

export interface SettingEntry {
  tab: SettingsTab;
  /** How the setting's heading or label starts on screen; opening a result scrolls to it. */
  label: string;
  /** Other words people type for it. */
  terms?: string;
}

const SETTINGS: SettingEntry[] = [
  { tab: 'accounts', label: 'Accounts', terms: 'add login network whatsapp telegram signal messenger zalo instagram workai email' },
  { tab: 'accounts', label: 'Mute notifications', terms: 'silence account' },
  { tab: 'accounts', label: 'Send read receipts', terms: 'blue ticks seen' },
  { tab: 'accounts', label: 'Sleep when idle', terms: 'hibernate account' },
  { tab: 'accounts', label: 'Position in the sidebar', terms: 'order reorder move' },
  { tab: 'accounts', label: 'Sign out everywhere', terms: 'log out session device' },
  { tab: 'accounts', label: 'Remove account', terms: 'delete' },
  { tab: 'workspaces', label: 'Workspaces', terms: 'group' },
  { tab: 'workspaces', label: 'Priorities', terms: 'labels tags' },
  { tab: 'appearance', label: 'Dark mode', terms: 'light theme night schedule sunset' },
  { tab: 'appearance', label: 'Text size', terms: 'font scale zoom' },
  { tab: 'appearance', label: 'Chat list date and time', terms: 'format clock 12 24 hour' },
  { tab: 'appearance', label: 'Network colours', terms: 'channel color' },
  { tab: 'appearance', label: 'Themes', terms: 'tweakcn preset custom colours fonts' },
  { tab: 'notifications', label: 'Desktop notifications', terms: 'alerts' },
  { tab: 'notifications', label: 'Quiet hours', terms: 'do not disturb night' },
  { tab: 'keyboard', label: 'Keyboard shortcuts', terms: 'keys hotkeys' },
  { tab: 'email', label: 'Undo send', terms: 'delay unsend recall' },
  { tab: 'email', label: 'Remote images', terms: 'tracking pixels load' },
  { tab: 'media', label: 'Saving', terms: 'download folder location' },
  { tab: 'media', label: 'Downloaded media', terms: 'cache clear storage disk days' },
  { tab: 'media', label: 'Auto-download', terms: 'images videos files' },
  { tab: 'routing', label: 'Forwarding rules', terms: 'route automatic' },
  { tab: 'routing', label: 'Scheduled messages', terms: 'send later' },
  { tab: 'privacy', label: 'Anonymous diagnostics', terms: 'telemetry crash reports usage analytics' },
  { tab: 'privacy', label: 'Link and map previews', terms: 'cards location ip' },
  { tab: 'integrations', label: 'AI and translation', terms: 'openrouter api key model translate' },
  { tab: 'integrations', label: 'GIFs and stickers', terms: 'giphy api key' },
  { tab: 'backup', label: 'Backup', terms: 'export restore import password' },
  { tab: 'performance', label: 'Performance', terms: 'memory ram unload tray webgl' },
  { tab: 'performance', label: 'Account sleep', terms: 'hibernate idle memory' },
  { tab: 'diagnostics', label: 'Diagnostics', terms: 'logs report bug system' },
  { tab: 'about', label: 'About Fedchat', terms: 'version update licence license' },
  { tab: 'about', label: 'Feedback', terms: 'bug idea contact' },
];

const wordsOf = (text: string) => text.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean);

/** Settings where every typed word starts a word of the label or its terms; label hits first. */
export function searchSettings(query: string): SettingEntry[] {
  const words = wordsOf(query);
  if (!words.length) return [];
  const hits = (text: string) => {
    const have = wordsOf(text);
    return words.every((word) => have.some((h) => h.startsWith(word)));
  };
  const inLabel = SETTINGS.filter((s) => hits(s.label));
  const inTerms = SETTINGS.filter((s) => !inLabel.includes(s) && hits(`${s.label} ${s.terms ?? ''}`));
  return [...inLabel, ...inTerms];
}

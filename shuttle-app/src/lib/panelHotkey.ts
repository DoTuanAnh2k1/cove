/** The desktop shortcut that opens the panel, in GNOME's spelling (`<Control>grave`). */

const KEYS: Record<string, string> = {
  Backquote: 'grave',
  Space: 'space',
  Minus: 'minus',
  Equal: 'equal',
  BracketLeft: 'bracketleft',
  BracketRight: 'bracketright',
  Backslash: 'backslash',
  Semicolon: 'semicolon',
  Quote: 'apostrophe',
  Comma: 'comma',
  Period: 'period',
  Slash: 'slash',
};

const LABELS: Record<string, string> = {
  grave: '`', space: 'Space', minus: '-', equal: '=', bracketleft: '[', bracketright: ']',
  backslash: '\\', semicolon: ';', apostrophe: "'", comma: ',', period: '.', slash: '/',
};

type Keys = Pick<KeyboardEvent, 'code' | 'ctrlKey' | 'altKey' | 'metaKey' | 'shiftKey'>;

/** The shortcut being pressed, or null until it has a modifier and a usable key. */
export function hotkeyFromEvent(e: Keys): string | null {
  const key =
    KEYS[e.code] ??
    /^Key([A-Z])$/.exec(e.code)?.[1].toLowerCase() ??
    /^Digit(\d)$/.exec(e.code)?.[1] ??
    /^(F\d{1,2})$/.exec(e.code)?.[1];
  if (!key || !(e.ctrlKey || e.altKey || e.metaKey)) return null;
  const mods = [e.ctrlKey && '<Control>', e.altKey && '<Alt>', e.metaKey && '<Super>', e.shiftKey && '<Shift>'];
  return mods.filter(Boolean).join('') + key;
}

/** "Ctrl + `" for the settings page. */
export function hotkeyLabel(binding: string): string {
  const mods = [...binding.matchAll(/<(\w+)>/g)].map((m) => (m[1] === 'Control' ? 'Ctrl' : m[1]));
  const key = binding.replace(/<\w+>/g, '');
  return [...mods, LABELS[key] ?? key.toUpperCase()].join(' + ');
}

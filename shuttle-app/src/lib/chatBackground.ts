/** The look of one chat: the bubbles' first and last colour, and a picture behind them. */
export interface ChatLook {
  color: string | null;
  end: string | null;
  picture: string | null;
  /** Colours of the page behind the messages, top to bottom. Empty: a dark shade of the bubbles. */
  backdrop: string[];
  /** Colours and text colour of the bubbles that arrive, when the theme sets them. */
  incoming: string[];
  incomingText: string | null;
}

/** What to store: a new picture as base64, or `keep_picture` for the one already there. */
export interface ChatBackgroundChoice {
  color: string;
  end: string;
  picture: string | null;
  keep_picture: boolean;
}

export const PRESETS: { name: string; color: string; end: string }[] = [
  { name: 'Rose', color: '#ff5ca1', end: '#a033ff' },
  { name: 'Coral', color: '#ff7a59', end: '#e0366f' },
  { name: 'Amber', color: '#f2a33a', end: '#d9622b' },
  { name: 'Moss', color: '#8bb33d', end: '#2f8a5b' },
  { name: 'Mint', color: '#2fc6a0', end: '#1b7fa8' },
  { name: 'Sky', color: '#38a9f0', end: '#3d63e0' },
  { name: 'Violet', color: '#8b6cf6', end: '#5a3fd0' },
  { name: 'Slate', color: '#7c8aa8', end: '#4b5877' },
];

function read(value: unknown): ChatLook | null {
  if (!value || typeof value !== 'object') return null;
  const { color, end, picture, backdrop, incoming, incoming_text } = value as Record<string, unknown>;
  const hex = (v: unknown) => (typeof v === 'string' && /^#[0-9a-f]{6}$/i.test(v) ? v : null);
  const list = (v: unknown) => (Array.isArray(v) ? v.map(hex).filter((c) => c !== null) : []);
  const look = {
    color: hex(color),
    end: hex(end) ?? hex(color),
    picture: typeof picture === 'string' && picture ? picture : null,
    backdrop: list(backdrop),
    incoming: list(incoming),
    incomingText: hex(incoming_text),
  };
  return look.color || look.picture ? look : null;
}

/** The background chosen in this app. */
export const ownLook = (metadata: Record<string, unknown> | undefined): ChatLook | null => read(metadata?.background);

/** What the chat wears: the background chosen here, else the theme set on its own network. */
export const chatLook = (metadata: Record<string, unknown> | undefined): ChatLook | null =>
  ownLook(metadata) ?? read(metadata?.theme);

const light = (hex: string) => {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const v = parseInt(hex.slice(i, i + 2), 16) / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};

/** Black or white, whichever reads better on every one of the colours. */
export function textOn(...colors: string[]): string {
  const levels = colors.map(light);
  const white = Math.min(...levels.map((l) => 1.05 / (l + 0.05)));
  const black = Math.min(...levels.map((l) => (l + 0.05) / 0.05));
  // White is what a chat app is expected to use, so black has to be clearly better.
  return black > white * 3 ? '#0b0f1b' : '#ffffff';
}

const blend = (colors: string[]) => `linear-gradient(${colors.length > 1 ? colors.join(', ') : `${colors[0]}, ${colors[0]}`})`;

/** The look as CSS variables for the chat and its preview. */
export function lookStyle(look: ChatLook | null): string {
  if (!look) return '';
  let css = '';
  if (look.color) {
    const end = look.end ?? look.color;
    css += `--theme: ${look.color}; --theme-end: ${end}; --on-theme: ${textOn(look.color, end)};`;
  }
  if (look.backdrop.length) css += `--back-top: ${look.backdrop[0]}; --backdrop: ${blend(look.backdrop)};`;
  if (look.incoming.length) css += `--incoming: ${blend(look.incoming)}; --on-incoming: ${look.incomingText ?? textOn(...look.incoming)};`;
  return css;
}

/** Longest side a picture keeps: enough for a tall panel on a sharp screen. */
export const PICTURE_SIDE = 1800;

export function fitWithin(width: number, height: number, side = PICTURE_SIDE): [number, number] {
  const scale = Math.min(1, side / Math.max(width, height));
  return [Math.max(1, Math.round(width * scale)), Math.max(1, Math.round(height * scale))];
}

/** Shrink a chosen picture to a JPEG data URL. Drawing it again also drops its location data. */
export async function preparePicture(file: File): Promise<string> {
  const source = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(new Error('That picture could not be read'));
    reader.readAsDataURL(file);
  });
  const image = new Image();
  image.src = source;
  await image.decode().catch(() => {
    throw new Error('That file is not a picture this app can show');
  });
  const canvas = document.createElement('canvas');
  [canvas.width, canvas.height] = fitWithin(image.naturalWidth, image.naturalHeight);
  const pen = canvas.getContext('2d');
  if (!pen) throw new Error('That picture could not be prepared');
  pen.fillStyle = '#181e38';
  pen.fillRect(0, 0, canvas.width, canvas.height);
  pen.drawImage(image, 0, 0, canvas.width, canvas.height);
  return canvas.toDataURL('image/jpeg', 0.86);
}

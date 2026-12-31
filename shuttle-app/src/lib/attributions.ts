export interface AttributionEntry {
  name: string;
  role: string;
  license: string;
  url?: string;
  notes?: string;
}

export interface AttributionSection {
  title: string;
  entries: AttributionEntry[];
}

export const SHUTTLE_LICENSE = {
  name: 'Fedchat',
  license: 'AGPL-3.0-or-later',
  url: 'https://github.com/DoTuanAnh2k1/fedchat/blob/main/LICENSE',
  summary:
    '© 2026 DoTuanAnh2k1 and Fedchat contributors, © 2026 Mohammed Sheese Sheikh and Shuttle contributors. Free software under the GNU AGPL v3 or later, without any warranty.',
  sourceUrl: 'https://github.com/DoTuanAnh2k1/fedchat',
} as const;

export const ATTRIBUTION_SECTIONS: AttributionSection[] = [
  {
    title: 'Desktop application',
    entries: [
      {
        name: 'Tauri 2',
        role: 'Desktop shell, IPC, bundling',
        license: 'MIT OR Apache-2.0',
        url: 'https://github.com/tauri-apps/tauri',
      },
      {
        name: 'Svelte 5 / SvelteKit',
        role: 'User interface',
        license: 'MIT',
        url: 'https://github.com/sveltejs/svelte',
      },
      {
        name: 'Vite',
        role: 'Frontend build tool',
        license: 'MIT',
        url: 'https://github.com/vitejs/vite',
      },
      {
        name: 'emoji-picker-element',
        role: 'Emoji picker',
        license: 'Apache-2.0',
        url: 'https://github.com/nolanlawson/emoji-picker-element',
      },
      {
        name: 'Giphy JS SDK',
        role: 'GIF and sticker search',
        license: 'MIT',
        url: 'https://github.com/Giphy/giphy-js',
      },
      {
        name: 'Simple Icons',
        role: 'Network logos',
        license: 'CC0-1.0',
        url: 'https://github.com/simple-icons/simple-icons',
        notes: 'The logos remain trademarks of their owners',
      },
      {
        name: 'Lucide',
        role: 'Settings and account setup icons',
        license: 'ISC',
        url: 'https://github.com/lucide-icons/lucide',
      },
      {
        name: 'SunCalc',
        role: 'Sunrise and sunset times for the automatic theme',
        license: 'BSD-2-Clause',
        url: 'https://github.com/mourner/suncalc',
      },
      {
        name: 'qrcode-generator',
        role: 'Draws the Telegram login QR code',
        license: 'MIT',
        url: 'https://github.com/kazuhikoarase/qrcode-generator',
      },
      {
        name: 'libphonenumber-js',
        role: 'Parses international phone numbers for the chat header country',
        license: 'MIT',
        url: 'https://github.com/catamphetamine/libphonenumber-js',
      },
      {
        name: 'countries-and-timezones',
        role: 'Country names and IANA timezones for the chat header local time',
        license: 'MIT',
        url: 'https://github.com/manuelmhtr/countries-and-timezones',
      },
      {
        name: 'Rust ecosystem',
        role: 'Core app (rusqlite, tokio, serde, keyring, age, notify-rust, …)',
        license: 'MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0 and others (per crate)',
        url: 'https://github.com/DoTuanAnh2k1/fedchat',
        notes: 'Full crate list in shuttle-app/src-tauri/Cargo.lock',
      },
      {
        name: 'python-build-standalone',
        role: 'Embedded CPython runtime for connector sidecars',
        license: 'MPL-2.0 (runtime) · Python PSF License',
        url: 'https://github.com/astral-sh/python-build-standalone',
      },
    ],
  },
  {
    title: 'Connector backends',
    entries: [
      {
        name: 'GOWA (go-whatsapp-web-multidevice)',
        role: 'WhatsApp local gateway',
        license: 'MIT',
        url: 'https://github.com/aldinokemal/go-whatsapp-web-multidevice',
        notes: 'Uses whatsmeow (MPL-2.0)',
      },
      {
        name: 'TDLib',
        role: 'Telegram client library',
        license: 'Boost Software License 1.0',
        url: 'https://github.com/tdlib/td',
      },
      {
        name: 'signal-cli',
        role: 'Signal JSON-RPC client (bundled sidecar)',
        license: 'GPL-3.0',
        url: 'https://github.com/AsamK/signal-cli',
        notes: 'Source must remain available when redistributed. See licenses/signal-cli-GPL-3.0.txt in the app bundle.',
      },
      {
        name: 'zca-go',
        role: 'Zalo connector library (unofficial API)',
        license: 'MIT',
        url: 'https://github.com/panoti/zca-go',
        notes: 'Unofficial Zalo API. Use at your own risk.',
      },
      {
        name: 'mautrix-meta',
        role: 'Messenger and Instagram connector library (unofficial API)',
        license: 'AGPL-3.0-or-later',
        url: 'https://github.com/mautrix/meta',
        notes: 'Unofficial Meta API. Use at your own risk. Encrypted Messenger chats go through whatsmeow (MPL-2.0).',
      },
      {
        name: 'Pimalaya IO',
        role: 'Email via IMAP, SMTP, Gmail and Microsoft Graph',
        license: 'MIT OR Apache-2.0',
        url: 'https://github.com/pimalaya/io-email',
      },
    ],
  },
];

export const TRADEMARK_NOTICE =
  'WhatsApp, Telegram, Signal, Messenger, Instagram, Facebook, Zalo, Google, Microsoft, and other network names/logos are trademarks of their respective owners. Shuttle is an independent project and is not affiliated with or endorsed by those companies. It connects through third-party connectors, most of them unofficial. A network may limit, suspend or ban accounts that use them, and you connect accounts at your own risk.';

# Privacy policy

Last updated: 2026-12-31. This is the policy of Shuttle, which Fedchat is based on. A Fedchat build you make yourself has no PostHog key, so the anonymous diagnostics described below go nowhere even when switched on.

Shuttle is a local-first desktop app. Your messages, contacts and sessions stay on your computer. The project has no server that receives your chats and no account system. This page lists every case where data leaves your machine, who receives it and how to turn it off.

## What stays on your computer

- Messages, media, contacts, notes, settings and the sessions of every linked account, under the OS application data directory (on Linux `~/.local/share/shuttle`). See [docs/storage.md](docs/storage.md).
- Your API keys (OpenRouter, Giphy), in your operating system's keyring (or a private 0600 file when none is available), never in the settings file.
- Events, tasks and reminders you add yourself, including the people you tag on them.
- A copy of the events of calendar accounts you add, in a local database. Calendar sign-ins are kept in the OS keyring.
- Core message and calendar databases are encrypted at rest. Media caches and some other files remain unencrypted. Use full-disk encryption.
- A local diagnostics report and a short in-memory log buffer (last 60 minutes) shown under Settings → Diagnostics. The log buffer is sanitized as it is recorded. Nothing is sent automatically; data leaves only when you press one of its copy buttons, and the copied report redacts message content, contacts, account labels, phone numbers, email addresses, JIDs, URLs, tokens and usernames.

We never receive or read any of this.

## Messaging networks

Shuttle connects to WhatsApp, Telegram, Signal, Messenger, Instagram and email directly from your computer, through local helper programs. Those networks receive and process your messages under their own terms and privacy policies. Shuttle is not affiliated with them. WhatsApp, Signal, Messenger and Instagram access uses unofficial third-party clients, and those networks may restrict, suspend or ban accounts that use one. See [Third-party connectors and your accounts](README.md#third-party-connectors-and-your-accounts).

## Anonymous diagnostics (off by default)

Settings → Privacy has two switches. Both start off. Switching off usage diagnostics clears buffered samples and stops new usage reports.

- **Crash reports.** When Shuttle crashes or hits an unhandled error, it sends a fixed error category and, for a Rust crash, the source file name and line number inside Shuttle's own code. Crash messages, stack traces and any text from your chats are discarded before sending.
- **Usage and performance diagnostics.** Sent in batches every 30 seconds or so. Contents:
  - App version, build channel (testing or production), OS name, CPU architecture, and ranges for CPU cores and RAM.
  - Start-up time, and whether an account was added or removed, with the network type (for example "telegram").
  - CPU and memory use of Shuttle and its helper programs, averaged over several minutes.
  - How long the chat list, opening a chat and search take (median, 95th percentile and slowest, per batch).
  - Size ranges, never exact numbers: number of linked accounts (1, 2-3, 4-5, 6-10, 11 or more), number of chats and messages (for example "1k-10k"), and database size (for example "10-100 MB").
  - Whether a sync worked, how long it took and how many items it handled, plus a fixed error category when it failed.
  - A monthly active-installation event with the UTC month and build environment. It uses a random ID that changes each calendar month. That ID appears only on the monthly event.

The full list of events and fields is in [docs/telemetry-events.md](docs/telemetry-events.md). The code allows only the fields in that list, so a field that is not listed cannot be sent.

**Never collected:** message text or previews, names of people, chats or groups, phone numbers, email addresses, usernames, who sent or received anything, account, chat or message identifiers, contact lists, media, credentials, tokens, cookies, QR codes, your computer's name, your OS user name or file paths. Session replay and automatic click tracking are not used.

**Who receives it.** Shuttle's PostHog project in the EU Cloud region (`eu.i.posthog.com`). Each usage or crash report has a fresh random ID. Shuttle disables person-profile processing and IP-based location enrichment on every event. PostHog still sees the source IP when it receives the request. IP storage is controlled by the PostHog project. See [PostHog’s privacy policy](https://posthog.com/privacy).

**What we use it for.** Finding crashes and making Shuttle faster and lighter, especially on low-end computers and for people who link many accounts.

**Deleting older diagnostics.** If Settings → About shows a legacy diagnostics ID, you can contact us with it to request deletion of events from older versions. Current diagnostic events have individual random IDs, so we lack an installation ID to look up those events.

## Other services Shuttle talks to

Only when you use the related feature.

| Service | When | What is sent |
| --- | --- | --- |
| Google (`accounts.google.com`, `googleapis.com`, `googleusercontent.com`) | You add Gmail or a Google calendar; then it syncs in the background | Sign-in in your browser, then requests for your Gmail messages and labels, your Google account's name and profile photo for the sidebar avatar, or your calendar list and events, directly from your computer. Gmail sends messages you choose to send and synchronizes read status. When you save a new entry into a Google calendar, its title, description, link, location, times and notification go to Google; tagged people do not. No chat data, chat reminders or todos are sent. Removing the account deletes the local copy and sign-in; you can also revoke access in your Google account. Shuttle's use of information received from Google APIs follows the [Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy), including the Limited Use requirements. |
| Servers named in an HTML email | An HTML email card scrolls into view and you pressed **Show images**, chose **Always show from this sender**, or turned on Settings → Privacy, "Load remote images in emails" (off by default) | Remote images and tracking pixels embedded in the message load directly from their original servers, which see your IP address. Inline images stored with the message stay local. The sender already knows your address; loading remote content can also tell them when and where the message was opened. Otherwise remote images and background URLs stay blocked. |
| A mailing list's unsubscribe address | You press **Unsubscribe** on an email and confirm | For one-click lists, one request from Shuttle to the web address named in the message, which sees your IP address and the list's own identifier for you. For other lists, an email from your address, or the list's page in your browser. |
| OpenRouter (<https://openrouter.ai>) | You press Translate | The text you chose to translate, your OpenRouter key and the model id you set. OpenRouter and the model provider handle it under their policies. |
| Giphy (<https://giphy.com>) | You open the GIF or sticker picker | Your search words and your Giphy key. GIFs and stickers load from Giphy's servers. |
| The website behind a link | A message with a link scrolls into view and Settings → Privacy, "Show a preview card for the first link", is on (the default) | A page and image request with the app's name, from Shuttle, not the chat view. The site sees your IP address and that a message with its link was opened, so a sender can learn it. Turn the setting off to stop it. |
| YouTube (`youtube-nocookie.com`) or Vimeo (`player.vimeo.com`) | You press play on a video card in the chat | The player loads inside the chat, through a small page Shuttle serves on `127.0.0.1` (this device only, started on the first play), and receives your IP address and what the player itself collects. Nothing is loaded from them before you press play (the title and picture come from the link preview above). |
| OpenStreetMap tile server (`tile.openstreetmap.org`) | A shared location scrolls into view and "Show a small map for shared locations" is on (the default) | Four map tile requests around the shared point. OpenStreetMap sees your IP address and roughly where the shared point is. |
| Feedback form (`forms.tfs.qa`) | You press "Open the feedback form" in Settings, Feedback | Shuttle opens the form in your system browser. The form page receives what you type into it. Shuttle does not add any chat data or identifiers. |
| GitHub API (`api.github.com`) | You open Settings, About, or press "Check for updates" | A request for the latest release of Shuttle: the app version only. No account, installation ID, chat data or other identifiers. GitHub sees your IP address. Shuttle checks at most once an hour. |
| GitHub (<https://github.com>) | You install a network component, such as WhatsApp or Telegram support | A download request for that component. GitHub sees your IP address. |
| Open-Meteo (<https://open-meteo.com>) | You search for a location for automatic dark mode | The place name you type. |
| tweakcn (<https://tweakcn.com>) and Google Fonts | You apply a tweakcn theme | A request for the theme and its fonts. |
| WhatsApp (`wa.me`, web.whatsapp.com) | You choose "Open in WhatsApp" | Your system browser or WhatsApp opens the link. |

Shuttle contains no advertising and no other analytics, and does not sell or share data.

## Children

Shuttle is not directed at children under 13.

## Changes

Material changes are listed in [CHANGELOG.md](CHANGELOG.md) and this page's date is updated.

## Contact

Questions or deletion requests: open an issue at <https://github.com/smsheese/shuttle/issues> and leave out anything private, or use the feedback form in Settings. Security problems: [SECURITY.md](SECURITY.md).

# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Versions **0.0.1–0.0.9** reconstruct the development history from Cursor agent sessions and the implementations that landed. **0.1.0** is the current release (environment-variable configuration).

## [Unreleased]

## [0.13.0] - 2026-12-31

The first release of Fedchat, for Linux on x86_64. Version numbers continue from Shuttle 0.12.0, which it is based on.

### Added
- Bug reports and ideas go to the Fedchat repository on GitHub; **Settings → About** names everyone who holds the copyright.
- Logs of the Messenger and Instagram libraries no longer include the server data attached to them.
- Zalo asks your phone to send its recent messages once after signing in, not at every reconnect.
- View-once photos, videos and voice messages on Telegram are no longer kept: the chat shows a note to open them on the phone.
- `scripts/build-linux.sh` builds the app and its connectors in one step, from public sources only.
- Libraries with published flaws (brotli, zstd, zbus, zvariant, rustix) are updated.
- Any chat can have its own background: right-click it and choose Chat background… for a colour or a picture. Only this app shows it.
- Messenger themes look as they do on Messenger: background picture or gradient, bubble colours on both sides and readable text, also in end-to-end encrypted chats and for themes people made themselves.
- Instagram chats wear the theme set for them on Instagram.
- New messages raise no notification while the panel is on the screen.
- Telegram chats wear the wallpaper and theme set for them on Telegram.
- Zalo: sign in by scanning a QR code, then read and send text, pictures and files in direct and group chats, with replies, reactions, recalled messages and read state. It runs from `hop-thu-zalo`, which sits beside the app. Recent chats come from your phone.
- Instagram signs in on Instagram's own page and receives messages live: text, pictures, videos, voice messages, shared posts, replies, reactions, edits and read state. It replaces the instagrapi connector and runs from `hop-thu-instagram`, which sits beside the app.
- Messenger signs in on Facebook's own page and handles plain and end-to-end encrypted chats: text, pictures, videos, files, replies, reactions and read state. It replaces the fbchat connector and runs from `hop-thu-messenger`, which sits beside the app. Older messages of encrypted chats load after you enter your Messenger PIN in the chat.
- Nicknames set on Messenger name the chat and the people in its groups, and a chat takes on the colours and background of its Messenger theme.
- Ctrl+1 shows all apps and Ctrl+2 to Ctrl+9 one app. Alt with a digit opens a chat while you type.
- The menu turns every notification off and on, and right-clicking an app mutes just that one.
- Nicknames: right-click a chat to give it a name only you see. Search finds the chat by either name.
- The chat menu switches read receipts for one chat. They stay off until you turn them on, and sending a Messenger message no longer marks the chat as read.
- Ctrl+V adds copied pictures and files to the message.
- Chats muted on Messenger are muted here too.
- View-once photos and videos show a note to open them in Messenger.
- A row of app icons with unread counts filters the chat list by app.
- WorkAI accounts: sign in on WorkAI's own page, read and send messages, pictures and files. Chats that WorkAI restricts from being saved are listed without their contents.
- Telegram can send pictures, videos and files.
- Group messages show the picture of who wrote them.
- The app adds itself to the applications menu and starts hidden when you log in. **Settings → Keyboard** switches that off.
- Videos can be picked together with pictures, several at once, and show a preview before sending.
- The window is a panel on the left edge of the screen. **Settings → Keyboard** sets a GNOME shortcut that shows and hides it, and Esc on the chat list hides it.

### Changed
- The window is unloaded after 10 minutes hidden, which hands back most of the memory the app uses. It stays loaded during a call, a login, a recording, or while files wait to be sent. Settings > Performance turns this off.
- The app is now called Fedchat (for a short time it was Cove) and has its own icon. It is a modified version of Shuttle; data stays where it was.
- New look: unread chats stand out in the colour of their app, the list is split into Pinned, Today and Earlier, chats have a wallpaper in the app's colour, and adding an account starts from app cards.
- The interface is in English throughout.
- Connector scripts ship inside the app instead of being downloaded.
- The app looks for new versions of Fedchat, not of Shuttle, when it starts and every six hours. **Settings → About** opens the download page.
- Native libraries come from the 0.11.0 set, the newest one upstream has published.
- The first start sets up a shortcut for the panel, Ctrl+Space when it is free.
- Telegram asks for your own API codes and shows how to get them.
- Pictures and videos open over the whole screen instead of inside the panel.

### Security
- Messenger's local database, which holds the keys of encrypted chats, is now encrypted. An existing one is converted at the first start.

### Fixed
- The window could freeze for good on GNOME, although the app behind it kept running.
- Chats open on their newest message without jumping, and switching chats and opening pictures is smoother.
- The app no longer uses the processor while idle after a click.
- Vietnamese and other composed text appears in the text box while typing instead of in a popup.
- Showing the panel with the shortcut gives it the keyboard every time.
- After picking files the cursor returns to the message box.

## [0.12.0] - 2026-12-29

### Added
- Settings has a search box that jumps to the setting you pick.
- Adding a WhatsApp, Telegram, Signal, Messenger or Instagram account shows a warning that the network may suspend or ban accounts that use a third-party connector.
- Signal setup warns that connecting registers the number on this computer, which signs it out of Signal on your phone.
- The README, terms of service, privacy policy, website and **Settings → Attributions** state that Shuttle uses third-party connectors, that a network may suspend or ban accounts that use them, and that you connect accounts at your own risk.

### Changed
- Adding an account is one page: networks on the left, the login on the right. WhatsApp and Telegram show their QR code as soon as you pick them, unless support files must be downloaded first. The name and colour can be changed while you scan, and a second account of a network gets its own default name.
- Email setup asks for Google, Microsoft or another provider. Servers, ports, shared mailbox and your own OAuth client are under **Advanced**.
- **Settings → Accounts** is a list with one account's settings beside it, instead of a wide table. It shows each account's status and offers **Log in again** when one is needed.
- Settings sections are grouped and have icons. Undo send and remote images moved to **Email**, the OpenRouter and Giphy keys to **AI & integrations**, and account sleep to **Performance**. On/off settings are switches.
- Signal, Messenger, Instagram and Discord show their current logos everywhere, and account setup shows the Instagram and email logos instead of a letter.
- The call panel and the incoming call card use icon buttons instead of text: camera, how others see you, screen share, microphone, hang up, fullscreen, detach, smaller and larger. Hover a button for its name. A muted microphone or a camera turned off is filled in, and an active screen share is highlighted.

### Fixed
- Another account connecting or failing no longer closes the account setup window or shows its error there.
- Clicking outside the account setup window, or pressing Escape, no longer cancels a login that is under way.
- A failed QR login shows the error with **Try again** instead of a spinner that never ends.
- Secondary text is readable with tweakcn themes whose secondary colour is meant for a dark fill; it could be white on white.
- Call buttons stay readable in the fullscreen call view with the light theme.
- The website’s share image no longer lists Matrix as a supported network.

## [0.11.0] - 2026-12-28

### Added
- Inbox search has an **All** button at the right end of the search box. It searches every network while one account or network is selected.
- Message search finds all the words you type in any order, and also words one letter off, listed below under **Similar spelling**.
- Email accounts have a display name, a rich signature and extra **From** addresses under **Settings → Accounts → Mail settings**. Microsoft 365 accounts can open a shared mailbox, which needs the `Mail.ReadWrite.Shared` and `Mail.Send.Shared` permissions.
- **Undo** appears for 5 seconds after pressing Send on an email. Choose 0 to 30 seconds in Settings → Privacy.
- Calendar invitations in email show a card with **Accept**, **Maybe**, **Decline** and **Add to calendar**, and the answer is mailed to the organiser.
- Mailing lists show **Unsubscribe**, which asks first and then uses the list's one-click address, an email or its web page.
- New Inbox mail arrives at once on IMAP servers that support IDLE.
- Common email providers get their IMAP and SMTP servers filled in from the address.
- WhatsApp direct chats now place audio and video calls natively in the patched GOWA sidecar through `meowcaller` on the account's existing linked device: no WhatsApp Web call window and no second sign-in. The floating call panel offers mute, hang up and camera video; the webview captures/plays audio with browser echo cancellation and handles H.264 with WebCodecs (incoming Annex-B is converted to AVCC with SPS/PPS because WebKit's decoder rejects bare Annex-B), both over a per-call token localhost websocket. The **Others see me** selector switches the outgoing camera between horizontal and vertical, and the panel can go fullscreen or detach into a movable, resizable floating window with smaller/larger controls. Incoming 1:1 calls ring the notification card with Reject and Answer, and unanswered rings time out after 45 seconds. Calls also play a synthesized ring tone: a single low ringback burst while calling out, and a distinct two-note ring while an incoming call rings, stopping when the call connects or ends. During a call the panel can switch an audio call to video (the peer can accept or decline, and a pending request can be cancelled), turn the camera on/off, and share the screen: the browser's display picker is used when available, with a native ffmpeg frame stream as fallback, captured as H.264 at 1280×720 with letterboxing and announced to the peer. A connected call shows a live duration next to its status; after it ends the panel freezes the final duration, stays up for up to 10 seconds, and offers Close to dismiss it sooner. Group calls are not carried. GOWA build patch `0004-shuttle-calls.patch` adds `/shuttle/call/*` and `call.state`; `connectors/gowa/meowcaller-video-nal.patch` patches the local meowcaller copy for RFC 6184 NAL-by-NAL video packetization and video upgrade reject/cancel.
- Direct chat headers show the contact's country (with flag) and current local time on the right, derived from their international phone number. The clock updates each minute and follows the app's 12/24-hour setting; WhatsApp, Signal and Telegram profiles that expose a number are covered, while groups and email keep the plain header. Telegram now also includes a contact's visible phone number in profile details.
- Email composition now works from **New → Mail** (with **New → Event** opening the calendar's new-event form; chat networks show **Chat** and **Group**), and **Discard** clears replies, forwards and new mail drafts, removes provider drafts and returns from an empty new-mail chat. The rich email editor stays hidden until Reply, Reply all, Forward, new mail or a restored non-empty draft, and **Reply all** is always offered on mail cards.
- Email replies quote the original message below `On <date>, <sender> wrote:` with the caret above the quote. Recipient fields autocomplete from saved contacts and email history, showing the person's name beside their email address in a compact inline row with keyboard/click selection; added recipients become name chips in To, Cc and Bcc with the email address on hover, and inline or pasted images are also sent as attachments while staged images offer **Insert inline**.
- Email compose has a **Receipts** menu to request delivery and/or read receipt headers (providers and recipients may honor them or not). Conversation list email rows show `Sender Name (sender@example.com)` as the title and the thread subject as the caption, both scrolling with a marquee when overflowing.
- Settings → Diagnostics shows a live system report made for bug reports: app version, build channel and uptime, OS and kernel, CPU model, cores, frequency and current usage, RAM and swap, local disks with used and free space, Shuttle data and media-cache sizes, account counts per network and status, stored conversation and message counts, and installed components. Buttons refresh the values and copy the system details alone or with the last 30 minutes or 1 hour of logs. About → Feedback's copy button now copies the same system report. The last hour of app and connector logs is kept in a bounded in-memory buffer, sanitized as it is recorded (message content, contacts, account names, phone numbers, emails, JIDs, URLs, tokens and usernames are removed); nothing is sent unless the person presses copy.
- Privacy policy and terms of service pages on the Shuttle website.
- Email cards have **Reply**, **Reply all** and **Forward** actions. Reply prefers `Reply-To` over `From`; Reply all preserves the original To and Cc recipients, removes your own address and never includes Bcc. Forward opens inside the current thread with an editable `Fwd:` subject and the original headers, body and attachment names quoted, sending with the thread's headers so the forwarded copy stays in the same conversation.
- Email accounts show mailbox folders and labels as a Telegram-style horizontal chip row: All mail, Inbox, Starred, Important, Sent, Drafts, Archive, Outbox, Spam and Trash roles, Gmail labels and categories, Microsoft Graph folders and IMAP mailbox hierarchies, including nested folders shown by path and empty folders with unread counts. Spam and Trash stay out of the default list until selected.
- Forwarding an email to WhatsApp, Telegram, Signal, Messenger or Instagram automatically reformats it for that network: WhatsApp bold/italic markers, or clean plain text trimmed to the network's message limit. Forwarding by email sends a rich HTML quote. Immediate, scheduled and rule-based forwards share the same conversion.
- Email message menus now support provider-backed mailbox actions: archive, move to a folder, move to trash, delete permanently from trash, mark spam, star/unstar, and Gmail label add/remove. The action is applied on Gmail, Microsoft Graph or IMAP and the local folder membership updates from the provider.
- Email search now asks connected providers as well: Gmail query search, Microsoft Graph `$search`, and IMAP `UID SEARCH`, then stores matches locally so they appear in Shuttle's search results.
- Email sync is incremental: Gmail uses its history cursor, Microsoft Graph uses message delta links, and IMAP keeps per-mailbox UIDs and searches only for new UID and read/flag changes. Sync cursors survive restarts in the encrypted snapshot.
- Email compose has **Bcc** recipients that stay out of the visible headers, use the SMTP envelope for IMAP, and reach Gmail/Microsoft Graph's routing headers without exposing them to other recipients.
- Email drafts are synchronized to the mail provider: Gmail drafts API, Microsoft Graph draft messages, and IMAP Drafts APPEND. Drafts update after typing pauses, appear in the Drafts folder, and are removed when sent. On IMAP the new draft UID comes from UIDPLUS `APPENDUID`, with a Message-ID search fallback.
- Forwarding an email to another network now transfers its attachments as files to chat targets, and forwards attachments in the MIME message when the target is another email address. Forwarded email text also lists the attachment names.
- Email messages now render as mail: the full HTML body in a sandboxed frame with inline images, sender name and address, recipient counts, dates, grouped attachment cards and link handling. HTML mail refreshes old plain-text copies in place, and email threads use base subjects with provider or header threading.
- Email has its own rich HTML composer and thread UI: paragraph/heading styles, bold, italic, underline, strikethrough, lists, quotes, code blocks, alignment, links, text and highlight colours, clear formatting, inline images, and subject/recipient context. Pending files and inline images send in one MIME message with a plain-text fallback, and failed sends keep the draft, subject and attachments for retry. Other chat networks keep their own composer and markup.
- Email accounts show the provider profile photo in the sidebar after connecting (Gmail requests `openid email profile`; Outlook reads the Microsoft Graph photo). Gmail accounts connected earlier need **Log in again** once to grant the profile scope.
- Email attachments download into the encrypted media cache and can be saved from the message card; grouped attachments no longer appear as separate chat bubbles.
- Set how many months of mail each account syncs during setup or in Settings → Accounts. Shortening the window keeps previously downloaded messages.
- Selecting Email downloads a standalone Pimalaya connector for Gmail, Outlook.com, Microsoft 365 and custom IMAP/SMTP accounts. It replaces the Python email connector.
- Email sync groups replies into threads, tracks folders, labels and unread counts, and supports attachment downloads and sends.
- Settings > Accounts has up/down buttons to order your accounts. The sidebar uses the same order, and new accounts are added at the end.
- The network filter above the chat list shows only network icons, all on by default; tap an icon to switch that network off or on. Hover an icon for its name.
- Telegram direct chats gain audio calls, carried by the connector through an on-demand `ntgcalls` component instead of a web window: the floating call panel mutes and hangs up, and an incoming ring answers through Accept or Reject. Video is not carried yet, macOS Intel and Windows arm64 have no wheel, and no live Telegram call was verified while building this.
- Delivery ticks on messages you send. One tick means sent. Two ticks means the other person's phone has it. Two green ticks means they read it. WhatsApp shows all three (in a group only the delivered tick, since one reader says nothing about the rest); Telegram shows sent and read, as Telegram itself does. Signal, Instagram and Messenger do not report receipts to Shuttle yet.

### Changed
- The WhatsApp helper (GOWA) moves from v9.12.0 to v9.12.4. An older sync result can no longer replace a chat's newer last-message time in the helper's store, a failed logout can no longer reconnect the old session, and phone numbers and pairing codes stay out of its log.
- Inbox search shows contacts and chats first, then messages, newest first. Results appear as they are found instead of after everything, including the mail server, has answered.
- Inbox search covers only the account selected in the sidebar, or the ticked networks, unless **All** is on.
- Remote images in email are blocked by default. Each message offers **Show images** and **Always show from this sender**. A choice you already made in Settings is kept.
- New email accounts sync the last 12 months. **All history** is an explicit choice, and existing accounts keep their setting.
- Email uses much less network and disk. IMAP keeps one connection, opens only folders that changed and fetches the attachments of larger messages when you open them. Outlook keeps a sync cursor per folder. A restart resumes where sync stopped, and recent mail is delivered first.
- Typing in an email reply with a long quote no longer slows down.
- Permanent deletion is no longer offered on Gmail, which refuses it with the access Shuttle asks for.
- Email To, Cc, Bcc and Subject fields have left padding so placeholder and typed text do not sit flush against the field edge.
- All Chats and email accounts now open on the Inbox by default instead of mixing every mail folder into the list. Choose **All mail** or another folder chip in a mail account to browse Sent, Drafts, Archive, labels and other folders; All Chats archived view still covers all archived mail.
- WhatsApp calls run natively in the connector's GOWA sidecar on the account's existing linked device, so there is no separate sign-in; the app UI is granted camera capture for video calls in the call panel.
- A call in progress now floats over the chat instead of covering the window, so the sidebar, the message list and the composer stay usable during the call. The panel closes when the call ends, not by dismissing it.
- The Messenger connector pins `fbchat>=1.9.7,<2`, the API it targets; 2.0.0a5 lacks it, so Messenger login failed on fresh installs.
- Components installed before checksums were tracked are verified against the published manifest. An unchanged component keeps working, and a changed one, such as the pre-encryption WhatsApp helper, is reinstalled through the normal component flow. Installs swap in only after the download is verified, so a failed update never removes the binary that is still working.
- The WhatsApp connector no longer opens GOWA's database. GOWA serves the account's own JID/LID, the LID map, contacts and chat pinned/archived flags on the authenticated, device-scoped `GET /shuttle/store`.
- WhatsApp history dumps are deleted from `gowa/storages` once every import pass has read them (chats, reactions, replies, previews, statuses), instead of staying on disk as a second plaintext copy of the chats. A dump that could not be read is kept for the next retry.

### Fixed
- Starting Shuttle no longer sends WhatsApp hundreds of profile picture lookups at once, which it refused as too many. Pictures not yet stored load one at a time, chats on screen first, and a chat without a visible picture is not asked about again for a week.
- An email is sent at most once, even if Shuttle or the connection stops in the middle. When the outcome is unknown, Shuttle says so and asks before sending again.
- Email drafts, with recipients and attachments, survive a restart, and a damaged drafts file no longer stops new drafts from being saved.
- One unreadable email no longer stops the rest of the mailbox from syncing, and mail outside the sync window is no longer downloaded over and over.
- An email account keeps trying when Shuttle starts without a network. Before, it stayed stopped until you reconnected it.
- Deleting one IMAP message or draft no longer removes other mail that another app had marked as deleted.
- Two different emails with the same Message-ID are both kept, and Sent copies of your own mail are filed once.
- Folder roles such as Sent and Trash are recognised in mailboxes that are not in English, and new mail in them notifies.
- Large attachments send through Gmail and Outlook, and forwards include the original attachments, also in the draft saved with your provider.
- Closing Shuttle while a mail is still waiting out the Undo time tells you it was not sent and keeps the draft.
- Merging two email chats keeps both drafts and their files.
- Scheduled mail shows its real outcome and is not sent again on its own after a restart.
- Cancelling or editing a scheduled message still works while an earlier one is being sent.
- An email with a malformed link shows normally.
- Edits made to your drafts in another mail app show up in Shuttle.
- Marking a long email thread as read takes one request instead of one per message.
- The other person on a WhatsApp call no longer hears their own voice back from your laptop speaker. `src/lib/echoCancel.ts` knows exactly what was played and when, finds the delay to the microphone, and removes that sound with an adaptive filter (a frequency-domain Kalman filter) that keeps your own voice when you both talk. With headphones it stays out of the way.
- WhatsApp calls end reliably on every path: an unanswered call stops after 60 seconds, a call that ended while the connection to GOWA was down is closed when it returns, a disconnected or removed account ends its calls, and hanging up while a call is still starting really hangs it up. A stuck **Ending…** offers **Close** after 8 seconds.
- A slow WhatsApp call request no longer holds up messages or other actions, and one missed incoming call no longer lets the hidden window unload while you are in another call.
- The camera light goes off when you turn the camera off while its permission prompt is still open, and a camera or screen share that stops by itself now shows as stopped on both sides. A burst of delayed call audio no longer plays over itself.
- Screen sharing through ffmpeg sends only the primary monitor instead of every monitor squeezed into one picture, and says so when Wayland does not allow it.
- WhatsApp's `gowa.log` is rotated at 20 MB with one older copy kept, instead of growing without limit.
- Incoming WhatsApp video seen by the other person no longer renders as a corrupted, repeated strip: GOWA's build now applies `connectors/gowa/meowcaller-video-nal.patch` so each H.264 NAL unit (SPS, PPS, each WebKit slice) is sent as its own RFC 6184 RTP payload instead of wrapping the whole Annex-B access unit in one RTP NAL.
- `tauri dev` now prefers the repository's patched GOWA binary over an older installed `native:gowa` component, so native WhatsApp call routes no longer return 404 during development. The GOWA build also repairs hypermeow's renumbered database migrations, so an existing upstream whatsmeow database upgrades cleanly (and one left at v18 by an earlier call build recovers).
- Forwarding an email now stays in the same mail thread: the forwarded copy is composed inside the open conversation and sent with its `In-Reply-To`/`References` headers, so it appears in that thread instead of as a separate email thread. Discarding a forward restores whatever draft was there before.
- Replying to a WhatsApp, Telegram or other chat message from the message menu no longer inserts an email HTML quote into the composer; chat replies keep the normal reply bar and send only the typed text, while email replies keep their rich quoted draft.
- Forwarded email messages now send when an explicit **To** recipient is entered in an empty new compose conversation instead of failing with “Wait for email sync or start a new email.” Rich email sends wait for the connector's actual send result, so the composer keeps its spinner until the server answers, errors stay visible, failed drafts remain editable, and repeated clicks cannot send duplicates.
- Provider-synced compose drafts saved by Shuttle no longer appear as a second sent conversation while composing; discard and send remove the provider copy without leaving a duplicate chat behind.
- Email conversation metadata and previews now refresh from the newest message's sender, recipients and subject, so conversation list rows keep their sender title and subject caption up to date.
- A WhatsApp call that arrived while Shuttle was closed no longer rings as an incoming call when the app opens and catches up. Offers older than WhatsApp's 45-second ring are dropped, and one that arrives partway through its ring only rings for the time left.
- WhatsApp no longer shows “WhatsApp removed this linked device” while the account still works after a brief reconnect. The warning now waits for GOWA to confirm the linked session is gone, and startup waits for a saved session instead of calling the login route in a loop.
- Email polling checks beyond the first page and retries missing messages. Failed sends leave the account running.
- Email composer recipients are editable To and Cc lists with validation, so replies can address more than one recipient; failed sends restore the subject, recipients and draft. Replies use the exact selected message's thread headers and all recipients are handed to SMTP.
- Email composition no longer splits new messages into subject-on-first-line text or creates separate attachment emails. Replies carry thread headers and sent copies match their local message, including HTML bodies and attachments.
- Email conversation titles show the thread subject, previews name the sender, and opening a long email starts at the message header instead of its bottom edge.
- Chats with large attachments open without transferring their file contents. Attachment previews and automatic downloads start as messages scroll into view, and videos prepare for playback when you press Play.
- Opening an unread chat starts at its oldest unread message, even when that message is several pages back.
- The Telegram account's profile picture shows in the left bar again. Current TDLib no longer puts it on the user, so it is read from the full user info.
- Long messages in a chat no longer lose their last line to a clipped bubble; every message row keeps its full height.
- Telegram no longer lists groups you are not in, such as the discussion groups of channels you follow. Only chats in your main list or archive are shown, and a chat appears if it joins one.
- Dropping a file onto Shuttle no longer opens it full-window with no way back. A drop on an open chat stages it for sending; a drop anywhere else is ignored. File drops now use Tauri's native drag-drop (which gives file paths), so multiple files, PDFs included, stage reliably on Linux, Windows and macOS instead of arriving empty from the webview.
- Shuttle no longer creates a new data key when the OS keyring is slow to start or briefly fails, or when sealed data already exists. It stops with a clear error and changes nothing. When the keyring and the `secrets/data-key` file hold different keys, it keeps the one that opens your data and saves the other aside; if it cannot tell, it reports the conflict and keeps both. A missing or unreadable key shows an error dialog at startup instead of crashing.
- The data key, sealed sessions and fallback credential files are synced to disk before they replace the old file.
- An old single-file `database.sqlite` is deleted only when every row and column in it was copied; otherwise it is kept, sealed, as `database.sqlite.legacy`. A leftover `catalog.sqlite` or `database.sqlite.legacy` from an older build is sealed instead of staying plaintext.
- Restoring a backup made on another computer no longer leaves WhatsApp and Telegram unable to open their stores. Each store is re-keyed on first start and the backup's key is deleted once all of them are done. A restore also removes leftover database journal files, so old changes cannot be replayed over restored data, and making a backup no longer writes the data key or saved logins to temporary files.
- Signing out of Telegram reports success only once Telegram has closed the login, and otherwise says it may still be active. Sign-out also reports when this computer's copy of a login could only be partly removed, and refuses a second sign-out for an account that is already signing out.
- New Telegram accounts encrypt their local database right after sign-in instead of showing "could not encrypt".
- A WhatsApp contact someone shares with you now shows as a contact card with the number, **Message**, **Copy number** and **Save .vcf**, instead of just the name. Several shared contacts each get a card. Messages already received this way show the card too.

### Security
- Updated the database engine and three other libraries with published security advisories: SQLCipher (SQLite CVE-2026-119375), `cookie`, `serde_json` and `curve25519-dalek`.
- HTML email is sanitised against markup that could take over the message view and navigate the app window, and links whose text shows a different address, including `user@host` and look-alike spellings, ask before opening.
- Email with a failed DMARC check, or unverified mail that claims to come from your own address, carries a warning. A stranger can no longer replace a stored mail by reusing its id.
- Mail passwords are never sent over a connection that did not switch to encryption. Email drafts and the record of recent sends are sealed on disk.
- Unsubscribing by email shows the address first and limits what the link can put in that mail.
- The WhatsApp bridge's local API password is no longer passed on the command line or written to `gowa/runtime.json`, where any local user could read it. It stays in connector memory and reaches GOWA through its environment. `gowa/storages` is now `0700` and its SQLite files, `-wal`/`-shm`, the sidecar log and `runtime.json` are `0600` on Linux and macOS. On Linux the connector also marks itself non-dumpable, so other local users cannot read its memory or core dumps.
- The OS keyring is no longer replaced by a plaintext file on any error. Only a missing credential store falls back (with one warning per account); a locked or failing keyring reports an error instead of writing secrets in the clear.
- Backups stream straight into the encrypted file, so no plaintext archive touches disk, leave process state (pids, locks, sockets, GOWA runtime) out, and refuse absolute or `..` paths and links on restore.
- `app.sqlite`, each `accounts/<id>/inbox.sqlite` and their WAL files are owner-only (`0600`) on Unix.
- Messenger session cookies are stored as a `0600` JSON file instead of a pickle. Old pickle sessions are deleted unread and ask for one new sign-in.
- Chat history is encrypted at rest. `app.sqlite`, every `accounts/<id>/inbox.sqlite` and `calendar/calendar.sqlite` are SQLCipher databases keyed from a random install key kept in the OS keyring (a `0600` `secrets/data-key` file when no keyring exists, with one warning). A copied data folder, a copied backup of the files or another OS user can no longer read your chats. Existing databases are encrypted once on first open with a verified export and a crash-safe rename, and the plaintext is overwritten and removed afterwards.
- Saved Instagram and Messenger sessions are sealed with XChaCha20-Poly1305 under a key derived from the install key, so a copied session file is not a logged-in account. Telegram's local database is encrypted with its own derived key, migrated once from an unencrypted database and never recreated when the key is wrong.
- WhatsApp's local stores (`whatsapp.db`, which holds the linked-device keys, and `chatstorage.db`) are encrypted (SQLCipher 4 format) with a key derived from the install key. Existing stores are encrypted once before GOWA starts; the plaintext is removed only after the encrypted copy is verified. GOWA is now always built from source with Shuttle's patches, `fetch.sh` no longer falls back to the stock release, and the connector refuses a GOWA build that cannot encrypt.
- Backups carry the install key inside the encrypted bundle. Restoring on another machine, or on one that already has its own key, re-seals the restored databases and sessions onto the local key before merging. The calendar database is now part of backups.
- Sign out everywhere, per account, from the account menu: Shuttle asks WhatsApp, Telegram, Instagram, Messenger or Email to end the session on the network side, reports honestly whether the network confirmed it, then removes its own copy. An option deletes that account's local chats, and Telegram offers an extra option to sign out other devices.
- Backup and restore hardening: the install key stays in memory during restore and is never written to a temp folder, a truncated backup is refused, export snapshots core databases with `VACUUM INTO` so no committed row is lost, and restore is staged then applied by a journalled step at next start before any store opens. Restored connector stores keep every older key they still need across later backups. Import accepts only paths an export writes, refuses runtime state, and never writes through symlinks or junctions. TDLib download folders are no longer exported.
- WhatsApp: GOWA's database key and API password now arrive over its stdin pipe, so they are not in `/proc/<pid>/environ`; the child gets an allowlisted environment. Migration removes plaintext rollback journals, WAL and SHM files. A recorded pid is only stopped if it runs the GOWA binary. Sign-out reports `requested` and asks you to remove the separate call device from your phone when one may remain linked; macOS also clears the call window's WebKit data.
- Telegram keys fresh stores from the first start and marks a legacy store protected only once its database no longer has a plain header; a migration error keeps syncing paused. Sign-out reports revoked only after the logout is confirmed.
- Core database migration shreds plaintext `-journal` files and folds the legacy catalog's WAL before its rename, and recovers databases an older build had stranded.
- Messenger replaces a managed `fbchat` 2.x pack. `THIRD-PARTY-NOTICES.md` now ships with the app and the GOWA component.
- A session warning when WhatsApp reports another client using the same keys, WhatsApp unlinks this device, or a Telegram login ends: a desktop notification plus a banner with a one-click sign out. The same alert can come from an accidental duplicate connection.
- Encryption at rest protects copied files, backups and other OS users. Malware running as you on Linux or Windows can still ask the keyring for the key, so server-side sign-out and the session warning are the defence after a compromise. See [docs/storage.md](docs/storage.md).

## [0.10.0] - 2026-12-05

### Added
- Calendar: add your own events, tasks and reminders, with no account needed or straight into a connected Google calendar. One time or repeating (daily on chosen weekdays, weekly, or monthly on chosen days), once or several times a day, with a notification, tagged people from your chats and contacts, a meeting link, a location or Google Maps link and a description. Tags are never sent or invited.
- Calendar: a new Calendar button in the sidebar opens a Week view, with Month and Agenda views beside it, and shows the calendars of any number of Google accounts, with a colour and on/off switch per calendar, Personal and Work groups, event details and Join buttons. Chat reminders, scheduled messages and dated todos appear in the same view and open their chat; none of that is sent anywhere. Sign-in opens your browser. Shuttle needs a Google OAuth client, either built in (`SHUTTLE_GOOGLE_CLIENT_ID` / `SHUTTLE_GOOGLE_CLIENT_SECRET`) or your own; see [docs/calendar.md](docs/calendar.md).
- Instagram posts, reels and shared stories in a chat show as native cards: picture, author and caption, with the video playing in Shuttle's own player after a click and "Open on Instagram" for the original. Photos, videos and voice messages sent directly in a DM show too. A carousel shows its first slide.
- Beside a shared Instagram post or reel: author, title, description and the counts of views, likes, comments, reposts, shares and saves, with like, save into "Saved" or one of your collections, comment threads (read, page through, view replies, reply) in a movable window, share to your Instagram chats and copy link. Instagram does not send every count; a missing one shows as "—". Reposting opens Instagram. Details load when the post is downloaded or when you ask for them.
- Instagram stories appear on the Updates screen, like WhatsApp status, and play in the same viewer. The list refreshes every 15 minutes and covers up to 40 accounts. Viewing a story in Shuttle does not report it as seen.
- Click the sender name above a group message to see their profile and available phone number. Choose Message to open a direct chat on the same account.
- A conversation with unsent text in its message box now shows `Draft: <text>` in the conversation list instead of the last message, so a half-written reply is not forgotten. The line updates as you type and goes back to the last message once the box is empty or the message is sent.
- Incoming WhatsApp calls ring in a notification-style card with **Reject** (which tells the caller through GOWA) and **Answer** (which opens the call window on that chat). Incoming group calls show the group.
- The embedded WhatsApp Web call window gets the microphone and the camera, and only while it is on `web.whatsapp.com`. The app UI keeps the microphone and never gets the camera. macOS adds the camera usage description and entitlement; Windows needs no prompt.
- A failed outgoing message (text or attachment, including voice notes) shows a rotating-arrow retry icon beside the red `!` (it spins while the retry is in flight). It sends the same bubble again instead of adding a second one.
- Voice notes and audio show a WhatsApp-style waveform of the clip's levels in a fixed-width bubble, with a moving playhead, click-to-seek, and a speed button (1×, 1.5×, 2×, 3×, 4×). The speed you pick is remembered and applies to every clip, including after a restart.
- Videos in a chat use a small built-in player (play, seek, time, mute, full screen). Full screen keeps the video playing; Esc or the button leaves it. Starting one clip pauses the one before.

### Changed
- GOWA moves from v9.9.0 to v9.12.0 and is built from the pinned commit with a small Shuttle patch (see `connectors/gowa/README.md`). The checksums cover the stock download used as a fallback. signal-cli and TDLib already fetch their latest release.
- Opt-in diagnostics use fresh event IDs and disable PostHog person profiles and IP-based location enrichment. A separate monthly event counts active installations using a rotating random ID.
- Inbox search ranks matching chat and contact names first, tolerates a one-character typo in longer names, and shows message text before filenames.
- Each reaction emoji shows its own count. Click it to see who reacted with that emoji.
- WhatsApp calls now run inside Shuttle: the call buttons keep their anchored menu, with **Call in Shuttle** beside **Open in WhatsApp**. The new item opens a small WhatsApp Web window for that account, which is created when you press it and destroyed when it closes, so idle memory is unchanged. Each WhatsApp account links WhatsApp Web once (scan the QR code the window shows) and stays signed in; the window then opens the contact's chat and presses the audio or video call button for you.
- WhatsApp background upkeep is lighter: contacts, chat settings and groups reload every 5 minutes (was every minute) once an account has settled for 10 minutes, and the connector logs only when contacts or pinned chats actually change instead of on every reload. Linking and reconnecting still retry every minute.
- Recording a voice note no longer splits the mic button in two. The mic becomes a pause button with a stop button beside it (send stays greyed out); after stop, only Send and a Delete button remain.
- Components now ship the latest sidecars: TDLib 1.8.71 on Linux, macOS (Apple silicon) and Windows from the `tdjson` PyPI wheels (Linux/macOS were on an older `aiotdlib` build), signal-cli 0.14.10, GOWA 9.12.0 and `instagrapi>=3.2.25`.

### Fixed
- Instagram: direct chats in the conversation list now show the person's profile picture instead of their initials.
- A network whose components are all installed no longer needs the component manifest to start. After an app update, accounts could fail with "Component manifest URL not configured" although nothing had to be downloaded.
- Instagram: when Instagram answers that the account was logged out, it is now shown as signed out and Shuttle stops asking, instead of staying "connected" and retrying.
- Instagram: while Instagram refuses the inbox until a login is confirmed, Shuttle now waits 5 minutes, then longer (up to an hour), instead of asking every minute, and logs the reason Instagram gave.
- Instagram: when Instagram asked to confirm the login there was no way to sign in again. The error now has a "Log in again" button, the account's right-click menu always offers it, it starts a new session, and an account whose session is gone is shown as signed out. A security challenge can no longer make the connector wait for terminal input.
- Instagram: a shared reel often could not play, because Instagram's embedded player only offered "Watch on Instagram".
- Instagram: the connector now accepts requests (such as a media download) while the first history sync is still running.
- `npm run tauri dev` runs the repo's connector scripts even when an installed build has downloaded its own.
- Long sign-in tokens are split across several keyring entries, because Windows Credential Manager holds only 2560 bytes per entry. When a keyring save fails, the older keyring entry no longer wins over the newer value saved to the fallback file.
- Live WhatsApp images, videos, documents and status posts show WhatsApp's own preview before you download them, instead of a plain icon. GOWA now forwards the preview WhatsApp embeds in each message, and the connector stores it with no extra download. PDFs and documents show the centre of their first page above the file name, also after download. Needs the updated WhatsApp component.
- Periodic CPU, memory, and chat operation diagnostics run on schedule when usage diagnostics are enabled.
- Typing in inbox search keeps focus in the search box. Press Enter to open the top result, or click a result. Opening either clears the query.
- The unread count now shows on the taskbar/window-list icon and the tray icon on Linux desktops without a native badge API (Cinnamon, GNOME, KDE): a red count badge is drawn in the top-left corner of the icon. Windows overlay and macOS dock badge are unchanged.
- Typing anywhere in an open conversation (after clicking a message or the empty thread) now goes into the message box, and opening a conversation puts the cursor there. Other fields, buttons, menus and dialogs keep their own keys.
- Groups you have joined but where nobody has posted yet no longer go missing from the conversations list: the connector reports every group GOWA lists in `/user/my/groups` as a chat, instead of only the ones that already have a message row.
- An incoming call card no longer stays on screen after the call is gone. GOWA v9.9.0 sends no end-of-call webhook (`call.offer` is the only call event it has), so the connector now ends the call it remembers after 45 seconds (WhatsApp's ring length), the card has the same limit of its own, and a `call.ended` from one account can no longer clear another account's ringing call. A reject GOWA refuses because the call already ended also drops the card.
- In group messages, an @mention is now the person's name in the accent colour with a leading `@` and no background highlight behind it.
- A group's last-message preview shows the name of the person an @mention names (`@Sarah Chen`) instead of the raw `@<number>` token, falling back to the number only when nobody known matches.
- The WhatsApp connector no longer silently drops the app's call requests (start, accept, reject, hangup) or GOWA's `call.offer` webhook. A reject now reaches the caller instead of vanishing.
- The OpenRouter and Giphy API keys are no longer saved as plain text in `config.json` and `app.sqlite`. They now live in the OS keyring (0600 file fallback), `config.json` is owner-only, and existing keys are moved over and scrubbed on first start. Settings shows only the first and last three characters of a saved key, with a Remove button; paste a new key to replace it.
- A voice note or other media with no caption no longer shows its own label ("🎵 Audio", "📷 Photo") as text under the player or picture, when a sync had saved that label as the message body.
- Audio messages you send were hard to see: the play button, waveform, playhead and speed button were accent-coloured on the accent-coloured bubble. They are white on the accent now.
- Dev builds ran a downloaded copy of the connector scripts instead of the ones in `connectors/`, so edits there never took effect. Debug builds now prefer the checkout's scripts.
- Retrying a voice note recorded before the WAV change no longer fails with "your audio type is not allowed": the connector converts any audio the gateway rejects (WebM, MP4) to Ogg/Opus with ffmpeg before sending.
- Voice notes and audio showed a nonsense length such as `1536:09`: a recording has no length in its header, so the length now comes from the decoded audio.
- Voice notes need `ffmpeg` to be turned into a WhatsApp voice note. The `.deb` and `.rpm` now depend on it. The connector also finds it in Homebrew's folders (a Mac app does not see them on `PATH`) and in Shuttle's components folder, and a missing `ffmpeg` fails the send with the install command instead of a gateway error.
- Voice notes are sent as 16 kHz mono WAV: the WhatsApp gateway rejected the recorder's WebM ("your audio type is not allowed"), so nothing was delivered.
- Voice notes no longer end with "The recording was empty": the microphone now goes through the audio engine before it reaches the recorder, because recording the raw stream gave the Linux webview an empty file on a fresh microphone.
- Received audio and video that sometimes would not play now always start: clips are read once and played from memory instead of streamed through the webview's file protocol (media CSP allows `blob:`). The same applies in the media viewer.
- Drafts stay with their chat: opening a chat from a search hit no longer carries the previous chat's unsent text into it, and switching chats within a moment of typing no longer loses the draft you just left.
- Selected text is visible again: the highlight was nearly the same colour as the background, and invisible inside outgoing (accent) bubbles.

### Removed
- Matrix connector removed for now (connector script, setup form, component entry, docs and site copy). Existing Matrix accounts are left untouched in the database but no longer have a connector.

## [0.8.0] - 2026-12-04

### Added
- Telegram photos, videos, GIFs, video and voice messages, audio, documents and still stickers show in the chat and open in the media viewer. They download on demand (or automatically, following the auto-download settings), with Telegram's built-in preview shown first. Messages synced earlier as "Photo" or "Video" labels are upgraded when their history is read again. Animated stickers still show a label.
- Instagram reels and posts shared in a chat play in place, in the same player card as YouTube and Vimeo (tall layout), with "Open in browser" as the fallback.
- Telegram folders: when the selected account is Telegram, a short row above the chat list shows its folders ("All" plus each folder, scrolling sideways when there are many). Clicking a folder lists only the chats inside it, with the usual paging, and clicking it again (or "All") shows everything. Folders follow Telegram, including automatic ones such as Unread and Personal, and chats moving in or out of a folder update live. Chats that sit in Telegram's archive now show under Archived instead of the main list.
- A new account is kept only once its login succeeds. If the QR scan, code or password fails, or you close the form or go back, the half-added account is deleted instead of staying in the sidebar, and one left behind by a crash is removed at the next start. Accounts that have logged in before are never touched.
- Log in again: when an account is signed out (its session ended or it never finished logging in), selecting it shows a "Log in again" bar, and its right-click menu has "Log in again", which opens the QR code (or phone number) step for that same account without losing its chats.
- Telegram can log in with a QR code, like Telegram Desktop: pick "QR code" (the default) in the Telegram form, enter your `api_id` / `api_hash`, and scan the code under Settings → Devices → Link Desktop Device on your phone. The code refreshes itself about every 30 seconds, and a two-step verification password is asked for afterwards if the account has one. "Phone number" still works. The connector sends the link with the new `qr_link` auth method, and the form draws it with `qrcode-generator` (MIT).
- Shuttle carries its own Telegram `api_id` / `api_hash`, read from `TELEGRAM_API_ID` / `TELEGRAM_API_HASH` in `.env` or baked into release builds from the `TELEGRAM_API_ID` repository variable and `TELEGRAM_API_HASH` secret (the `SHUTTLE_`-prefixed names also work). The Telegram form no longer asks for a key; it offers only the QR code or phone number.

### Changed
- Message notifications say who wrote, where and on which account: the chat name for a direct chat, "Sender · Group" for groups and channels, then a line such as "Telegram · Work", then the message. Photos and other media show a short label instead of `[image]`.
- Telegram and Instagram now report who wrote each incoming message, so groups show sender names in the chat and in notifications.
- Telegram: large accounts are usable right away. The chat list fills in order of last activity, with each chat's time and preview, before its messages are read. Messages are then read newest chat first: the 100 most recent chats, after which the rest of the chat list, the archive and the folders load and older chats are synced in the background. Only one background request runs at a time, so new messages no longer wait behind the backlog, and opening a chat reads it at once. A restart only reads what is new. Only the first 200 chat pictures are fetched up front; the rest load as their rows appear.

### Fixed
- WhatsApp: a view once photo, video or voice message gave no sign at all. It now appears in its chat as "View once photo, video or voice message. Open it on your phone.", counts as unread and notifies. WhatsApp keeps the content on the phone, and GOWA only logs that one arrived, so GOWA now runs in debug mode and the connector reads that line; debug lines are never written to disk.
- Accounts with many chats processed events very slowly (over a second for each chat not stored yet with 24,000 chats), which held back new messages for a long time. Looking chats up by alias now uses an index, and the unread total reads only unread chats.
- The chat list no longer grows without limit while older chats sync: a chat that belongs further down than what is loaded appears when you scroll to it.
- Windows: desktop notifications said "Windows PowerShell" instead of "Shuttle". Shuttle now registers its own app identity, with its name and icon, and sends every notification under it. On macOS, installed builds now send notifications as Shuttle too.
- Instagram: "action log" rows no longer appear as `[action log]` messages, and shared links lose their tracking parameters.
- Instagram: reels, posts, stories and links shared in a chat now appear (as a link card with the post's URL) instead of an empty or missing message.
- Instagram and Messenger logins no longer fail with "instagrapi is not installed" when the downloaded library pack was extracted one folder too deep; the app now finds either layout, and new packs are built flat. Packs must be built with the same Python minor version as the bundled runtime.
- Telegram pinned chats never showed in the pinned row: the connector now reports each chat's pin from Telegram's main list and archive, and follows pin and unpin as they happen. Pins inside a single folder are not mirrored.
- Telegram loaded only the last message of each chat: TDLib often answers the first history request with just the newest message, and the connector took that as the end. It now keeps asking from the oldest message it has until Telegram has nothing older, reads up to 100 messages per chat in the background, and reads 200 more each time a chat is opened. Photos, voice messages, stickers and the like show a label ("Photo: caption") instead of `[messagePhoto]`.
- Telegram profile pictures: chats, and your own account in the sidebar rail (with its Telegram badge), now get their photos. The connector downloads them through TDLib and answers `fetch_avatar`.
- Telegram showed the whole account as failed after any single failed request (a chat it cannot read, a picture that is gone). Errors after login are now only logged; errors during login still show.
- Login prompts (QR codes, codes, errors) are only applied to the account being set up, so another account's background QR refresh can no longer replace the code on screen.
- Telegram never started logging in: TDLib stays silent until it gets a first request, and the connector never sent one. It now sends one, and turns TDLib's request logging down so it no longer floods Shuttle's log.
- Windows: the WhatsApp connector crashed the moment it started (`ctypes.CDLL(None)` raises `TypeError` on Windows, and only Linux needs that glibc heap tuning), so Shuttle restarted it every 2 seconds without end. That is what made console windows open and close non-stop and kept the WhatsApp QR code from ever appearing.
- Windows: Shuttle no longer flashes a console window for each helper it runs (Python, GOWA, signal-cli, `tasklist`, `taskkill`, PowerShell). Every child is started with `CREATE_NO_WINDOW`, on the Rust side (`process_tree::hide_console`) and the Python side (`shuttle_ipc.no_window_kwargs`).
- A sidecar that keeps dying right after it starts is now restarted with a growing delay (2, 4, 8, 16, then 30 seconds) and, after 6 quick exits in a row, left stopped with an error on the account instead of looping forever.
- Windows: Telegram failed with "Component native:tdlib not available for platform windows-x86_64" because no Windows TDLib was ever published. `connectors/tdlib/fetch.sh` now gets `tdjson.dll` and its OpenSSL, zlib and C++ runtime DLLs from the `tdjson` wheel on PyPI (SHA-256 checked). Windows arm64 still has no TDLib build.
- Windows: `terminate_pid` no longer raises on the missing `signal.SIGKILL`, and `pid_alive` no longer calls `os.kill(pid, 0)`, which on Windows sends a Ctrl+C event instead of checking the process. It now asks the OS whether the process is still running. The parent-process watchdog no longer spins if its wait fails.

## [0.7.0] - 2026-11-24

### Added
- Update notices: Shuttle checks for a new release when it opens and every 6 hours while it runs (the Rust side still caches the GitHub answer for an hour). If one is found at launch, a popover next to the settings button shows the version and its release notes. If one turns up while the app is running, the settings button gets a dot with an up arrow instead.
- Static landing page in `site/index.html` (features, why Shuttle, download links). Download buttons read the latest GitHub release at page load, pick the installer for the visitor's OS and CPU, and fall back to the releases page if the API is unavailable.
- Shared WhatsApp contacts show as a contact card (name, number, Message, Copy number, Save .vcf) instead of `Contact: Name (+number)` text.
- Shared locations show a small OpenStreetMap image with the coordinates, Open map and Copy coordinates, instead of a bare Google Maps link.
- The first link in a message gets a preview card with a thumbnail, site, title and description.
- YouTube and Vimeo links get a card with a play button that plays the video in the chat (through a page served on 127.0.0.1, which gives YouTube the normal web origin it needs), plus an Open in browser link. The title and description take one line each and scroll sideways when they are longer than the card.
- Calls get a card, round videos play as videos, and a message type Shuttle can't show says so instead of rendering blank.
- Settings → Privacy: "Show a preview card for the first link" and "Show a small map for shared locations", both on by default. The app fetches these itself (public addresses only, 3 redirects, 4 s, size caps) and caches them under `media_cache/previews`, capped at 50 MB.
- Shuttle hands back its WebView memory while it sits hidden in the tray. After 120 seconds hidden (`performance.unload_hidden_after_secs`) the main window is destroyed and its renderer process exits; clicking the tray icon, launching Shuttle again, or the macOS Dock icon rebuilds it in about a second, with the open chat, its filters and every chat's unsent draft still in place. Notifications, account sync, reminders, scheduled sends and the tray unread count keep running in the background, and a ringing or connected call holds the window open. On Linux with the dev build a loaded window held about 368 MB of process PSS against 210 MB with the window unloaded. Settings → Performance turns this off and sets the delay.

### Changed
- The content security policy allows `frame-src` for `youtube-nocookie.com`, `player.vimeo.com` and the local `127.0.0.1` player page, for the video cards.
- A chat's cached messages are dropped after 5 minutes without being opened, instead of staying for the whole session.
- About: Components and Attributions are compact cards, four per row. Each card shows the name and a status or licence badge; versions, sizes and roles open on hover or keyboard focus (always visible on touch screens). The licence summary now sits under the app description.
- Settings: channel colours moved into Appearance, Feedback moved into About, and the account cards sit up to four per row.
- Chats open on their newest 50 messages instead of a 500-row slice, and reading further back loads another 50 each time you scroll to the top, keeping the message you were reading where it was. A long chat no longer holds its whole history in the window, so switching between chats costs less memory and paints sooner.
- Jumping to a search hit, a reply quote, a todo or a note reads the page around that message and scrolls to it, instead of widening the loaded slice 1000, 4000, 16000 and 64000 rows at a time. Scrolling down from there loads the messages in between until you are back at the newest one.
- Events that refresh a chat (a sync, purged or newly downloaded media) re-read what is on screen rather than replacing it, so history you scrolled to is not thrown away and a new message no longer resets the view.
- Search in a chat now searches the whole chat, not only the loaded messages, and lists the hits with their sender and time so you can jump to any of them.

### Fixed
- About > Components read once and kept that answer, so a component that finished installing afterwards (for example the WhatsApp helper at launch) kept showing "Not installed". It now reads again each time About opens, and a usable system Python shows as "System Python" instead of a missing optional download.
- The WhatsApp connector gives a history import's freed memory back to the OS and reads one history dump at a time (about 44 MB less held after an import and a 96 MB lower peak in a synthetic 112k-message test), and GOWA starts with a 64 MiB Go soft memory limit (`GOMEMLIMIT`, overridable from the environment).
- Voice notes and audio up to 8 MB now download by themselves, so the player is there to press play; a Files setting you chose still wins. Larger audio waits for a tap.
- Tapping a video downloads it and then plays it. A video that cannot be played here says so and offers Save.
- Photos, voice messages and other media without a caption no longer show their own timestamp (`2026-11-24T07:09:13Z`) as caption text. Fixed in the WhatsApp connector for new messages, and in the chat view for messages already stored.

## [0.6.4] - 2026-11-24

### Fixed
- WhatsApp, Telegram and Signal crashed on a clean install with `No module named 'shuttle_ipc'`: their component lists lacked the shared IPC helper script and the Python runtime that every connector script needs. All seven networks now install both.

## [0.6.3] - 2026-11-23

### Fixed
- Installed builds never started saved accounts: connector start-up called the blocking component download from inside the async runtime, which panics, so every account stayed on "connecting" and no component was ever downloaded. The download now runs on its own thread, and accounts on the same network install a component once instead of racing each other.
- The components workflow no longer fails when GitHub has no macOS arm64 runner free: it publishes the other platforms and warns about the missing ones.

## [0.6.2] - 2026-11-23

### Added
- Settings, About shows the running version, checks GitHub for a newer release (once an hour when the tab opens, or on demand), and lists every network's components with installed state, version and download size. A newer release offers **Download update**, verifies the file against the release's `SHA256SUMS` when one is published, then **Run installer**: `.deb`/`.rpm` open in your system installer, an AppImage is marked executable and started, Windows runs the setup, macOS opens the disk image. Shuttle never asks for elevation itself. Drafts and prereleases are ignored, and offline or rate-limited checks say so in plain words.
- Settings, Feedback has a **Copy diagnostics** button: one line with the app version, OS, platform key and installed component ids, ready to paste into the form. It holds no account, chat or message data.

### Changed
- Settings, Feedback opens forms.tfs.qa in your system browser. That form sends `X-Frame-Options: SAMEORIGIN`, so it could never render inside Shuttle; the iframe and its CSP `frame-src` entry are gone.
- Settings, Accounts and every About list (components, attributions) lay their items out in a compact grid of two to four cards per row depending on window width, instead of one full-width row per item.
- Component installs record the manifest version in `components/installed.json`, and the About page reads it back. Entries installed before this change show `Installed` until they are installed again.
- The `built with Cursor Agent` credit is gone from the About page and from the installer's file metadata.
- Idle CPU and memory are lower on every platform. The sidebar's active-account ring is a static gradient, unread badges no longer pulse, a chat preview scrolls only while its row is hovered or focused, and the window title is set once at startup and again only when the unread count changes instead of every second.
- The boot screen is drawn inside the main window and removed once the app loads, instead of a second transparent always-on-top window that kept its own WebView process alive for the whole session. Same look on Linux, Windows and macOS.
- Linux: WebKit runs with its smallest cache model, no page cache and no WebGL (nothing in the UI uses it). `performance.low_memory_webview` in `config.json` (default `true`) turns this off; the hardware-acceleration policy is unchanged.
- The startup message prefill now loads 5 chats per account once per session, and the in-memory message cache keeps the 30 most recently used chats, evicting the least recently used. It used to read 20 chats per account on every inbox reload and cache 200. Opening a chat still paints from the cache at once.
- Conversation rows below the fold skip layout and paint (`content-visibility: auto`) until they scroll into view.

## [0.6.1] - 2026-11-23

### Fixed
- Installed builds could not download connectors: the components URL baked into 0.6.0 pointed at a bucket that never received files, so no WhatsApp connector started and no messages arrived. The upload step never ran (its condition could not see its own env), and the bucket layout did not match the manifest URLs.
- Component archives are no longer attached to the GitHub release when a bucket is configured, so the release holds only the installers.
- The installers were named 0.6.0 because `tauri.conf.json` kept the old version; it now matches the other version files. The components workflow also runs in the `production` environment and clears stale component files from the release.

### Changed
- Release CI reads `POSTHOG_PROJECT_TOKEN`, `POSTHOG_HOST`, `S3_BUCKET`, `S3_ENDPOINT` and `SHUTTLE_COMPONENTS_BASE_URL` from repository variables; only the S3 keys stay secrets. The build fails if the PostHog token is missing.

## [0.6.0] - 2026-11-20

### Added
- Settings, Feedback tab with the feedback form embedded. The form loads only after you press the button, and Shuttle sends no chat data with it. The form's own script is not loaded into the app.
- `PRIVACY.md`: every case where data leaves the computer, who receives it and how to turn it off. Settings, About shows the installation ID for deletion requests.
- Usage diagnostics now carry what is needed to tune Shuttle for weak computers and many accounts: real CPU and memory of Shuttle and its helper programs on all three OSes, account count ranges (1, 2-3, 4-5, 6-10, 11 or more), chat and message count ranges, and median, 95th percentile and slowest time for the chat list, opening a chat and search. Still no names, numbers, identifiers or message content.
- `.github/workflows/ci.yml`: Python and Rust tests, `svelte-check`, `gitleaks`, `cargo deny` and `npm audit` on every push and pull request, plus a weekly advisory run.
- `deny.toml`: licence allow list (permissive only, matching the AGPL plus commercial model) and advisory policy.

- Licensing: Shuttle stays AGPL-3.0-or-later, with a separate paid commercial license (`COMMERCIAL-LICENSE.md`) for products that cannot meet the AGPL, and a contributor license agreement (`CLA.md`, `CONTRIBUTING.md`) that lets the project offer that license. `docs/licensing.md` and `ATTRIBUTION.md` now state that signal-cli, GOWA, TDLib and the Python runtime are downloaded components rather than bundled, and cover dependency rules and the Shuttle name and logo. The installer ships the AGPL text once, as `licenses/Shuttle-AGPL-3.0.txt` (the duplicate `third-party/licenses/AGPL-3.0.txt` is gone).
- Typing `@` in a group chat opens a list of that group's members (not every contact) above the composer. Typing more letters filters it, Up/Down move through it, and Enter or Tab tags the person (Esc closes it). Picked names are sent as real WhatsApp mentions.
- Pasting an image, video or audio file into the composer asks, next to the input, whether to send it as media or as a file (document). A pasted document stages as a file straight away.
- `docs/beta-checklist.md`: keys to supply, distribution, optimization and risk checklist for the beta.
- Settings has fields for your OpenRouter API key and model id, and for your Giphy API key. GIF and sticker search works as soon as you add a Giphy key, with no rebuild.
- Release workflow signs builds when secrets are present: macOS (Developer ID and notarization), Windows (code-signing certificate with timestamp) and Linux (GPG detached signatures plus `SHA256SUMS`). Releases now include AppImage, rpm and NSIS installers as well as deb, dmg and msi.
- Connector components are attached to the same GitHub release as the installers, and the app downloads them from there by default (`SHUTTLE_COMPONENTS_BASE_URL` still overrides). An Intel macOS component set is published too.
- Files can be dropped onto a chat. Dragging one over the chat shows a `Drop to attach` overlay, and dropping one or more files puts them in a bar above the input with a picture preview, the file name, the size and a remove button; the caption goes in the normal input and each file is sent as its own message with the caption on the first. Photos go as photos, videos as videos, audio as audio, and anything else as a document under its own name and type. Pasting an image from the clipboard fills the same bar. A file dropped anywhere outside the chat no longer makes the window navigate to it.
- In search results across several accounts, each chat and message result shows its account name at the right end of the name line and the account's accent colour as a bar on its left edge. Picking one account hides the account name.
- In a WhatsApp group where only admins can send, the composer is replaced by "Only admins can send messages", with the attachment, emoji, GIF, schedule and reply controls hidden. Such chats are not offered as forward targets. The connector reports whether the group is admin-only and whether you are an admin, refreshed every 5 minutes and on connect. A chat that never reported this stays writable.
- On startup Shuttle preloads the last 15 messages of each account's 20 most recent chats so those chats open without waiting. Every open still re-reads the database and replaces the cached rows.
- A status post carries the link card WhatsApp attached to it (`url`, `title`, and a stored preview image), and every media status carries `thumbnail_path`. Channels report their real name from GOWA's newsletter info and from the history dumps, so `Newsletter 123456` is no longer the name a channel has to keep.
- A WhatsApp direct chat shows an audio and a video call button in the contact bar above the messages, with icons instead of emoji. GOWA v9.9.0 has no route that places a call and only rejects incoming ones, so the buttons open that chat in WhatsApp, where the phone or the desktop app starts the call, and a toast says so. When the chat has no phone number to link to, the toast says the call starts on the phone. The same two buttons in the contact details panel behave the same way for WhatsApp and keep calling directly on the connectors that advertise `calls:`.
- Message actions in the right-click menu: a quick bar of six reactions plus "+" for the full emoji picker (choosing your current reaction again removes it), Edit for your own text or caption within 15 minutes, Delete with "Delete for me" and, for your own messages within two days, "Delete for everyone", and Translate. Reactions show at once and the network's answer is the truth; a failed action shows a toast and rolls the reaction back.
- Edits and deletions made on the phone or by the other person now show in Shuttle: an edited message gets a small "edited" label, a message deleted for everyone stays in place as "This message was deleted", and one deleted for you is removed and never comes back through a later sync. Sent and received changes take the same path into the database.
- Opt-in translation through a LibreTranslate-compatible server you choose (Settings > Privacy > Translation, off by default). The translation appears under the message and is never saved. Without a server, Translate opens that setting.
- Connectors declare which message actions they support (`actions` on each connector: react, edit, delete, delete for everyone, and the edit and delete-for-everyone time limits). Only WhatsApp supports them today; the core enforces the same rules before anything is sent.
- URLs in message bodies are links: the accent colour on an inbound bubble and the bubble's own text colour on an outbound one, underlined on hover. They open in the system browser, never in the app window.
- A new Forward dialog: pick any number of chats on any account (they stay ticked while you change the account filter or search), each row shows the avatar, the account with its network icon and a group icon. Send forwards at once; the clock button schedules the forward instead. Failed chats are listed and stay selected, and Send retries only what failed. Forwarded messages carry WhatsApp's "Forwarded" mark and show a small "Forwarded" label in Shuttle.
- Select several messages: right-click a message and choose Select, then click messages (shift-click for a range) and Copy, Forward, Star, Translate or Delete them together from the bar above the thread. Esc leaves selection. Actions that do not apply to some messages say how many were skipped.
- View contact: in a group, right-click someone else's message and choose View contact. It opens your chat with that person on the same account, or, if you have none, their name and number without creating a chat.
- Scheduled forwards keep the original message, not a copy of its text, so a scheduled photo or file is fetched and sent with its caption when it is due.
- Replies are real WhatsApp replies: Reply shows a preview bar above the input (× or Esc cancels) and the next send is linked to that message, including in groups. Replies to media send the link too, but GOWA v9.9.0 may ignore it.
- Replies show a quote block (author, snippet or media label, image thumbnail) at the top of the bubble; click it to jump to and highlight the original. Incoming replies, replies made on the phone and history imports carry their link, and messages stored earlier are linked by a one-time background pass.
- Copy button in the media viewer (also Ctrl/Cmd+C) and a "Copy media" entry in the message menu put the downloaded media on the system clipboard (image data plus file reference for images, file reference for other files) so it pastes into other apps; where the OS can't take a file, the path is copied as text.

- Chat list previews start with an up or down arrow for sent or received, and group previews name the sender ("Samah: Hey test"). Existing chats are backfilled from their newest message.
- Group `@mentions` render as highlighted names (saved contact, push name or phone number; "You" for yourself); the WhatsApp connector reports mentions from history.

- Settings → Media & storage: save folder, "Ask where to save each time", keep downloaded media for N days (default 60, or forever) with daily cleanup, cache size and "Clear downloaded media now". Cleanup never touches saved files or chats on the network.
- After saving, a bottom-right "Saved to <path>" toast; clicking the path shows the file in the system file manager.
- Per-account media auto-download for images (on), videos (off) and files (off), with per-chat overrides from the chat list's right-click menu.
- Media that is not downloaded shows its WhatsApp preview where available, its size and a download button, including in the media viewer.

- WhatsApp reactions from live events and history are shown as a pill on the message bubble, with who reacted on hover.
- Per-chat note items, added from the chat panel or by right-clicking a message, each with an optional countdown timer or alarm.
- Todos and notes created from a message keep a quoted snippet; clicking it jumps to and highlights the message.
- In-app date and time picker with presets for scheduled messages, forwarding, reminders and note alarms; it closes on outside click or Escape and applies on Enter.
- The media viewer shows a thumbnail strip of the chat's images and videos, navigable by click, arrow keys or mouse wheel.

- Switch the selected theme’s dark mode on a custom schedule, by system preference, or from sunset to sunrise at a selected location.
- Choose an accent colour for each account; the sidebar shows its colour and unread count, and the combined conversation list marks each account with a matching stripe.
- Show the unread total in the window title and as a desktop taskbar or Dock badge where supported.

### Changed
- Chat rules look up the newest message, newest timestamp and unread count through a new index (`idx_messages_conv_epoch`). Measured on a synthetic 200,000-message chat: newest-message lookup 128 ms to 0.02 ms, timestamp maximum 45 ms to under 1 ms. The index builds once on first launch (about 0.15 s for 200,000 messages).
- Dependencies updated for security advisories: `rusqlite` 0.41 (bundled SQLite fix), `zip` 9, `rustls`, `rustls-webpki`, `quinn-proto`, `tokio`, `zstd` and the npm `uuid` pulled in by the Giphy SDK. `cargo audit` and `npm audit` are clean except one accepted `age` advisory documented in `deny.toml`.
- Release builds ignore empty signing secrets, so unsigned builds work without any Apple, Windows or GPG setup. The README lists the first-launch warnings.

- The sidebar's active account keeps its own accent colour on the left bar and its picture gets a rotating two-colour ring; inactive accounts are 10% smaller. All Chats gets a rotating theme-accent ring when active.
- Status cards drop the picture circle; the name sits on one line and scrolls like pinned chat names.
- The audio and video call buttons on a WhatsApp chat open a panel beside the buttons instead of opening wa.me at once; "Open in WhatsApp" is one click inside it.
- Translation now runs through your own OpenRouter model instead of a LibreTranslate server, so the same key and model can serve other AI features later. Nothing is sent until a key is set.
- Unread counts in the sidebar skip channels and status updates.
- New > Contact shows names with small avatars instead of raw WhatsApp JIDs, lists saved contacts and people you already chat with, and has an "Include unknown group members" toggle (off by default). Typed numbers are normalised and checked against WhatsApp; errors show inline, and Esc or a click outside closes the dialog.
- Downloaded media is cached with a proper file extension (file name, then mime type, then file contents).
- Reply no longer prepends `> quoted text` to the draft; "Send later" is disabled while replying.

- New Shuttle logo (`shuttle-logov1.1.svg`) replaces the old emoji icon everywhere: app, window and tray icon, installer icons (`.ico`, `.icns`, Windows Store tiles), iOS and Android launcher icons, favicon, sidebar brand, and splash screen. iOS icons are opaque on white.
- Downloaded media, avatars and previews live in an app-private cache (`<data dir>/media_cache`) instead of `~/Documents/shuttle`; only media you explicitly save goes to your save folder. Existing files in the old folder are left in place and stay readable.
- Saving media never overwrites an existing file (`name (1).ext`), and backups with downloaded media include the new cache.
- GOWA's duplicate copy of each download is removed after transfer.

- Pinned chats are a horizontal avatar row at the top of the list pane (network and unread badges, marquee name for long titles, account accent bar under the name) instead of rows in the chat list. The row is compact: 36 px avatars with a proportionally smaller unread badge.
- Every message bubble has the same 10px rounding on all four corners; the run-based tail corners are gone (bubble gaps are unchanged).
- Saved and copied media files are named after the account, the chat and the message time, e.g. `Work-Mum-261112-1325.jpg` (local time, two-digit date and time, safe on Linux, Windows and macOS). Documents keep their own file name.
- When no chat is open, the main pane shows an Updates home with status cards and a Channels list; WhatsApp channels moved there from the chat list (still found by search). On phones it sits above the chat list.
- Reminders live on notes: the chat panel's separate "Remind me" section is gone, and existing chat notes and unfired reminders are migrated to note items.

- Use Shuttle’s PostHog project configuration instead of the unrelated TFS instance.

- Replace Sentry with opt-in PostHog error tracking; exception reports exclude raw errors and stack traces to protect private messaging data.

### Fixed

- A word still being composed with an input method is no longer doubled when the panel hides.
- Right after the panel is shown, a digit opens that chat even if the last chat was still open. It used to be typed into the empty reply box.
- WhatsApp messages no longer wait behind a long history sync or avatar backlog: sends run on their own lane in the connector, so they go out at once and stay in order.
- A sticker no longer shows a stored timestamp such as `2026-11-19T06:03:15Z` under it.
- Shuttle no longer freezes and eats gigabytes of memory when a chat with hundreds of media messages (a sticker-heavy group) is open. The thread's media effect watched the maps it filled, so each finished file read re-ran it over every message and started the reads still in flight again, a quadratic pile-up of IPC calls and pending promises. Reads in flight are now tracked and the effect no longer subscribes to the result maps.
- Recording a voice note in the installed app no longer reports that Shuttle is not allowed to use the microphone. The webview was left to deny its own microphone request: WebKitGTK denies a `permission-request` signal nobody handles, and WebView2 fell back to a browser prompt a desktop app cannot draw. Shuttle grants the microphone to its own window on Linux and Windows, keeps the camera and every other request on the engine's default, and ships the macOS usage description and audio-input entitlement so the one-time macOS prompt can appear. When a real OS denial happens the dialog now names the macOS or Windows switch to open instead of blaming the app.
- Videos and other media from WhatsApp groups no longer show the word `unknown`. The connector read the sender's verification level as the message text, and live media was not recognised as media. Live videos, images, audio, documents and stickers now arrive as media with their caption, and `unknown` bodies already stored are repaired from the caption on startup. Messages stored before this keep only their caption as text, since they hold no media details.
- Right-click Copy on a photo, video or file copies the file itself, downloading it first when needed, instead of the text `[image]`. A caption is not copied with it, so text fields do not paste the caption in place of the picture.
- Opening a chat, including one you just left, no longer flashes "No messages synced for this chat yet". The thread now keeps the last messages of each chat in memory and shows them immediately, shows a spinner when a chat has nothing cached yet, and only shows the empty state once the read has finished. The account wake-up no longer delays reading messages.
- The Updates view no longer prints a connector placeholder as a chat name. A channel or group stored as `Group`, `Channel` or `Newsletter 123456` shows the name the connector reported, then the same chat seen through another account, and only then a neutral label such as `Unnamed channel`. Chat list avatars use the same name.
- A status card shows the picture of the first slide rather than of the newest post, and the story viewer draws that cached preview while the full media downloads. A status no longer opens onto a blank stage or `Could not load media`, and a feed refresh no longer leaves the viewer on an empty slide.
- An Instagram reel or Facebook video status shows a preview card with its picture, title and host name, plus a link chip that opens in the browser, instead of the raw URL as the story body. A link status with no picture shows the host name and title alone. Emoji-only statuses draw large and centred.
- WhatsApp chats show their picture previews again. Previews extracted from the history dumps were marked done while an earlier build wrote them to the Documents folder, so no chat had one and the backfill never retried. The sync state now records where previews went and re-extracts them when they are missing, and previews an older build left in the Documents folder are copied into the account cache. On the test account 671 previews came back.
- WhatsApp statuses no longer stop at the newest 80 posts, and the statuses the phone had already synced are included. GOWA was read one page deep and the history dumps' `statusV3Messages` were never read; both are paged and imported now, and an author known only by LID is reported as their phone number.
- WhatsApp messages show their formatting instead of the raw markers. `*bold*`, `_italic_`, `~strikethrough~`, `` `monospaced` ``, triple-backtick blocks, `> quotes`, `- ` and `* ` bullets and `1. ` lists are drawn as the reader expects, nested marks included, and links and mentions still work inside them. A lone marker, `snake_case` and `2*3*4` stay literal. Other networks render their text exactly as before.
- A sticker is drawn on the chat background, at its own size, with no bubble, border or shadow around it and no time under it. Its time appears only while the pointer is over it. Stickers download by themselves whatever the auto-download setting says, since the sticker is the message, and the cached preview is shown until the file lands.
- The voice note is recorded in the composer, not in a dialog. The microphone button after Send starts a take at once and its face becomes a pause button above a stop button, while the text input becomes a running timer with a level meter. Pause freezes the timer and the same button resumes the take; stop shows a player with the take's own waveform, a playhead you can click or arrow through, the duration and a discard button, and Send then sends it. Escape or discard drops the take, and the microphone is released on every path.
- The attach menu's Document entry offers every file type again, including zip, apk and bin, and takes several at once. A file whose type is not recognised is sent as `application/octet-stream` under its own name. The narrow `.pdf,.doc,.docx` list it had hidden most of those files from the picker.
- The location and poll forms stay inside the window at any width and scroll their contents when the window is short, instead of running off the right edge when the attach menu sits at the right of the composer.
- The `Forwarded` marker is a small pill in the top right corner of the message with a forward icon, on its own line beside the sender name, so it never covers the name or the reply it quotes. It reads on both the received and the sent bubble, in both themes.
- A WhatsApp poll is drawn the way WhatsApp draws it: the question in bold, `Select one` or `Select multiple`, one row per option with its vote count, a voter chip, a bar sized by that option's share of the votes and a tick on the option this account picked, then the time and ticks and a `View votes` button that lists who picked what. Options are display only, because GOWA v9.9.0 cannot cast a vote.
- A poll vote folds into the poll instead of arriving as its own `Poll vote: <option>` chat message. The connector reads the `poll` object GOWA reports beside a poll message: a creation becomes one message carrying `metadata.poll`, and a vote, a poll edit or an added option becomes a fact the core folds into that message by voter, so a replayed vote or a changed mind converges on the same counts and never moves the chat's preview or unread count. A vote for a poll that is not stored yet is dropped rather than invented as a message.
- Forwarding photos, videos, voice notes, stickers and documents sends the file with its caption. It used to send only the caption, or the media's internal id when there was no caption, behind a "Forwarded:" text prefix. Media that is not downloaded yet is downloaded first; locations and polls are reported as not forwardable instead of being sent as text.
- Forwarding a photo, video or other media that has no caption no longer sends its file hash (a string like `nDXT4hDD…QJs=`) as the caption. The core and the WhatsApp connector now treat a base64 file hash as no caption, the same rule the thread already used to hide it.
- Contact details no longer flickers between "Loading…" and the media grid while chats update in the background. The profile reloads only when you open a different chat, so thumbnails stay put and the dialog keeps its height.
- Linux: the Shuttle logo now shows in the panel and alt-tab. The 512 px window icon was silently dropped on X11 (no `_NET_WM_ICON`), so Linux now sets the 128 px icon; the icon is also re-applied when the window is first focused.
- Starting a chat from New > Contact (picking a contact or typing a number) now opens the thread; the new empty chat used to fall outside the loaded list page and never opened.
- Copy media from the message menu copies the actual file instead of its path; copied and saved media get readable names with extensions (e.g. `Work-Mum-261112-1325.jpg`, documents keep their name) via a small self-pruning staging folder.
- A pinned chat that receives a message brings the pinned row back to its left end, so the newest chat is visible. It used to scroll only when the first pinned chat changed, which never happened when that chat was the one updated.
- The window icon uses the large artwork instead of the 32 px icon, so Alt-Tab and the taskbar are no longer pixelated (Linux and Windows).
- The list-pane search field fills its whole pill and no longer shows an inner border or focus ring.

- A captionless media reply could take the quoted text or GOWA's reply JSON as its body.

- Scrolling up in a chat with the wheel or PageUp no longer snaps back to the latest message; the view follows new messages only when you are at the bottom or just sent one, and stays put while older messages or media load.
- The reaction pill sits at the bottom-left of the bubble so it no longer covers the time and ticks.
- Media and files no longer repeat the sender's name, a MIME type or the file name as a caption; captionless media from history keeps a proper placeholder.
- When a pinned chat gets a new message while the pinned row is scrolled, the row scrolls back so it is visible at the left end.

- "Save media" wrote nothing and left the window stuck on a full-screen preview; it now saves to the save folder (or asks) without navigating away.
- A successful media retry clears the earlier download error.

- Group messages imported from WhatsApp history were stored under the group's number; they keep their real author (repaired on next sync), and every member's first message in a run shows their name in a stable colour.
- The media viewer and image editor close on Escape or a click outside the media, and the viewer always has a close button.

- Prevent image message bubbles from expanding beyond the displayed image width.
- Keep account photos visible when switching account filters, and show account accents independently of network icon colours.
- Look up WhatsApp profile names for unsaved conversations and retain reported business names; long previews restart after reaching the end.
- Make status updates clickable and keep playback and account feeds separate.
- Reorganize conversation previews, unread badges, timestamps and pin markers; show available WhatsApp profile and business names for unsaved contacts.
- Accept tweakcn theme share URLs as well as theme IDs, and show progress while a theme is applied.

- WhatsApp media above the former 2.5 MB preview / 12 MB document cutoffs now downloads in bounded chunks to an atomic file (up to 2 GB for messages; statuses retain 30 MB). Interrupted downloads do not leave usable partial files. Local previews use Tauri's scoped file protocol instead of full-file base64 copies.
- Media failures show a safe reason and a retry button; successful retries clear the stored error. Save media waits for the download result instead of looking at stale message metadata immediately after queuing it.
- WhatsApp waits for authenticated status rather than treating a connected socket as a logged-in device.
- Aligned JavaScript Tauri packages with the Rust minor versions, and removed the quick-switch accessibility and unused-style warnings.

- Use the bundled icon for the native desktop window and display the sidebar logo at the full rail width without a colored container.

- WhatsApp retries contacts and pinned/archived settings after initial linking, refreshes group subjects from the groups endpoint, and updates older chats outside the catch-up page. An initially empty address book no longer leaves names and pins missing until reconnect.
- WhatsApp imports history dumps that arrive after the initial chat listing. Saved names also appear on the account's own chat.

### Removed

- The unused per-kind media retention setting in contact details, and the old reminder commands (replaced by note commands).

## [0.5.0] - 2026-11-11

### Added

- WhatsApp read receipts reach WhatsApp. When read receipts are on for a chat, opening it sends a receipt for its newest message. The read call used to do nothing.
- A chat read on another device (phone or WhatsApp Web) clears its unread badge in Shuttle.
- `SHUTTLE_GOWA_VERSION` overrides the GOWA release that `connectors/gowa/fetch.sh` downloads. The default is the pinned release.
- Automated tests for the WhatsApp connector (`python3 -m unittest discover -s connectors/tests`) and for the chat-state rules (`cargo test` in `shuttle-app/src-tauri`).

### Changed

- WhatsApp accounts are kept apart. Each account imports only its own GOWA history dumps, reads pinned and archived flags only for its own number, and stores media and avatars in its own folder under `Documents/shuttle/<account id>/`.
- Each WhatsApp account has its own worker thread in the connector, so one account connecting or syncing no longer delays sends from another.
- Chat order is the same everywhere: pinned first, then newest chat time, then title. Chat time only moves forward, and the preview follows it.
- Unread badges come from a per-chat read marker instead of a counter. Opening a chat, sending from any device, or reading on another device clears the badge. History sync no longer changes badges. Existing badges are kept on upgrade.
- "Mark as unread" keeps at least one unread until the chat is read again.
- Desktop notifications fire only for new messages that arrive live or through catch-up, are newer than the chat's read marker, and are at most 10 minutes old. Old history never notifies.
- WhatsApp catch-up makes one chat-list request per cycle and fetches only messages newer than each chat's last seen time. It emits events only when something changed.
- The WhatsApp message backfill runs once per chat, not continuously. The record of finished chats is kept in `connectors/whatsapp/<account id>/sync-state.json` under the data directory.
- Opening a chat reads only that chat's recent messages from GOWA. History dumps are imported once each, never when a chat is opened.
- The connector's unread counts and sort hints are ignored. The app decides unread and order itself.
- The conversation list is sorted and paged in the database. Refreshes are debounced, keep the pages already loaded, and no longer jump back to the first 30 chats.
- Idle use is lighter: a repeated WhatsApp event writes nothing, and the database uses `synchronous=NORMAL`.
- The GOWA release is pinned to v9.9.0, and each download is checked against its SHA-256. A checksum mismatch stops `scripts/publish-components.sh`. The pinned release has no Windows ARM build, so WhatsApp cannot be fetched on Windows ARM with this pin.
- **Upgrade note:** the first WhatsApp start after upgrading imports history dumps again and runs the one-time message backfill once for each chat.

### Fixed

- One person no longer appears as two chats when WhatsApp reports the contact by phone number and by LID. Duplicates merge into one chat, and messages, notes, todos, reminders, forwarding rules and scheduled messages move with it.
- WhatsApp chat names follow one order: saved contact, business verified name, push name, stored title, then the phone number. Groups use the group subject. A new chat is never named after its sender, and the account's own name is never used as a contact name.
- Messages without a valid timestamp or ID are dropped and logged. They used to be stamped with the current time, which put old messages at the top of the list.
- Sent messages get their WhatsApp ID and the `sent` status, and the echo of a sent message updates the local row instead of adding a duplicate. A failed send marks only that message `failed`. It no longer puts the whole account into an error state.
- A failed chat fetch no longer moves that chat's cursor, so messages it missed are fetched on the next catch-up.
- A message that arrives in the same second as the last one seen is recovered by a slower sweep.
- A failed WhatsApp contacts fetch keeps the previous contact names instead of clearing them.
- `scripts/publish-components.sh` had a syntax error (a stray quote in the TDLib check). It is fixed.

### Removed

- The continuous WhatsApp message backfill added in 0.4.0.
- Re-reading history dumps each time a chat is opened.
- A leftover debug logger that wrote to a hard-coded path on conversation and message events.

## [0.4.0] - 2026-09-04

### Added

- WhatsApp status updates appear as a horizontal stories row at the top of the conversation list. Tapping a status opens a full-screen viewer (progress bars, hold to pause, tap sides to seek).
- Paginated conversation list: the UI loads ~30 chats at a time with scroll-to-load-more; search still queries the full SQLite inbox.

### Changed

- WhatsApp connector continuously backfills message text for every chat (up to 500 messages each, throttled) so search and opening older threads hit local data sooner.
- Account hibernation is **off by default**; enable it globally under Notifications or per account in Accounts.
- Conversation list order follows WhatsApp chat list rank when synced, then recency.
- Status row avatars use neutral rings (not accent) so business profiles are not mistaken for unread; status count badge shows number of posts.

### Fixed

- Incoming WhatsApp messages show up live: the connector registers a local GOWA webhook (websocket often never carries chat events), normalizes chat JIDs, and catch-up polling is tighter.
- Opening an unread chat stays pinned to the latest messages instead of landing further up after an empty-then-load layout race.
- Conversation recency follows WhatsApp’s chat list even when GOWA has not stored the newest message body yet (history preview refresh no longer rewinds timestamps).
- WhatsApp history JSON ingest reads every `history-*.json` dump (not only the newest eight), merges chats by phone JID, and re-applies that dump when you open a chat so existing backup bodies show without waiting for a new inbound message. Threads whose WhatsApp list time is ahead of stored bodies say so instead of implying a live message is required.
- Active conversations sort by message recency instead of stale sync-time list ranks.
- WhatsApp business/verified names take precedence over incorrect saved/self-account labels, and outgoing websocket events resolve the recipient JID.
- WhatsApp Business chats no longer show your own business brand name; titles prefer the address book and reject GOWA’s leaked self display name.
- Conversation list pins sync from WhatsApp (whatsmeow chat settings) so pinned chats like Message yourself stay at the top like WhatsApp Web.
- Opening a chat (and sending a message) snaps the thread to the latest message.
- Status/stories row sits above the scrollable conversation list so it is not covered while scrolling.
- Unread chats use a light row tint only (no left accent bar), so business chats are not mistaken for a special border.
- Conversation list unread badges no longer stretch into full-width bars (Settings `.row > *` flex rule was leaking globally).
- Desktop shell uses CSS grid with a fixed viewport height chain so the rail, list, and thread stay side-by-side down to 640px.
- Hibernation and quit no longer panic: connector shutdown uses sync `kill_process()` instead of Tokio `start_kill()` / `kill_on_drop` (which require a runtime on the main thread).
- WhatsApp waits through GOWA `SESSION_SAVED_ERROR` while the saved session reconnects instead of bailing early.
- Contact names are restored from the address book and no longer overwritten by phone-number placeholders from backup sync.
- Unread chats get a tinted row highlight; WhatsApp history/backup `unreadCount` is ignored so stale badges (e.g. business chats already read in WhatsApp) are not reapplied.
- Status row scrolls with mouse wheel and click-drag.
- Desktop three-pane layout fills the window (no stacked half-height panes) for tiled widths down to 640px.
- Conversation list hides `status@broadcast` as a normal chat.
- WhatsApp catch-up that recovers messages missed by the websocket now counts as live (bumps unread + UI), not as history sync.
- Status/stories row stays visible: feed parsing accepts GOWA `messages` payloads, catch-up refreshes the feed, empty snapshots no longer wipe it, and the row stays above the scrollable list.
- Sidebar account buttons show the account profile photo (circular) with the network icon inset at the bottom-left.
- Empty WhatsApp protocol stubs are no longer stored as blank messages; threads with no synced content show an explanation instead of an empty pane.

## [0.3.2] - 2026-08-22

### Changed

- Connector/GOWA process lifecycle is cross-platform: Linux `PR_SET_PDEATHSIG`, Windows job objects (`KILL_ON_JOB_CLOSE`), macOS/Windows parent watchdog threads, and platform-specific orphan/cmdline checks (Linux `/proc`, macOS `ps`, Windows PowerShell CIM).

## [0.3.1] - 2026-08-21

### Added

- Single-instance lock: launching Shuttle again focuses the existing window instead of opening a second copy.
- Window title shows app version and a live locale date/time (`Shuttle 0.3.1 — …`).
- Hard cap of **one OS process per connector** (pidfile reclaim of orphans) and **one GOWA** instance (lock + stray kill before start).
- Connector and GOWA children are parented to Shuttle (Linux `PR_SET_PDEATHSIG`, `kill_on_drop`, no detached GOWA session) so killing/quitting Shuttle tears them down too.

### Changed

- Outbound chat bubbles, send button, search highlight, and related accents follow the active tweakcn theme (`--bg-bubble-out` / `--text-on-accent`) instead of a hardcoded blue gradient.
- Regenerated desktop/mobile app icons from the in-love emoji logo (including Android launcher assets and a real `.icns`).

### Fixed

- Sending no longer silently succeeds when the connector isn’t running: start/send errors are surfaced, failed messages are marked `failed`, and the composer draft is restored when nothing was queued.

## [0.3.0] - 2026-08-21

### Added

- Account **hibernation**: idle sidecars stop after a configurable timeout (default 5 minutes), with optional periodic wake to sync (default 15 minutes). Opening a chat or sending wakes that account. Per-account overrides in Settings (use default, always on, or custom times). Sleeping is distinct from permanent disable.
- One sidecar **process per network**, not per account: multiple WhatsApp / Telegram / … accounts share a Python process. `disconnect` detaches one account; `shutdown` exits when the last account leaves.
- System tray with close-to-tray, unread tooltip, Ctrl/Cmd+K quick switch, and documented keyboard shortcuts (Settings → Keyboard).
- In-thread media lightbox (images, video, PDF attempt), canvas image editor on photo attach (crop, rotate, pen, arrow, pixelate), and Save media from the message menu.
- Backup file pickers, optional downloaded media in the export bundle, and a restart prompt after restore.
- Account workspace assignment in Settings and the account context menu; conversation Notes and Remind menu items.
- `scripts/rss-sample.sh` to sample Shuttle + child RSS the same way as the Ferdium reference run.

### Changed

- Product north star documented across README, overview, and roadmap: lightweight + responsive as the no-thought answer for resource use, plus cross-platform QoL and contributor-friendly sidecars; Ferdium ~2.7 GiB idle benchmark remains the 50–70% RSS bar to beat (~0.8–1.35 GiB on 4 WhatsApp + 1 Telegram).
- Unread totals skip muted accounts and muted chats.
- Connector capability flags match reality (no fake `calls:audio`; Messenger and Instagram no media cap). Call UI is an honest notice rather than a fake in-call mixer.
- Live notifications pause while an account is asleep.

### Fixed

- Workspace fallback uses seeded `default` instead of stale `others`.
- Reminder `datetime-local` shows local time.
- Backup export/restore surfaces errors in Settings.
- Scheduled sends stop retrying after repeated failures.

## [0.2.1] - 2026-08-19

### Fixed

- Release CI now passes `VITE_GIPHY_API_KEY` into `tauri build` so Giphy works in production installers when set as a GitHub Environment secret.
- Release CI: install real macOS Rust targets (`aarch64` + `x86_64`) instead of invalid `universal-apple-darwin` rustup triple; pass universal target only to Tauri.
- Release CI: install `xdg-utils` on Linux so AppImage bundling succeeds on ARM runners.
- Release CI: install `libfuse2` on Linux for reliable AppImage bundling via linuxdeploy.
- Release CI: pass `--` before Windows bundle flags on the default `tauri build` path so `--bundles nsis` is parsed correctly.

### Changed

- `.env.example` documents that `VITE_GIPHY_API_KEY` can be set locally or via GitHub Environment secrets for release builds.
- Release CI reads `.github/ci-rebuild-platforms.txt` to rebuild only failed platforms instead of the full matrix every push (`all` / platform names / `none` to skip). Tag pushes always build the full matrix and publish GitHub Releases with changelog notes and one primary installer per platform (`.deb`, `.dmg`, `.msi`).

## [0.2.0] - 2026-08-19

### Added

- Rich **Contact details** modal: profile fetch, copy phone, media/docs/links/starred tabs, call buttons, workspace/priority organize row.
- **Star and pin** messages: DB migration, context menu actions, badges in thread.
- **Search scopes**: global, per-network, and in-chat message search with jump-to-hit.
- **Call protocol** and **CallPanel** UI; Signal/Telegram audio call paths; WhatsApp calls shown disabled with tooltip.
- **Giphy** GIF and sticker picker (`@giphy/js-fetch-api`) with infinite scroll; Rust `fetch_url_bytes` for reliable media download.
- **Emoji picker** (`emoji-picker-element`) in composer.
- Attachment menu icons; Giphy/emoji/sticker composer buttons.
- **Media retention** settings (per-type expiry days) in Contact details → Account tab; stored in app config.
- New Shuttle **app icon**, favicon, and window/taskbar icon (in-love emoji SVG).
- `VITE_GIPHY_API_KEY` in `.env.example`; Vite `envDir` points to repo root.
- Component publishing workflow and bundled connector runtime scripts.

### Changed

- Conversation list sorting uses GOWA `list_rank` and `force_recency` for WhatsApp parity.
- Message bubble spacing: no inner margin between content and time; 2px gap after bubble.
- Sent images/GIFs embed as data URLs locally; GIF sends use `compress: false` for WhatsApp.
- Contact details media/docs tabs use 6-column scrollable grids; thumbnails load from disk cache.
- App shell layout hardened: fixed sidebar rail, list pane, and thread pane with overflow clipping.
- Auto-scroll to bottom on conversation open and when new messages arrive (if near bottom).
- Default organization: single **Default** workspace; workspace/priority filters appear only after custom entries.
- **Settings → Workspaces & priorities**: add and remove priority labels.

### Fixed

- Empty message bubbles and garbage bodies (hex keys, JIDs) hidden in thread.
- `[Image]`/`[Sticker]` placeholder text no longer shown below media bubbles.
- WhatsApp: saved contact names via GOWA contacts and `sender_display_name`.
- WhatsApp: GOWA `POST /devices` “already exists” treated as success on resume.
- CSP allows `https:` images for Giphy previews; Giphy env loaded from repo-root `.env`.
- `tauri dev` compile warnings and unused CSS selectors cleaned up.

## [0.1.3] - 2026-08-18

### Added

- Full [tweakcn](https://github.com/jnsahaj/tweakcn) theme integration: fetch by URL/id, apply colours and Google Fonts, reload app.
- Default theme: tweakcn **Light Green** (`cmlhfpjhw000004l4f4ax3m7z`) with light colour scheme.

### Fixed

- Light mode form controls (dropdowns, inputs) now use theme `--input` / `--text` instead of staying dark grey.

## [0.1.2] - 2026-08-18

### Added

- Startup splash screen with Shuttle logo while the app loads.
- Tabbed Settings layout (Appearance, Notifications, Privacy, and more) instead of one long page.
- Color scheme picker buttons in Settings → Appearance.

### Changed

- App icons and favicon regenerated from the Shuttle logo.
- Settings cog moved to the bottom-left rail; highlights when Settings is open.
- Installer metadata: author **Sheese Sheikh** ([shee.se](https://shee.se), [github.com/smsheese](https://github.com/smsheese)), Shuttle description, and Cursor Agent credit.

### Fixed

- Settings toggles and checkboxes no longer broken by global `appearance: none` on inputs.

## [0.1.1] - 2026-08-18

### Fixed

- Startup crash on launch: telemetry background tasks (PostHog batching and performance sampling) now use Tauri's async runtime instead of bare `tokio::spawn`, which panicked with "there is no reactor running".

## [0.1.0] - 2026-08-18

Testing vs production telemetry configuration via environment variables. Local `.env` for development; GitHub Environments bake secrets into CI binaries. Sentry `environment` and PostHog `$environment` are `testing` or `production`.

### Added

- `.env.example` with `SENTRY_DSN`, `POSTHOG_API_KEY`, `POSTHOG_HOST`, `SHUTTLE_BUILD_CHANNEL`, and `SHUTTLE_GIT_COMMIT`.
- Runtime `.env` loader (`env.rs`) that searches the repo root, `shuttle-app/`, and the current directory without overwriting existing process env.
- Compile-time embedding of the same keys through `build.rs` (`cargo:rustc-env`) so installed apps do not need a `.env` file.
- GitHub Environments **`production`** and **`testing`**: pushes/tags on `main` use production; manual `workflow_dispatch` can choose either (default testing).
- Resolution order documented in [docs/telemetry-events.md](docs/telemetry-events.md): process env → `.env` → baked-in values.

### Changed

- Release workflow passes telemetry secrets and `SHUTTLE_BUILD_CHANNEL` / `SHUTTLE_GIT_COMMIT` into `tauri build` per GitHub Environment.

## [0.0.9] - 2026-08-18

Privacy-first telemetry. Crash reports and usage diagnostics stay off until the user opts in.

### Added

- Sentry crash reports and PostHog usage diagnostics with Settings → Privacy toggles, a sanitizer, and typed events ([docs/telemetry-events.md](docs/telemetry-events.md)).
- Performance snapshots: 60s sample / 15 min send in the foreground; 180s sample / 30 min send in the background.
- `app_meta` / `app_settings` in `app.sqlite` for installation ID and persisted app config.
- Implementation plan at [docs/telemetry-implementation-plan.md](docs/telemetry-implementation-plan.md).

### Changed

- `catalog.sqlite` renamed to **`app.sqlite`** on startup (WAL/SHM included).

## [0.0.8] - 2026-08-18

Open-source licensing and third-party credit so Shuttle can stay community-owned without a hidden SaaS wrapper.

### Added

- Settings → **Attributions** listing open-source components and licenses.
- Release builds bundle **signal-cli** (GPL-3.0) with license texts and source metadata.
- [docs/licensing.md](docs/licensing.md) explaining AGPL intent and third-party obligations.

### Changed

- Shuttle relicensed from MIT to **AGPL-3.0**; `LICENSE`, `Cargo.toml`, and package metadata updated.

## [0.0.7] - 2026-08-18

Managed Python so connectors are not tied to whatever CPython the user has installed.

### Added

- Release bundles prepare and ship a standalone CPython runtime (`./scripts/fetch-python-runtime.sh`) for Linux, Windows, and macOS.

### Changed

- Connector sidecars spawn the bundled Python in production (no bash-only launchers); `connectors/bin/` remains for local development.

## [0.0.6] - 2026-08-18

Cross-platform packaging and Matrix, using free/open backends that do not require a paid developer membership to use messaging.

### Added

- Matrix connector with homeserver login over the standard Matrix client-server API.
- amd64 and arm64 targets for Windows, Linux, and macOS; Android documented as future-only ([docs/platforms.md](docs/platforms.md)).
- Release CI matrix (Linux amd64/arm64, macOS universal, Windows amd64/arm64) plus `.deb`, AppImage, and Windows installer production builds.
- `./scripts/build-release.sh` / `stage-release-assets.sh` for local packaging.

## [0.0.5] - 2026-08-18

Remaining product tracks from the roadmap except new networks: routing, composer, and backup.

### Added

- Routing: forwarding rules, delayed sends, and a scheduled-message queue in SQLite.
- Channel-aware composer formatting with plain-text fallback on networks that do not support markup.
- Password-protected backup export/restore commands and settings UI.

## [0.0.4] - 2026-08-17

Roadmap tracks 1–4: a desktop messaging shell instead of a browser WebView, plus organization and appearance.

### Added

- In-app context menus; account disable/mute/remove; chat mute/pin/archive/unread; hidden debug DevTools (release builds omit Inspect).
- Native desktop notifications (`notify-rust`) with app / account / chat prefs, quiet hours, and mute always winning.
- Workspaces (Personal / Work / Others + user-defined), priority groups, per-chat notes and todos, one-shot chat reminders.
- Appearance: OS light/dark with override, bundled presets, pasted tweakcn CSS, per-channel tag colours in `config.json`.
- Project docs: README, attribution notes, [docs/roadmap.md](docs/roadmap.md); `docs/core.md` and `docs/storage.md` aligned with the command/protocol surface.

### Changed

- Read receipts off by default; opening a thread still clears the local unread badge.

## [0.0.3] - 2026-08-17

History import so a newly linked account is not an empty inbox.

### Added

- History sync after login (`sync_history`) into a per-account `inbox.sqlite` rather than a single shared message store.

## [0.0.2] - 2026-08-17

Remaining channel sidecars, real WhatsApp via GOWA, and documented local storage.

### Added

- WhatsApp connector via local GOWA (QR login, chat sync, send, read receipts, WebSocket events).
- Telegram connector via local TDLib `tdjson` (phone + code, optional 2FA, own `api_id` / `api_hash`).
- Signal connector via local signal-cli JSON-RPC (phone registration and messaging).
- Messenger connector via `fbchat` (email/password, session pickle, groups).
- Instagram connector via `instagrapi` (username/password, 2FA/challenge codes, DMs).
- Email connector via IMAP IDLE/poll and SMTP STARTTLS, with common-host presets.
- OS keyring for credentials (Windows Credential Manager, macOS Keychain, Linux Secret Service) with a `0600` file fallback.
- Account wipe that stops the sidecar, drops SQLite rows, removes connector session dirs, and deletes the keyring item.
- Local-only data layout under the OS application data directory (`docs/storage.md`).
- `./connectors/build.sh` plus fetch scripts for GOWA, TDLib, and signal-cli.

### Changed

- Linux bundle target set to AppImage for this stage.

## [0.0.1] - 2026-08-17

First Shuttle: a local-first unified inbox with a Tauri 2 desktop shell, a Rust core, and channel-agnostic connector sidecars. Built against a Beeper Desktop quality bar (desktop and mobile viewports).

### Added

- Desktop app (Tauri 2 + Svelte 5) with a three-pane inbox: account sidebar, conversation list, and thread view.
- Account setup flows (QR, phone, password) with Beeper-style pairing UI.
- Unified conversations, message send/receive, mark-as-read, search, unread badges, and account filtering.
- Responsive layout with a mobile inbox/thread split and a `?setup=1` standalone setup route.
- Mock API so `npm run dev` works without Tauri system libraries.
- Rust core with SQLite persistence (accounts, contacts, conversations, messages), WAL, and foreign keys.
- Newline-delimited JSON connector protocol (handshake, auth, connect, send, mark-read, status, events).
- Sidecar process manager: spawn `{connector_id}-connector`, persist inbound/outbound messages, and rebroadcast `shuttle-event` to the UI.
- WhatsApp and Telegram sidecar scaffolding (GOWA / TDLib) as isolated processes.
- Screenshot helper (`scripts/screenshot.mjs`) and gauntlet progress page (`progress.html`).

### Known limitations

- The SQLite message database is not encrypted at rest.
- Native desktop notifications need a running OS notification daemon on Linux.
- Messenger and Instagram use unofficial private APIs.
- signal-cli is GPL-3.0 and is bundled in release builds (see [ATTRIBUTION.md](ATTRIBUTION.md)).
- Android is documented only; not implemented.

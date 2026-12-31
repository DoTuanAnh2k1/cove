# Changelog

What changes in Fedchat, newest first. The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Fedchat is based on Shuttle 0.12.0. What happened before that is in [docs/shuttle-changelog.md](docs/shuttle-changelog.md).

## [Unreleased]

## [0.1.0] - unreleased

The first release of Fedchat, based on Shuttle 0.12.0.

### Added
- Builds for macOS (Apple silicon) and Windows, with a global shortcut and starting with the system. They are not tested by hand yet.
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
- A picture sent through Instagram can always be opened again later.
- Chats muted on Telegram (one by one, or a whole kind such as all groups), WhatsApp and WorkAI are
  muted here too.
- The window could freeze for good on GNOME, although the app behind it kept running.
- Chats open on their newest message without jumping, and switching chats and opening pictures is smoother.
- The app no longer uses the processor while idle after a click.
- Vietnamese and other composed text appears in the text box while typing instead of in a popup.
- Showing the panel with the shortcut gives it the keyboard every time.
- After picking files the cursor returns to the message box.

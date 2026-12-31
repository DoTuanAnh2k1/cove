package main

import (
	"net/url"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/socket"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
)

const (
	someone     = "Facebook user"
	unsupported = "[Open Messenger to see this message]"
	oldSecure   = "End-to-end encrypted"
	oncePhoto   = "View-once photo. Open it in Messenger."
	onceVideo   = "View-once video. Open it in Messenger."
	threadPages = 4
)

// Folders whose chats the inbox does not show: message requests and spam.
var hiddenFolders = []string{"pending", "other", "spam", "restricted", "blocked"}

func key(id int64) string { return strconv.FormatInt(id, 10) }

// ------------------------------------------------------------------------------- state

// chatID turns Facebook's thread key into the id the app knows the chat by.
func (s *session) chatID(threadKey int64) int64 {
	s.lock.Lock()
	defer s.lock.Unlock()
	if id, ok := s.links[threadKey]; ok {
		return id
	}
	return threadKey
}

func (s *session) link(threadKey, id int64) {
	if threadKey == 0 || id == 0 || threadKey == id {
		return
	}
	s.lock.Lock()
	known := s.links[threadKey] == id
	s.links[threadKey] = id
	s.lock.Unlock()
	if !known {
		s.store.saveLink(threadKey, id)
	}
}

// chat returns a copy; edit is the only way to change one.
func (s *session) chat(id int64) (chat, bool) {
	s.lock.Lock()
	defer s.lock.Unlock()
	if c := s.chats[id]; c != nil {
		return *c, true
	}
	return chat{ID: id}, false
}

func (s *session) edit(id int64, change func(*chat)) chat {
	s.lock.Lock()
	c := s.chats[id]
	if c == nil {
		c = &chat{ID: id}
		s.chats[id] = c
	}
	before := *c
	change(c)
	after := *c
	s.lock.Unlock()
	if after != before || before == (chat{ID: id}) {
		s.store.saveChat(&after)
	}
	return after
}

func (s *session) person(id int64) contact {
	s.lock.Lock()
	defer s.lock.Unlock()
	return s.contacts[id]
}

func (s *session) learn(id int64, name, avatar string) (changed bool) {
	if id == 0 {
		return false
	}
	s.lock.Lock()
	old := s.contacts[id]
	c := old
	if name != "" {
		c.Name = name
	}
	if avatar != "" {
		c.Avatar = avatar
	}
	s.contacts[id] = c
	s.lock.Unlock()
	if c != old {
		s.store.saveContact(id, c)
	}
	return c.Name != old.Name || samePicture(c.Avatar) != samePicture(old.Avatar)
}

func (s *session) name(id int64) string {
	if name := s.person(id).Name; name != "" {
		return name
	}
	s.lock.Lock()
	client, asked := s.client, s.asked[id]
	s.asked[id] = true
	s.lock.Unlock()
	if !asked && client != nil && id != 0 {
		go func() {
			if tbl, err := client.ExecuteTasks(s.ctx, &socket.GetContactsFullTask{ContactID: id}); err == nil && tbl != nil {
				s.queue(s.jobs, func() { s.onTable(tbl, true) })
			}
		}()
	}
	return someone
}

func (s *session) title(c chat) string {
	if c.Title != "" {
		return c.Title
	}
	if !c.Group {
		return s.nameIn(c.ID, c.ID)
	}
	s.lock.Lock()
	var names []string
	for id := range s.members[c.ID] {
		if id != s.me {
			name := s.contacts[id].Name
			if first, _, _ := strings.Cut(name, " "); first != "" {
				names = append(names, name)
			}
		}
	}
	s.lock.Unlock()
	slices.Sort(names)
	if len(names) > 3 {
		names = append(names[:3], "and "+strconv.Itoa(len(names)-3)+" more")
	}
	if len(names) == 0 {
		return "Group chat"
	}
	return strings.Join(names, ", ")
}

func (s *session) announce(id int64, preview string) {
	c, known := s.chat(id)
	if !known {
		return
	}
	kind := "direct"
	if c.Group {
		kind = "group"
	}
	title := s.title(c)
	payload := object{
		"remote_id": key(id), "title": title, "conversation_type": kind,
		"retitle": title != someone && title != "Group chat",
	}
	if c.LastMS > 0 {
		payload["last_message_at"] = rfc3339(c.LastMS)
	}
	if preview != "" {
		payload["preview"] = preview
	}
	s.event("conversation.updated", payload)
}

// -------------------------------------------------------------------- tables from Facebook

// onTable applies one batch of changes. It runs on the jobs line only.
func (s *session) onTable(tbl *table.LSTable, history bool) {
	if tbl == nil {
		return
	}
	for _, t := range tbl.LSVerifyHybridThreadExists {
		if t.ThreadJID != 0 {
			s.link(t.ThreadKey, t.ThreadJID)
			s.edit(t.ThreadJID, func(c *chat) { c.Encrypted, c.Group = true, t.IsGroupThread })
		}
	}
	for _, t := range tbl.LSUpdateThreadAuthorityAndMappingWithOTIDFromJID {
		s.link(t.ThreadKey, t.ThreadJID)
	}

	for _, t := range tbl.LSCreateOpenToE2EEThreadLink {
		if t.OpenThreadID != 0 && t.ArmadilloThreadID != 0 && t.ShowOpenMessageHistory {
			s.link(t.OpenThreadID, t.ArmadilloThreadID)
			s.edit(t.ArmadilloThreadID, func(c *chat) { c.Encrypted, c.OpenThread = true, t.OpenThreadID })
		}
	}

	touched := map[int64]string{} // chat -> preview, for the list
	s.readContacts(tbl, touched)
	for _, t := range tbl.LSVerifyThreadExists {
		s.meet(t.ThreadKey, t.ThreadType, t.FolderName)
	}
	for _, t := range tbl.LSDeleteThenInsertThread {
		s.readThread(t, touched)
	}
	for _, t := range tbl.LSUpdateOrInsertThread {
		s.readThread(&table.LSDeleteThenInsertThread{
			LastActivityTimestampMs: t.LastActivityTimestampMs, LastReadWatermarkTimestampMs: t.LastReadWatermarkTimestampMs,
			Snippet: t.Snippet, ThreadName: t.ThreadName, ThreadPictureUrl: t.ThreadPictureUrl,
			ThreadKey: t.ThreadKey, ThreadType: t.ThreadType, FolderName: t.FolderName,
		}, touched)
	}
	for _, t := range tbl.LSMoveThreadToE2EECutoverFolder {
		s.edit(s.chatID(t.ThreadKey), func(c *chat) { c.Encrypted = true })
	}
	for _, t := range tbl.LSSyncUpdateThreadName {
		id := s.chatID(t.ThreadKey)
		if _, known := s.chat(id); known {
			s.edit(id, func(c *chat) { c.Title = t.ThreadName })
			touched[id] = ""
		}
	}
	for _, t := range tbl.LSSetThreadImageURL {
		id := s.chatID(t.ThreadKey)
		if _, known := s.chat(id); known && t.ImageURL != "" {
			s.edit(id, func(c *chat) { c.Avatar = t.ImageURL })
			touched[id] = ""
		}
	}
	s.readNicknames(tbl, touched)
	for id, preview := range touched {
		s.announce(id, preview)
		s.queue(s.files, func() { s.deliverPicture(id, false) })
	}

	for _, t := range tbl.LSDeleteThenInsertThread {
		s.readMute(t.ThreadKey, t.MuteExpireTimeMs)
	}
	for _, t := range tbl.LSUpdateOrInsertThread {
		s.readMute(t.ThreadKey, t.MuteExpireTimeMs)
	}
	for _, t := range tbl.LSUpdateThreadMuteSetting {
		s.readMute(t.ThreadKey, t.MuteExpireTimeMS)
	}

	s.readLooks(tbl)
	s.readMessages(tbl, history)
	s.readChanges(tbl, history)
}

func (s *session) readMute(threadKey, until int64) {
	id := s.chatID(threadKey)
	if _, known := s.chat(id); known {
		s.edit(id, func(c *chat) { c.MutedUntil = until })
		s.tellMute(id)
	}
}

// tellMute passes on a change made on Messenger, or a mute that ran out. A chat muted only in
// this app is left as it is.
func (s *session) tellMute(id int64) {
	c, known := s.chat(id)
	muted := c.MutedUntil < 0 || c.MutedUntil > time.Now().UnixMilli()
	if !known || muted == c.Muted {
		return
	}
	s.edit(id, func(c *chat) { c.Muted = muted })
	s.event("chat.muted", object{"remote_id": key(id), "muted": muted})
}

func (s *session) readContacts(tbl *table.LSTable, touched map[int64]string) {
	changed := map[int64]bool{}
	for _, c := range tbl.LSVerifyContactRowExists {
		if s.learn(c.ContactId, c.Name, c.ProfilePictureUrl) {
			changed[c.ContactId] = true
		}
	}
	for _, c := range tbl.LSDeleteThenInsertContact {
		if s.learn(c.Id, c.Name, c.ProfilePictureUrl) {
			changed[c.Id] = true
		}
	}
	for id := range changed {
		if c, known := s.chat(id); known && !c.Group {
			touched[id] = ""
		}
	}
	s.lock.Lock()
	defer s.lock.Unlock()
	at := func(threadKey int64) map[int64]bool {
		if id, ok := s.links[threadKey]; ok {
			threadKey = id
		}
		if s.members[threadKey] == nil {
			s.members[threadKey] = map[int64]bool{}
		}
		return s.members[threadKey]
	}
	for _, p := range tbl.LSAddParticipantIdToGroupThread {
		at(p.ThreadKey)[p.ContactId] = true
	}
	for _, p := range tbl.LSRemoveParticipantFromThread {
		delete(at(p.ThreadKey), p.ParticipantId)
	}
}

// meet decides whether a thread is one of the chats to show.
func (s *session) meet(threadKey int64, kind table.ThreadType, folder string) (int64, bool) {
	id := s.chatID(threadKey)
	group := kind == table.GROUP_THREAD || kind == table.ENCRYPTED_OVER_WA_GROUP
	hidden := !group && !kind.IsOneToOne() || slices.Contains(hiddenFolders, strings.ToLower(folder))
	s.lock.Lock()
	if hidden {
		s.hidden[id] = true
	} else {
		delete(s.hidden, id)
	}
	s.lock.Unlock()
	if hidden {
		return id, false
	}
	s.edit(id, func(c *chat) {
		c.Group = group
		// Facebook keeps the plain row of a chat that has moved to encryption, so this never unsets.
		c.Encrypted = c.Encrypted || kind.IsWhatsApp()
	})
	return id, true
}

func (s *session) readThread(t *table.LSDeleteThenInsertThread, touched map[int64]string) {
	id, shown := s.meet(t.ThreadKey, t.ThreadType, t.FolderName)
	if !shown {
		return
	}
	c := s.edit(id, func(c *chat) {
		if t.ThreadName != "" {
			c.Title = t.ThreadName
		}
		if c.Group && t.ThreadPictureUrl != "" {
			c.Avatar = t.ThreadPictureUrl
		}
		c.LastMS = max(c.LastMS, t.LastActivityTimestampMs)
	})
	touched[id] = t.Snippet
	if c.Encrypted && t.Snippet == "" {
		touched[id] = oldSecure
	}
	s.readThrough(id, t.LastReadWatermarkTimestampMs)
}

func (s *session) readThrough(id, ms int64) {
	c, known := s.chat(id)
	if !known || ms <= c.ReadMS {
		return
	}
	s.edit(id, func(c *chat) { c.ReadMS = ms })
	s.event("chat.read", object{"remote_id": key(id), "read_through": rfc3339(ms)})
}

func (s *session) readMessages(tbl *table.LSTable, history bool) {
	older, live := tbl.WrapMessages()
	for threadKey, page := range older {
		id := s.chatID(threadKey)
		slices.SortStableFunc(page.Messages, func(a, b *table.WrappedMessage) int { return int(a.TimestampMs - b.TimestampMs) })
		for _, msg := range page.Messages {
			s.readMessage(id, msg, true)
		}
		if r := page.Range; r != nil {
			if _, known := s.chat(id); known {
				s.edit(id, func(c *chat) {
					if r.MinMessageId != "" && (c.OldestMS == 0 || r.MinTimestampMs <= c.OldestMS) {
						c.OldestMS, c.OldestID, c.More = r.MinTimestampMs, r.MinMessageId, r.HasMoreBefore
					}
				})
			}
		}
		s.arrived(id)
	}
	for _, r := range tbl.LSUpdateExistingMessageRange {
		s.arrived(s.chatID(r.ThreadKey))
	}
	for _, msg := range live {
		s.readMessage(s.chatID(msg.ThreadKey), msg, history)
	}
}

// arrived wakes whoever asked for a page of this chat.
func (s *session) arrived(id int64) {
	s.lock.Lock()
	defer s.lock.Unlock()
	for _, done := range s.waiting[id] {
		close(done)
	}
	delete(s.waiting, id)
}

func (s *session) readMessage(id int64, msg *table.WrappedMessage, history bool) {
	if msg.IsAdminMessage || msg.MessageId == "" {
		return
	}
	s.lock.Lock()
	hidden, mine := s.hidden[id], s.sent[msg.OfflineThreadingId]
	if len(s.places) > 20000 {
		clear(s.places)
	}
	s.places[msg.MessageId] = id
	s.lock.Unlock()
	if hidden || mine && !history {
		return // the app already shows what was sent from here
	}
	if msg.IsUnsent {
		if !history {
			s.change(id, msg.MessageId, object{"kind": "revoked", "at": rfc3339(time.Now().UnixMilli())})
		}
		return
	}
	if _, known := s.chat(id); !known {
		s.edit(id, func(c *chat) { c.Group = msg.SenderId != id && msg.SenderId != s.me })
		s.announce(id, "")
	}
	var quote object
	if msg.ReplySourceId != "" {
		quote = object{
			"remote_id": msg.ReplySourceId, "sender_name": s.nameIn(id, msg.ReplyToUserId),
			"snippet": firstOf(msg.ReplySnippet, msg.ReplyMessageText),
		}
	}
	s.deliver(id, msg.MessageId, msg.SenderId, msg.TimestampMs, history, quote, plainParts(msg))
}

// part is one row in the app, which shows one file per message.
type part struct {
	text string
	file *mediaRef
	size int64
}

func (s *session) deliver(id int64, messageID string, sender, ms int64, history bool, quote object, parts []part) {
	fromMe := sender == s.me
	c := s.edit(id, func(c *chat) {
		c.LastMS = max(c.LastMS, ms)
		if !fromMe && !history {
			c.LastInID, c.LastInSender = messageID, sender
		}
	})
	if !history {
		s.tellMute(id)
	}
	name := "message.received"
	if fromMe {
		name = "message.sent"
	}
	for i, p := range parts {
		row := object{
			"id": messageID, "sender_id": key(sender), "sender_name": s.nameIn(id, sender), "text": p.text,
			"timestamp": rfc3339(ms), "from_me": fromMe,
		}
		if i > 0 {
			row["id"] = messageID + "#" + strconv.Itoa(i)
		} else if quote != nil {
			row["reply_to"] = quote
		}
		if f := p.file; f != nil {
			row["media_type"] = f.Kind
			if f.Filename != "" {
				row["filename"] = f.Filename
			}
			if f.Mime != "" {
				row["mime"] = f.Mime
			}
			if p.size > 0 {
				row["file_length"] = p.size
			}
			if p.text == "" {
				row["text"] = "[" + f.Kind + "]"
			}
			f.Chat, f.MS = id, ms
			s.store.saveMedia(row["id"].(string), f)
		}
		if c.Group && !fromMe {
			if path := s.pictureFile(sender); path != "" {
				row["sender_avatar_path"] = path
			}
		}
		s.event(name, object{"conversation_id": key(id), "remote_id": key(id), "history": history, "message": row})
	}
}

func (s *session) change(id int64, messageID string, change object) {
	s.event("message.changed", object{"remote_id": key(id), "message_id": messageID, "change": change})
}

func (s *session) react(id int64, target string, who int64, emoji string, ms int64, history bool) {
	s.event("reaction", object{"remote_id": key(id), "history": history, "reactions": []object{{
		"target_message_id": target, "reactor_id": key(who), "reactor_name": s.nameIn(id, who),
		"emoji": emoji, "timestamp": rfc3339(ms), "from_me": who == s.me,
	}}})
}

func (s *session) readChanges(tbl *table.LSTable, history bool) {
	now := time.Now().UnixMilli()
	for _, r := range tbl.LSUpsertReaction {
		s.react(s.chatID(r.ThreadKey), r.MessageId, r.ActorId, r.Reaction, r.TimestampMs, history)
	}
	for _, r := range tbl.LSDeleteReaction {
		s.react(s.chatID(r.ThreadKey), r.MessageId, r.ActorId, "", now, history)
	}
	for _, e := range tbl.LSEditMessage {
		s.lock.Lock()
		id, known := s.places[e.MessageID]
		s.lock.Unlock()
		if known {
			s.change(id, e.MessageID, object{"kind": "edited", "text": e.Text, "at": rfc3339(now)})
		}
	}
	if !history {
		for _, m := range tbl.LSDeleteThenInsertMessage {
			if m.IsUnsent {
				s.change(s.chatID(m.ThreadKey), m.MessageId, object{"kind": "revoked", "at": rfc3339(now)})
			}
		}
		for _, m := range tbl.LSDeleteMessage {
			s.change(s.chatID(m.ThreadKey), m.MessageId, object{"kind": "deleted_for_me"})
		}
	}
	for _, r := range tbl.LSMarkThreadRead {
		s.readThrough(s.chatID(r.ThreadKey), r.LastReadWatermarkTimestampMs)
	}
	for _, r := range tbl.LSMarkThreadReadV2 {
		s.readThrough(s.chatID(r.ThreadKey), r.LastReadWatermarkTimestampMs)
	}
}

// ------------------------------------------------------------------------ message contents

var thumbs = []string{"369239263222822", "369239343222814", "369239383222810"}

func plainParts(msg *table.WrappedMessage) []part {
	var parts []part
	seen := map[string]bool{}
	add := func(id string, kind table.AttachmentType, name, mime, address string, size int64) {
		if address == "" || seen[id] {
			return
		}
		seen[id] = true
		parts = append(parts, part{size: size, file: &mediaRef{
			Kind: fileKind(kind, mime), Filename: name, Mime: mime, URL: address, MS: msg.TimestampMs,
		}})
	}
	once := ""
	for _, a := range msg.BlobAttachments {
		if w := viewOnce(a.AttachmentType); w != "" {
			once = w
			continue
		}
		if a.PlayableUrl != "" {
			add(a.AttachmentFbid, a.AttachmentType, a.Filename, firstOf(a.PlayableUrlMimeType, a.AttachmentMimeType), a.PlayableUrl, a.Filesize)
		} else {
			add(a.AttachmentFbid, a.AttachmentType, a.Filename, a.PreviewUrlMimeType, a.PreviewUrl, a.Filesize)
		}
	}
	for _, a := range msg.Attachments {
		if w := viewOnce(a.AttachmentType); w != "" {
			once = w
			continue
		}
		if a.PlayableUrl != "" {
			add(a.AttachmentFbid, a.AttachmentType, a.Filename, firstOf(a.PlayableUrlMimeType, a.AttachmentMimeType), a.PlayableUrl, a.Filesize)
		} else {
			add(a.AttachmentFbid, a.AttachmentType, a.Filename, a.PreviewUrlMimeType, a.PreviewUrl, a.Filesize)
		}
	}
	text := msg.Text
	for _, a := range msg.Stickers {
		if slices.Contains(thumbs, a.AttachmentFbid) {
			text += "👍"
		} else if a.PlayableUrl != "" {
			add(a.AttachmentFbid, table.AttachmentTypeSticker, "", a.PlayableUrlMimeType, a.PlayableUrl, 0)
		} else {
			add(a.AttachmentFbid, table.AttachmentTypeSticker, "", a.PreviewUrlMimeType, a.PreviewUrl, 0)
		}
	}
	for _, a := range msg.XMAAttachments {
		address := a.ActionUrl
		if a.CTA != nil {
			address = firstOf(a.CTA.ActionUrl, address)
		}
		text = withLink(text, firstOf(a.TitleText, a.HeaderTitle), realAddress(address))
	}
	if once != "" {
		text = strings.TrimSpace(text + "\n" + once)
	}
	return joinText(text, parts)
}

// joinText puts the words on the first file, the way the app shows captions.
func joinText(text string, parts []part) []part {
	switch {
	case len(parts) > 0:
		parts[0].text = text
	case text != "":
		parts = []part{{text: text}}
	default:
		parts = []part{{text: unsupported}}
	}
	return parts
}

// withLink adds a shared link's title and address unless the message already contains it.
func withLink(text, title, address string) string {
	lines := []string{}
	if text != "" {
		lines = append(lines, text)
	}
	if u, err := url.Parse(address); err == nil && u.Host != "" && strings.Contains(text, u.Host) {
		return text
	}
	if title != "" && !strings.Contains(text, title) {
		lines = append(lines, title)
	}
	if strings.HasPrefix(address, "https://") || strings.HasPrefix(address, "http://") {
		lines = append(lines, address)
	}
	return strings.Join(lines, "\n")
}

// realAddress undoes Facebook's redirect page.
func realAddress(address string) string {
	u, err := url.Parse(address)
	if err == nil && u.Path == "/l.php" && strings.HasSuffix(u.Host, "facebook.com") {
		if target := u.Query().Get("u"); target != "" {
			return target
		}
	}
	return address
}

// viewOnce words what stands in for a picture or video its sender allowed to be seen only once.
// Everything shown here is stored on disk, so those stay in Messenger.
func viewOnce(kind table.AttachmentType) string {
	switch kind {
	case table.AttachmentTypeEphemeralImage:
		return oncePhoto
	case table.AttachmentTypeEphemeralVideo:
		return onceVideo
	}
	return ""
}

func fileKind(kind table.AttachmentType, mime string) string {
	switch kind {
	case table.AttachmentTypeSticker, table.AttachmentTypeSelfieSticker:
		return "sticker"
	case table.AttachmentTypeImage, table.AttachmentTypeAnimatedImage:
		if strings.HasPrefix(mime, "video/") {
			return "video"
		}
		return "image"
	case table.AttachmentTypeVideo:
		return "video"
	case table.AttachmentTypeAudio, table.AttachmentTypeSoundBite:
		return "audio"
	case table.AttachmentTypeFile:
		return "document"
	}
	return kindOf(mime)
}

func kindOf(mime string) string {
	switch major, _, _ := strings.Cut(mime, "/"); major {
	case "image", "video", "audio":
		return major
	}
	return "document"
}

func firstOf(values ...string) string {
	for _, v := range values {
		if v != "" {
			return v
		}
	}
	return ""
}

// ------------------------------------------------------------------------------ history

// firstSync runs on the jobs line right after connecting; first is what the page itself held.
func (s *session) firstSync(client *messagix.Client, first *table.LSTable) {
	s.event("history.sync.started", object{})
	s.onTable(first, true)
	go func() {
		defer s.event("history.sync.completed", object{})
		for _, group := range []int64{1, 95} {
			for range threadPages {
				_, tbl, err := client.FetchMoreThreads(s.ctx, group)
				if err != nil || tbl == nil {
					break
				}
				s.queue(s.jobs, func() { s.onTable(tbl, true) })
				if !s.pause(700 * time.Millisecond) {
					return
				}
			}
		}
	}()
}

// syncChat fetches the next older page of a chat.
func (s *session) syncChat(remote string) {
	id, err := strconv.ParseInt(remote, 10, 64)
	if err != nil {
		return
	}
	defer s.synced(id)
	one := s.turn(id)
	one.Lock()
	defer one.Unlock()
	c, _ := s.chat(id)
	if c.Encrypted {
		s.tellHistory("", id)
		if s.archive() != nil && !c.ArchiveDone {
			s.readArchive(c)
			return
		}
	}
	if s.older(c) {
		s.readPlain(c)
	}
}

// turn keeps two requests for one chat from fetching the same page.
func (s *session) turn(id int64) *sync.Mutex {
	s.lock.Lock()
	defer s.lock.Unlock()
	if s.turns[id] == nil {
		s.turns[id] = &sync.Mutex{}
	}
	return s.turns[id]
}

func (s *session) synced(id int64) {
	c, _ := s.chat(id)
	s.event("chat.synced", object{"remote_id": key(id), "conversation_id": key(id), "has_more": s.older(c)})
}

// older tells whether something before the messages fetched so far can be read.
func (s *session) older(c chat) bool {
	if c.Encrypted {
		if s.archive() != nil && !c.ArchiveDone {
			return true
		}
		s.lock.Lock()
		locked := s.historyState == historyLocked || s.historyState == ""
		s.lock.Unlock()
		// What came before encryption follows the backup; without the PIN there would be a gap.
		if locked || c.NoPlain || c.Group && c.OpenThread == 0 {
			return false
		}
	}
	return c.OldestID == "" || c.More
}

func (s *session) readPlain(c chat) {
	client, err := s.plain()
	if err != nil {
		return
	}
	thread := c.ID
	if c.OpenThread != 0 {
		thread = c.OpenThread
	}
	done := make(chan struct{})
	s.lock.Lock()
	s.waiting[c.ID] = append(s.waiting[c.ID], done)
	s.lock.Unlock()
	var task socket.Task = &socket.CreateThreadTask{ThreadFBID: thread, SyncGroup: 1}
	if c.OldestID != "" {
		task = &socket.FetchMessagesTask{
			ThreadKey: thread, ReferenceTimestampMs: c.OldestMS, ReferenceMessageId: c.OldestID,
			SyncGroup: 1, Cursor: client.GetCursor(1),
		}
	}
	tbl, err := client.ExecuteTasks(s.ctx, task)
	if err != nil {
		logf("a page of history could not be requested")
		s.arrived(c.ID)
		return
	}
	s.queue(s.jobs, func() { s.onTable(tbl, true) })
	select {
	case <-done:
	case <-time.After(15 * time.Second):
	case <-s.ctx.Done():
		return
	}
	if now, _ := s.chat(c.ID); now.Encrypted && now.OldestID == "" {
		s.edit(c.ID, func(c *chat) { c.NoPlain = true })
	}
}

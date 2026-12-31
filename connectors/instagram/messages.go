package main

import (
	"cmp"
	"context"
	"reflect"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"go.mau.fi/mautrix-meta/pkg/instameow/slidetypes"
)

const (
	someone   = "Instagram user"
	someGroup = "Group chat"

	firstChats = 40 // chats read on the first run
	gapPages   = 5  // pages read to close the gap since the last run
)

// between is the rest between two requests nobody is waiting for. Instagram watches the pace.
var between = 1500 * time.Millisecond

type node = slidetypes.Node[*slidetypes.Message]

// ---------------------------------------------------------------------- people and chats

func (s *session) chat(id string) (chat, bool) {
	s.lock.Lock()
	defer s.lock.Unlock()
	c, known := s.chats[id]
	c.ID = id
	return c, known
}

// edit changes a chat. Nicks must be replaced, never changed in place.
func (s *session) edit(id string, change func(*chat)) chat {
	s.lock.Lock()
	before, known := s.chats[id]
	c := before
	c.ID = id
	change(&c)
	s.chats[id] = c
	s.lock.Unlock()
	if !known || !reflect.DeepEqual(c, before) {
		s.store.saveChat(c)
	}
	return c
}

func (s *session) person(id int64) person {
	s.lock.Lock()
	defer s.lock.Unlock()
	return s.people[id]
}

func (s *session) know(id int64, change func(*person)) {
	if id == 0 {
		return
	}
	s.lock.Lock()
	p := s.people[id]
	before := p
	change(&p)
	s.people[id] = p
	s.lock.Unlock()
	if p != before {
		s.store.savePerson(id, p)
	}
}

func (s *session) meet(u *slidetypes.User) {
	if u == nil {
		return
	}
	s.know(u.InteropMessagingUserFBID, func(p *person) {
		if u.Username != "" || u.FullName != "" {
			p.Name, p.Username = u.FullName, u.Username
		}
		p.Avatar = firstOf(u.ProfilePicURL, p.Avatar)
	})
}

// nameIn is a person's name in one chat, where they may have a nickname.
func (s *session) nameIn(c chat, id int64) string {
	return firstOf(c.Nicks[id], s.person(id).shown(), someone)
}

func (s *session) title(c chat) string {
	if c.Group {
		return firstOf(c.Title, someGroup)
	}
	if c.Other == 0 {
		return firstOf(c.Title, someone)
	}
	return firstOf(c.Nicks[c.Other], s.person(c.Other).shown(), c.Title, someone)
}

func (s *session) picture(c chat) string {
	if c.Group {
		return c.Avatar
	}
	return s.person(c.Other).Avatar
}

func isHidden(folder string) bool { return folder == "PENDING" || folder == "SPAM" }

// learn takes over what Instagram says about a chat and its members, not its messages.
func (s *session) learn(t *slidetypes.ThreadInfo) chat {
	s.meet(t.Viewer)
	var names []string
	for _, u := range t.Users {
		if u != nil {
			s.meet(u)
			names = append(names, s.person(u.InteropMessagingUserFBID).shown())
		}
	}
	id, me := firstOf(t.ID, t.ThreadFBID), s.own()
	c := s.edit(id, func(c *chat) {
		c.Long, c.Key = firstOf(t.ThreadID, c.Long), cmp.Or(t.ThreadKey, c.Key)
		c.Group = t.IsGroup || len(t.Users) > 1
		c.Hidden = isHidden(t.SystemFolder)
		c.Title, c.Avatar = t.ThreadTitle, t.ThreadImageURL
		c.Other = 0
		if c.Group {
			c.Title = firstOf(c.Title, strings.Join(names, ", "))
		} else if len(t.Users) == 1 && t.Users[0] != nil {
			c.Other = t.Users[0].InteropMessagingUserFBID
		} else {
			c.Other = me // notes to oneself
		}
		c.Nicks = nil
		for _, n := range t.Nicknames {
			if n.Nickname != "" {
				if c.Nicks == nil {
					c.Nicks = map[int64]string{}
				}
				c.Nicks[n.EIMUID] = n.Nickname
			}
		}
		for _, r := range t.SlideReadReceipts {
			if r.ParticipantFBID == me {
				c.ReadMS = max(c.ReadMS, stamp(r.WatermarkTimestampMS.Time))
			}
		}
		c.LastMS = max(c.LastMS, stamp(t.LastActivityTimestampMS.Time))
	})
	return c
}

// stamp is a time in milliseconds, or 0 for none.
func stamp(t time.Time) int64 {
	if t.IsZero() {
		return 0
	}
	return max(t.UnixMilli(), 0)
}

// announce tells the app about a chat the first time in a run and whenever its title changed.
func (s *session) announce(id string) {
	c, known := s.chat(id)
	if !known || c.Hidden {
		return
	}
	title := s.title(c)
	s.lock.Lock()
	same := s.told[id] == title
	s.told[id] = title
	s.lock.Unlock()
	if !same {
		kind := "direct"
		if c.Group {
			kind = "group"
		}
		payload := object{
			"remote_id": id, "title": title, "conversation_type": kind,
			"retitle": title != someone && title != someGroup,
		}
		if c.LastMS > 0 {
			payload["last_message_at"] = rfc3339(c.LastMS)
		}
		s.event("conversation.updated", payload)
	}
	s.queue(s.files, func() { s.deliverPicture(id, false) })
}

// mute passes on a change made on Instagram. A chat muted only in this app is left as it is.
func (s *session) mute(id string, muted bool) {
	c, known := s.chat(id)
	if !known || c.Muted == muted {
		return
	}
	s.edit(id, func(c *chat) { c.Muted = muted })
	if !c.Hidden {
		s.event("chat.muted", object{"remote_id": id, "muted": muted})
	}
}

func (s *session) readThrough(id string, ms int64) {
	c, known := s.chat(id)
	if !known || ms <= c.ReadMS {
		return
	}
	s.edit(id, func(c *chat) { c.ReadMS = ms })
	if !c.Hidden {
		s.event("chat.read", object{"remote_id": id, "read_through": rfc3339(ms)})
	}
}

// --------------------------------------------------------------------- what was missed

func (s *session) thread(ctx context.Context, client network, id string) (*slidetypes.ThreadInfo, error) {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	resp, err := client.GetThread(ctx, slidetypes.MakeGetThreadInfoRequest(id))
	if err != nil {
		return nil, err
	}
	if resp == nil || resp.ThreadInfo.AsIGDirectThread == nil {
		return nil, errEnded
	}
	return resp.ThreadInfo.AsIGDirectThread, nil
}

// before is the page of messages that came before one.
func (s *session) before(ctx context.Context, client network, id, message string) (*slidetypes.SlideMessages, error) {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	message = messageOf(message)
	resp, err := client.PaginateMessages(ctx, &slidetypes.PaginateMessagesRequest{
		OlderThanMessageID: &message, ThreadID: id, FirstN: 20, InitialMessagePageCount: 20,
	})
	if err != nil {
		return nil, err
	}
	if resp == nil || resp.ThreadInfo.AsIGDirectThread == nil || resp.ThreadInfo.AsIGDirectThread.Messages == nil {
		return nil, errEnded
	}
	return resp.ThreadInfo.AsIGDirectThread.Messages, nil
}

// catchUp goes through the chat list and reads the chats where something happened since the last
// run. The list itself only has scraps of messages.
func (s *session) catchUp(ctx context.Context, client network, mailbox *slidetypes.Mailbox) {
	if mailbox == nil {
		return
	}
	first := s.store.note("read") == ""
	type job struct {
		id   string
		from int64
	}
	var todo []job
	seen := map[string]bool{}
	add := func(list []slidetypes.WrappedThreadInfo) (news bool) {
		for _, w := range list {
			t := w.AsIGDirectThread
			if t == nil || firstOf(t.ID, t.ThreadFBID) == "" || seen[firstOf(t.ID, t.ThreadFBID)] {
				continue
			}
			id := firstOf(t.ID, t.ThreadFBID)
			seen[id] = true
			known, _ := s.chat(id)
			c := s.learn(t)
			if t.IsMuted != nil {
				s.mute(id, *t.IsMuted)
			}
			if c.Hidden {
				continue
			}
			s.announce(id)
			if stamp(t.LastActivityTimestampMS.Time) > known.ActiveMS {
				todo, news = append(todo, job{id, known.ActiveMS}), true
			}
		}
		return
	}
	unwrap := func(edges []slidetypes.Node[slidetypes.WrappedThreadInfo]) (list []slidetypes.WrappedThreadInfo) {
		for _, e := range edges {
			list = append(list, e.Node)
		}
		return
	}
	news := add(unwrap(mailbox.ThreadsByFolder.Edges))
	add(mailbox.PinnedThreadsV2)
	if first {
		s.event("history.sync.started", object{})
		defer s.event("history.sync.completed", object{})
	}
	complete := true
	for page := mailbox.ThreadsByFolder.PageInfo; news && page.HasNextPage && page.EndCursor != "" && len(seen) < firstChats; {
		if !rest(ctx, between) {
			return
		}
		asking, done := context.WithTimeout(ctx, 30*time.Second)
		resp, err := client.PaginateMailbox(asking, slidetypes.MakePaginateMailboxRequest(s.own(), page.EndCursor, "INBOX", nil))
		done()
		if resp == nil || resp.Mailbox == nil {
			logf("more chats could not be read: %T", err)
			complete = false
			break
		}
		news = add(unwrap(resp.Mailbox.ThreadsByFolder.Edges))
		page = resp.Mailbox.ThreadsByFolder.PageInfo
	}
	for _, j := range todo {
		if !rest(ctx, between) {
			return
		}
		if !s.readChat(ctx, client, j.id, j.from, first) {
			complete = false
		}
	}
	if complete && ctx.Err() == nil {
		s.store.setNote("read", "1")
	}
}

// readChat reads the newest page of a chat, and those before it until it meets what was known.
func (s *session) readChat(ctx context.Context, client network, id string, from int64, history bool) bool {
	turn := s.turn(id)
	turn.Lock()
	defer turn.Unlock()
	t, err := s.thread(ctx, client, id)
	if err != nil {
		logf("a chat could not be read: %T", err)
		return false
	}
	s.learn(t)
	page := t.SlideMessages
	var all []node
	met := from == 0
	for n := 0; page != nil; n++ {
		all = append(all, page.Edges...)
		for _, e := range page.Edges {
			met = met || e.Node != nil && stamp(e.Node.TimestampMS.Time) <= from
		}
		if met || !page.PageInfo.HasNextPage || n >= gapPages || len(all) == 0 || all[len(all)-1].Node == nil || !rest(ctx, between) {
			break
		}
		if page, err = s.before(ctx, client, id, all[len(all)-1].Node.ID); err != nil {
			break
		}
	}
	s.wait(func() {
		s.readPage(id, all, history)
		if c, _ := s.chat(id); c.OldestID == "" && page != nil {
			s.mark(id, all, page.PageInfo.HasNextPage)
		}
		s.edit(id, func(c *chat) { c.ActiveMS = max(c.ActiveMS, stamp(t.LastActivityTimestampMS.Time)) })
	})
	return ctx.Err() == nil
}

// mark remembers how far back a chat was read. Instagram lists the newest first.
func (s *session) mark(id string, page []node, more bool) {
	oldest := ""
	for _, e := range page {
		if e.Node != nil {
			oldest = e.Node.ID
		}
	}
	s.edit(id, func(c *chat) { c.OldestID, c.More = firstOf(oldest, c.OldestID), more && oldest != "" })
}

// readPage runs on the jobs line only.
func (s *session) readPage(id string, page []node, history bool) {
	s.announce(id)
	c, _ := s.chat(id)
	for _, e := range slices.Backward(page) {
		if e.Node != nil {
			guard(func() { s.read(id, e.Node, history || stamp(e.Node.TimestampMS.Time) <= c.ReadMS) })
		}
	}
	if c.ReadMS > 0 && !c.Hidden {
		s.event("chat.read", object{"remote_id": id, "read_through": rfc3339(c.ReadMS)})
	}
}

// readOlder answers the app when it reaches the top of a chat.
func (s *session) readOlder(id string) {
	c, known := s.chat(id)
	defer func() {
		c, _ := s.chat(id)
		s.event("chat.synced", object{"remote_id": id, "conversation_id": id, "has_more": known && (c.OldestID == "" || c.More)})
	}()
	if client, err := s.connected(); err == nil && known {
		s.beside(func() { s.dress(client, id) }) // someone may have picked another theme
	}
	if !known || c.OldestID != "" && !c.More {
		return
	}
	client, err := s.connected()
	if err != nil {
		return
	}
	if c.OldestID == "" {
		s.readChat(s.ctx, client, id, 0, true)
		return
	}
	turn := s.turn(id)
	turn.Lock()
	defer turn.Unlock()
	if now, _ := s.chat(id); now.OldestID != c.OldestID {
		return // another request already read this page
	}
	page, err := s.before(s.ctx, client, id, c.OldestID)
	if err != nil {
		logf("older messages could not be read: %T", err)
		return
	}
	s.wait(func() {
		s.readPage(id, page.Edges, true)
		s.mark(id, page.Edges, page.PageInfo.HasNextPage)
	})
}

func (s *session) turn(id string) *sync.Mutex {
	s.lock.Lock()
	defer s.lock.Unlock()
	if s.turns[id] == nil {
		s.turns[id] = &sync.Mutex{}
	}
	return s.turns[id]
}

// ------------------------------------------------------------------------ live events

// onDelta runs on the jobs line only.
func (s *session) onDelta(client network, d *slidetypes.Delta) {
	id := d.ThreadIGID
	switch evt := d.Data.(type) {
	case *slidetypes.NewMessageEvent:
		s.arrived(client, id, evt.Message)
	case *slidetypes.AdminMessageEvent:
		s.arrived(client, id, evt.Message)
	case *slidetypes.CreateReactionEvent:
		s.react(id, evt.MessageID, []*slidetypes.Reaction{&evt.Reaction}, false)
	case *slidetypes.DeleteReactionEvent:
		gone := evt.Reaction
		gone.Reaction = ""
		s.react(id, evt.MessageID, []*slidetypes.Reaction{&gone}, false)
	case *slidetypes.EditMessageEvent:
		s.change(id, evt.MessageID, object{"kind": "edited", "text": evt.TextBody, "at": rfc3339(orNow(evt.SlideEditHistoryEntry.TimestampMS.Time))})
	case *slidetypes.DeleteMessageEvent:
		s.change(id, evt.MessageID, object{"kind": "revoked", "at": rfc3339(time.Now().UnixMilli())})
		s.store.drop(id, evt.MessageID)
	case *slidetypes.MarkReadEvent:
		s.readThrough(id, stamp(evt.ReadTimestampMS.Time))
	case *slidetypes.ReadReceiptEvent:
		s.seen(id, evt.ReadReceipt)
	case *slidetypes.MuteThreadEvent:
		s.mute(id, evt.IsMutedNow)
	case *slidetypes.UpdateThreadNameEvent:
		if _, known := s.chat(id); known {
			s.edit(id, func(c *chat) { c.Title = evt.ThreadName })
			s.announce(id)
		}
	case *slidetypes.UpdateThreadImageEvent:
		if _, known := s.chat(id); known {
			s.edit(id, func(c *chat) { c.Avatar = evt.ThreadImage.URI })
			s.announce(id)
		}
	case *slidetypes.UpdateThreadFolderEvent:
		c, known := s.chat(id)
		if !known {
			return
		}
		s.edit(id, func(c *chat) { c.Hidden = isHidden(evt.Folder) || evt.Folder == "OTHER" })
		if now, _ := s.chat(id); c.Hidden && !now.Hidden {
			// A request that was accepted: its messages were left out so far.
			s.beside(func() { s.readChat(s.ctx, client, id, 0, false) })
		}
	case *slidetypes.ParticipantJoinEvent:
		if t := evt.Thread.AsIGDirectThread; t != nil {
			for _, u := range t.Users {
				s.meet(u)
			}
		}
	}
}

func orNow(t time.Time) int64 {
	if ms := stamp(t); ms > 0 {
		return ms
	}
	return time.Now().UnixMilli()
}

func (s *session) arrived(client network, id string, m *slidetypes.Message) {
	if m == nil {
		return
	}
	if id = firstOf(id, m.ThreadFBID); id == "" {
		return
	}
	if m.Sender != nil {
		s.meet(&m.Sender.UserDict)
	}
	if c, known := s.chat(id); !known || c.Long == "" {
		if t, err := s.thread(s.ctx, client, id); err == nil {
			s.learn(t)
		} else {
			logf("a new chat could not be looked up: %T", err)
			s.edit(id, func(c *chat) {
				if m.SenderFBID != s.own() {
					c.Other = cmp.Or(c.Other, m.SenderFBID)
				}
			})
		}
	}
	s.edit(id, func(c *chat) { c.LastMS = max(c.LastMS, stamp(m.TimestampMS.Time)) })
	s.announce(id)
	s.read(id, m, false)
	s.edit(id, func(c *chat) {
		if c.ActiveMS > 0 { // otherwise the chat is still to be read
			c.ActiveMS = max(c.ActiveMS, stamp(m.TimestampMS.Time))
		}
	})
}

// read passes one message on. It runs on the jobs line only.
func (s *session) read(id string, m *slidetypes.Message, history bool) {
	c, _ := s.chat(id)
	mid, ms := firstOf(m.ID, m.MessageID), stamp(m.TimestampMS.Time)
	if c.Hidden || mid == "" {
		return
	}
	if ms == 0 {
		if history {
			return
		}
		ms = time.Now().UnixMilli()
	}
	expires := stamp(m.ExpirationTimestampMS.Time)
	if expires > 0 && expires <= time.Now().UnixMilli() {
		return
	}
	parts := contents(m)
	me := s.own()
	fromMe := m.SenderFBID == me
	s.lock.Lock()
	_, mine := s.mine[m.OfflineThreadingID]
	if mine = mine && fromMe && m.OfflineThreadingID != ""; mine {
		s.mine[m.OfflineThreadingID] = mid
	}
	s.lock.Unlock()
	known := s.store.message(id, mid) != nil
	if len(parts) > 0 && (mine || !known) {
		for i, p := range parts {
			s.store.saveMessage(id, stored{ID: rowID(mid, i), Sender: m.SenderFBID, MS: ms, Media: p.file, Expires: expires})
		}
	}
	if !mine && !known { // the app already shows what was sent from here
		s.deliver(c, m, mid, ms, fromMe, history, parts)
	}
	if len(m.Reactions) > 0 {
		s.react(id, mid, m.Reactions, history)
	}
}

func (s *session) deliver(c chat, m *slidetypes.Message, mid string, ms int64, fromMe, history bool, parts []part) {
	name := "message.received"
	if fromMe {
		name = "message.sent"
	}
	for i, p := range parts {
		row := object{
			"id": rowID(mid, i), "sender_id": strconv.FormatInt(m.SenderFBID, 10), "sender_name": s.nameIn(c, m.SenderFBID),
			"text": p.text, "timestamp": rfc3339(ms), "from_me": fromMe,
		}
		if i == 0 && m.RepliedToMessageID != "" {
			quote := object{"remote_id": m.RepliedToMessageID, "sender_name": someone, "snippet": snippet(m.RepliedToMessage)}
			if m.RepliedToMessage != nil {
				quote["sender_name"] = s.nameIn(c, m.RepliedToMessage.SenderFBID)
			}
			row["reply_to"] = quote
		}
		if p.file != nil {
			row["media_type"] = p.file.Kind
			if p.file.Filename != "" {
				row["filename"] = p.file.Filename
			}
			if p.text == "" {
				row["text"] = "[" + p.file.Kind + "]"
			}
		}
		if c.Group && !fromMe {
			if path := s.pictureFile(m.SenderFBID); path != "" {
				row["sender_avatar_path"] = path
			}
		}
		s.event(name, object{"conversation_id": c.ID, "remote_id": c.ID, "history": history, "message": row})
	}
}

// rowID tells the files of one message apart.
func rowID(id string, i int) string {
	if i == 0 {
		return id
	}
	return id + "#" + strconv.Itoa(i)
}

// messageOf drops the number that tells the files of one message apart.
func messageOf(id string) string {
	if at := strings.LastIndexByte(id, '#'); at > 0 {
		if _, err := strconv.Atoi(id[at+1:]); err == nil {
			return id[:at]
		}
	}
	return id
}

func (s *session) change(id, message string, change object) {
	if c, known := s.chat(id); known && !c.Hidden && message != "" {
		s.event("message.changed", object{"remote_id": id, "message_id": message, "change": change})
	}
}

// forget removes messages whose sender gave them a time to live.
func (s *session) forget() {
	for _, at := range s.store.expired(time.Now().UnixMilli()) {
		s.change(at[0], at[1], object{"kind": "deleted_for_me"})
	}
}

func (s *session) react(id, target string, list []*slidetypes.Reaction, history bool) {
	c, known := s.chat(id)
	if !known || c.Hidden || target == "" {
		return
	}
	var rows []object
	for _, r := range list {
		if r == nil || r.SenderFBID == 0 {
			continue
		}
		rows = append(rows, object{
			"target_message_id": target, "reactor_id": strconv.FormatInt(r.SenderFBID, 10), "reactor_name": s.nameIn(c, r.SenderFBID),
			"emoji": r.Reaction, "timestamp": rfc3339(orNow(r.ReactionTimestampMS.Time)), "from_me": r.SenderFBID == s.own(),
		})
	}
	if len(rows) > 0 {
		s.event("reaction", object{"remote_id": id, "history": history, "reactions": rows})
	}
}

// seen handles a read mark: the owner's from another device, or the other person's.
func (s *session) seen(id string, r slidetypes.ReadReceipt) {
	ms := stamp(r.WatermarkTimestampMS.Time)
	c, known := s.chat(id)
	if r.ParticipantFBID == s.own() {
		s.readThrough(id, ms)
		return
	}
	// In a group one reader is not everyone, so nothing is claimed there.
	if !known || c.Group || c.Hidden || ms == 0 {
		return
	}
	if m := s.store.latestFrom(id, s.own(), ms); m != nil {
		s.event("message.status", object{
			"remote_id": id, "status": "read", "message_ids": []string{messageOf(m.ID)}, "through": rfc3339(ms),
		})
	}
}

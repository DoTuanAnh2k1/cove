package main

import (
	"context"
	"strings"
	"time"

	zca "github.com/panoti/zca-go"
	"github.com/panoti/zca-go/api"
	"github.com/panoti/zca-go/model"
)

const (
	someone      = "Zalo user"
	someGroup    = "Group chat"
	groupPrefix  = "g:"
	lookUpAtOnce = 50
)

// chatKey names a chat for the app. People and groups have separate ids at Zalo that could meet.
func chatKey(kind model.ThreadType, id model.ID) string {
	if kind == model.ThreadGroup {
		return groupPrefix + string(id)
	}
	return string(id)
}

func thread(key string) (model.ID, model.ThreadType) {
	if id, ok := strings.CutPrefix(key, groupPrefix); ok {
		return model.ID(id), model.ThreadGroup
	}
	return model.ID(key), model.ThreadUser
}

func kindOfThread(group bool) model.ThreadType {
	if group {
		return model.ThreadGroup
	}
	return model.ThreadUser
}

// ---------------------------------------------------------------------- people and chats

func (s *session) chat(key string) (chat, bool) {
	s.lock.Lock()
	defer s.lock.Unlock()
	c, known := s.chats[key]
	c.ID = key
	return c, known
}

func (s *session) edit(key string, change func(*chat)) chat {
	s.lock.Lock()
	c := s.chats[key]
	c.ID = key
	before, known := c, c != chat{ID: key}
	change(&c)
	s.chats[key] = c
	s.lock.Unlock()
	if c != before || !known {
		s.store.saveChat(c)
	}
	return c
}

func (s *session) person(id model.ID) person {
	s.lock.Lock()
	defer s.lock.Unlock()
	return s.people[id]
}

func (s *session) know(id model.ID, change func(*person)) {
	if id == "" || id == "0" {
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

func (s *session) name(id model.ID) string { return firstOf(s.person(id).shown(), someone) }

func (s *session) title(c chat) string {
	id, kind := thread(c.ID)
	if kind == model.ThreadGroup {
		return firstOf(c.Title, someGroup)
	}
	s.lock.Lock()
	client := s.client
	s.lock.Unlock()
	if client != nil && id == client.SendToMeID() {
		return "My Documents"
	}
	return s.name(id)
}

func (s *session) picture(c chat) string {
	id, kind := thread(c.ID)
	if kind == model.ThreadGroup {
		return c.Avatar
	}
	return s.person(id).Avatar
}

// loadPeople reads the friends, the owner's names for them, and the groups. What fails is left as
// it was in the last run.
func (s *session) loadPeople(client *zca.Client) {
	ctx, cancel := context.WithTimeout(s.ctx, 40*time.Second)
	defer cancel()
	if friends, err := client.GetAllFriends(ctx, api.GetAllFriendsOptions{}); err == nil {
		for _, f := range friends {
			s.know(f.UserID, func(p *person) {
				p.Name, p.Avatar = firstOf(f.DisplayName, f.ZaloName, p.Name), firstOf(f.Avatar, p.Avatar)
			})
		}
	} else {
		logf("the friends could not be read: %T", err)
	}
	const pageSize = 200
	aliases, complete := map[model.ID]string{}, false
	for page := 1; page <= 50; page++ {
		list, err := client.GetAliasList(ctx, pageSize, page)
		if err != nil {
			logf("the names given to friends could not be read: %T", err)
			break
		}
		fresh := false
		for _, a := range list.Items {
			if _, seen := aliases[a.UserID]; !seen {
				aliases[a.UserID], fresh = a.Alias, true
			}
		}
		if len(list.Items) < pageSize || !fresh {
			complete = true
			break
		}
	}
	for id, alias := range aliases {
		s.know(id, func(p *person) { p.Alias = alias })
	}
	if complete {
		s.lock.Lock()
		var gone []model.ID
		for id, p := range s.people {
			if p.Alias != "" && aliases[id] == "" {
				gone = append(gone, id)
			}
		}
		s.lock.Unlock()
		for _, id := range gone {
			s.know(id, func(p *person) { p.Alias = "" })
		}
	}
	if groups, err := client.GetAllGroups(ctx); err == nil {
		var ids []model.ID
		for id := range groups.GridVerMap {
			ids = append(ids, id)
		}
		s.readGroups(ctx, client, ids)
	} else {
		logf("the groups could not be read: %T", err)
	}
	s.queue(s.jobs, func() {
		s.lock.Lock()
		keys := make([]string, 0, len(s.chats))
		for key, c := range s.chats {
			if c.LastMS > 0 {
				keys = append(keys, key)
			}
		}
		s.lock.Unlock()
		for _, key := range keys {
			s.announce(key)
		}
	})
}

func (s *session) readGroups(ctx context.Context, client *zca.Client, ids []model.ID) {
	for len(ids) > 0 {
		some := ids[:min(len(ids), lookUpAtOnce)]
		ids = ids[len(some):]
		answer, err := client.GetGroupInfo(ctx, some...)
		if err != nil {
			logf("some groups could not be read: %T", err)
			continue
		}
		for id, g := range answer.GridInfoMap {
			s.edit(chatKey(model.ThreadGroup, id), func(c *chat) {
				c.Title, c.Avatar = firstOf(g.Name, c.Title), firstOf(g.FullAvt, g.Avt, c.Avatar)
			})
			for _, m := range g.CurrentMems {
				s.know(m.ID, func(p *person) {
					p.Name, p.Avatar = firstOf(p.Name, m.DName, m.ZaloName), firstOf(p.Avatar, m.Avatar)
				})
			}
		}
	}
}

// learn looks up people and groups that are not known yet, each once per run.
func (s *session) learn(client *zca.Client, messages []*model.Message) {
	var people, groups []model.ID
	s.lock.Lock()
	want := func(list *[]model.ID, id model.ID, known bool) {
		if id != "" && id != "0" && !known && !s.asked[id] {
			s.asked[id] = true
			*list = append(*list, id)
		}
	}
	for _, m := range messages {
		sender := s.people[m.Data.UIDFrom]
		want(&people, m.Data.UIDFrom, m.IsSelf || sender.Name != "" && sender.Avatar != "")
		if m.Type == model.ThreadGroup {
			want(&groups, m.ThreadID, s.chats[chatKey(m.Type, m.ThreadID)].Title != "")
		} else {
			other := s.people[m.ThreadID]
			want(&people, m.ThreadID, other.Name != "" && other.Avatar != "")
		}
	}
	s.lock.Unlock()
	ctx, cancel := context.WithTimeout(s.ctx, 15*time.Second)
	defer cancel()
	if len(groups) > 0 {
		s.readGroups(ctx, client, groups)
	}
	for len(people) > 0 {
		some := people[:min(len(people), lookUpAtOnce)]
		people = people[len(some):]
		found, err := client.GetMiniProfiles(ctx, some, 0)
		if err != nil {
			logf("some people could not be looked up: %T", err)
			return
		}
		for id, p := range found {
			s.know(model.ID(strings.TrimSuffix(string(id), "_0")), func(at *person) {
				at.Name, at.Avatar = firstOf(at.Name, p.ZaloName), firstOf(p.Avatar, at.Avatar)
			})
		}
	}
}

// announce tells the app about a chat the first time in a run and whenever its title changed.
func (s *session) announce(key string) {
	c, known := s.chat(key)
	if !known {
		return
	}
	title := s.title(c)
	s.lock.Lock()
	same := s.told[key] == title
	s.told[key] = title
	s.lock.Unlock()
	if same {
		return
	}
	kind := "direct"
	if _, t := thread(key); t == model.ThreadGroup {
		kind = "group"
	}
	payload := object{
		"remote_id": key, "title": title, "conversation_type": kind,
		"retitle": title != someone && title != someGroup,
	}
	if c.LastMS > 0 {
		payload["last_message_at"] = rfc3339(c.LastMS)
	}
	s.event("conversation.updated", payload)
	s.queue(s.files, func() { s.deliverPicture(key, false) })
}

// ------------------------------------------------------------------------ live events

// onEvent runs on the jobs line only.
func (s *session) onEvent(ctx context.Context, client *zca.Client, raw zca.Event) {
	switch evt := raw.(type) {
	case *model.Connected:
		s.up(ctx, client)
	case *model.Disconnected:
		s.lock.Lock()
		s.ready = reopened(s.ready)
		s.lock.Unlock()
	case *model.Message:
		if evt.IsSelf {
			s.lock.Lock()
			wait := s.sending > 0
			if wait {
				// It may be the echo of what is being sent, whose id is not known yet.
				s.held = append(s.held, func() { s.read(client, evt, false) })
			}
			s.lock.Unlock()
			if wait {
				return
			}
		}
		s.readAll(client, []*model.Message{evt}, false)
	case *model.OldMessages:
		// On the first run these are history; later they are what was missed while away.
		first := s.store.note(lastNote(evt.Type)) == ""
		s.readAll(client, evt.Messages, first)
		if first && len(evt.Messages) == 0 {
			s.store.setNote(lastNote(evt.Type), "1")
		}
	case *model.Undo:
		s.recall(chatKey(kindOfThread(evt.IsGroup), evt.ThreadID), evt)
	case *model.Reaction:
		s.react(evt, false)
	case *model.OldReactions:
		for _, r := range evt.Reactions {
			s.react(r, true)
		}
		if evt.LastActionID != "" && evt.LastActionID != "0" {
			known := s.store.note(reactionNote(evt.IsGroup))
			s.store.setNote(reactionNote(evt.IsGroup), string(evt.LastActionID))
			if evt.More && known != string(evt.LastActionID) {
				_ = client.RequestOldReactions(ctx, kindOfThread(evt.IsGroup), evt.LastActionID)
			}
		}
	case *model.SeenMessages:
		for _, m := range evt.Messages {
			// In a group one reader is not everyone, so nothing is claimed there.
			if m.Type == model.ThreadUser {
				s.reached(chatKey(m.Type, m.ThreadID), "read", m.Data.MsgID, m.Data.RealMsgID)
			}
		}
	case *model.DeliveredMessages:
		for _, m := range evt.Messages {
			if m.Type == model.ThreadUser {
				s.reached(chatKey(m.Type, m.ThreadID), "delivered", m.Data.MsgID, m.Data.RealMsgID)
			}
		}
	case *model.ReadElsewhere:
		for _, seen := range evt.Chats {
			s.readUpTo(seen)
		}
	case *model.MuteChanged:
		s.mute(chatKey(evt.Type, evt.ThreadID), evt.Muted)
	case *model.GroupEvent:
		key := chatKey(model.ThreadGroup, evt.ThreadID)
		if evt.Type == model.GroupUpdate || evt.Type == model.GroupUpdateAvatar {
			s.edit(key, func(c *chat) {
				c.Title, c.Avatar = firstOf(evt.Data.GroupName, c.Title), firstOf(evt.Data.FullAvt, evt.Data.Avt, c.Avatar)
			})
			if c, _ := s.chat(key); c.LastMS > 0 {
				s.announce(key)
				s.queue(s.files, func() { s.deliverPicture(key, false) })
			}
		}
	}
}

func (s *session) readAll(client *zca.Client, messages []*model.Message, history bool) {
	s.learn(client, messages)
	for _, m := range messages {
		guard(func() { s.read(client, m, history) })
	}
}

func (s *session) read(client *zca.Client, m *model.Message, history bool) {
	d := &m.Data
	if m.ThreadID == "" || m.ThreadID == "0" || d.MsgID == "" && d.CliMsgID == "" {
		return
	}
	key, me := chatKey(m.Type, m.ThreadID), client.GetOwnID()
	defer s.noteLast(m, history)
	if known := s.store.find(key, d.MsgID, d.CliMsgID, d.UIDFrom); known != nil {
		if known.Quote.MsgID == "" && d.MsgID != "" {
			s.store.learnID(key, known, d.MsgID)
		}
		return
	}
	text, file, size, ok := contents(d.MsgType, d.Content)
	if !ok {
		return
	}
	ms := d.TS.Time().UnixMilli()
	if d.TS.Time().IsZero() {
		if history {
			return
		}
		ms = time.Now().UnixMilli()
	}
	id := string(d.MsgID)
	if id == "" || id == "0" {
		id = "c" + string(d.CliMsgID)
	}
	kept := stored{ID: id, Quote: *model.NewQuote(m), MS: ms, Media: file}
	if d.TTL > 0 {
		// A message its sender lets disappear does so here too.
		if kept.Expires = ms + int64(d.TTL); kept.Expires <= time.Now().UnixMilli() {
			return
		}
	}
	s.store.saveMessage(key, kept)
	s.lock.Lock()
	mine := s.sent[d.MsgID]
	delete(s.sent, d.MsgID)
	s.lock.Unlock()
	if !m.IsSelf {
		s.know(d.UIDFrom, func(p *person) { p.Name = firstOf(p.Name, d.DName) })
	}
	s.edit(key, func(c *chat) { c.LastMS = max(c.LastMS, ms) })
	s.announce(key)
	if mine {
		return // the app already shows what was sent from here
	}

	row := object{
		"id": id, "sender_id": string(d.UIDFrom), "sender_name": s.name(d.UIDFrom), "text": text,
		"timestamp": rfc3339(ms), "from_me": m.IsSelf,
	}
	if q := d.Quote; q != nil && (q.GlobalMsgID != "" || q.CliMsgID != "") {
		owner := q.OwnerID
		if owner == "0" {
			owner = me
		}
		target := string(q.GlobalMsgID)
		if m := s.store.find(key, q.GlobalMsgID, q.CliMsgID, owner); m != nil {
			target = m.ID
		}
		row["reply_to"] = object{
			"remote_id": target, "sender_name": firstOf(s.person(owner).shown(), q.FromD, someone), "snippet": q.Msg,
		}
	}
	if file != nil {
		row["media_type"] = file.Kind
		if file.Filename != "" {
			row["filename"] = file.Filename
		}
		if size > 0 {
			row["file_length"] = size
		}
		if text == "" {
			row["text"] = "[" + file.Kind + "]"
		}
	}
	if m.Type == model.ThreadGroup && !m.IsSelf {
		if path := s.pictureFile(d.UIDFrom); path != "" {
			row["sender_avatar_path"] = path
		}
	}
	name := "message.received"
	if m.IsSelf {
		name = "message.sent"
	}
	s.event(name, object{"conversation_id": key, "remote_id": key, "history": history, "message": row})
}

// noteLast remembers where to ask for missed messages next time. Zalo's ids grow with time.
func (s *session) noteLast(m *model.Message, _ bool) {
	id, note := string(m.Data.MsgID), lastNote(m.Type)
	if last := s.store.note(note); id != "" && (len(id) > len(last) || len(id) == len(last) && id > last) {
		s.store.setNote(note, id)
	}
}

// letGo ends a send: what was held back meanwhile is read now that the sent ids are known.
func (s *session) letGo(ids ...model.ID) {
	s.lock.Lock()
	for _, id := range ids {
		if id != "" {
			s.sent[id] = true
		}
	}
	s.sending--
	var held []func()
	if s.sending == 0 {
		held, s.held = s.held, nil
	}
	s.lock.Unlock()
	if len(held) > 0 {
		s.queue(s.jobs, func() {
			for _, read := range held {
				guard(read)
			}
		})
	}
}

func (s *session) recall(key string, evt *model.Undo) {
	target := string(evt.Target.GlobalMsgID)
	if m := s.store.find(key, evt.Target.GlobalMsgID, evt.Target.CliMsgID, ""); m != nil {
		target = m.ID
		s.store.exec(`DELETE FROM messages WHERE chat=? AND id=?`, key, m.ID)
	}
	at := evt.Data.TS.Time()
	if at.IsZero() {
		at = time.Now()
	}
	if target != "" {
		s.change(key, target, object{"kind": "revoked", "at": rfc3339(at.UnixMilli())})
	}
}

func (s *session) change(key, id string, change object) {
	s.event("message.changed", object{"remote_id": key, "message_id": id, "change": change})
}

// forget removes messages whose sender gave them a time to live.
func (s *session) forget() {
	for _, at := range s.store.expired(time.Now().UnixMilli()) {
		s.change(at[0], at[1], object{"kind": "deleted_for_me"})
	}
}

func (s *session) react(r *model.Reaction, history bool) {
	key := chatKey(kindOfThread(r.IsGroup), r.ThreadID)
	at := r.Data.TS.Time()
	if at.IsZero() {
		at = time.Now()
	}
	if !r.IsSelf {
		s.know(r.Data.UIDFrom, func(p *person) { p.Name = firstOf(p.Name, r.Data.DName) })
	}
	var rows []object
	for _, to := range r.Data.Content.RMsg {
		target := string(to.GMsgID)
		if m := s.store.find(key, to.GMsgID, to.CMsgID, ""); m != nil {
			target = m.ID
		}
		if target == "" || target == "0" {
			continue
		}
		rows = append(rows, object{
			"target_message_id": target, "reactor_id": string(r.Data.UIDFrom), "reactor_name": s.name(r.Data.UIDFrom),
			"emoji": emoji(r.Data.Content.RIcon), "timestamp": rfc3339(at.UnixMilli()), "from_me": r.IsSelf,
		})
	}
	if len(rows) > 0 {
		s.event("reaction", object{"remote_id": key, "history": history, "reactions": rows})
	}
}

// reached passes on that the other person got or read what was sent, and everything before it.
func (s *session) reached(key, status string, ids ...model.ID) {
	for _, id := range ids {
		if m := s.store.find(key, id, "", ""); m != nil {
			s.event("message.status", object{"remote_id": key, "status": status, "message_ids": []string{m.ID}, "through": rfc3339(m.MS)})
			return
		}
	}
}

func (s *session) readUpTo(seen model.LastSeen) {
	key := chatKey(seen.Type, seen.ThreadID)
	m := s.store.find(key, seen.MsgID, seen.CliMsgID, "")
	if c, known := s.chat(key); m == nil || !known || m.MS <= c.ReadMS {
		return
	}
	s.edit(key, func(c *chat) { c.ReadMS = m.MS })
	s.event("chat.read", object{"remote_id": key, "read_through": rfc3339(m.MS)})
}

// mute passes on a change made on Zalo. A chat muted only in this app is left as it is.
func (s *session) mute(key string, muted bool) {
	c, known := s.chat(key)
	if !known || c.Muted == muted {
		return
	}
	s.edit(key, func(c *chat) { c.Muted = muted })
	s.event("chat.muted", object{"remote_id": key, "muted": muted})
}

// readMarks asks how far each chat was read elsewhere and which ones are silent.
func (s *session) readMarks(ctx context.Context, client *zca.Client) {
	var users, groups []model.ID
	s.lock.Lock()
	for key, c := range s.chats {
		if c.LastMS == 0 || c.LastMS <= c.ReadMS {
			continue
		}
		if id, kind := thread(key); kind == model.ThreadGroup {
			groups = append(groups, id)
		} else {
			users = append(users, id)
		}
	}
	s.lock.Unlock()
	seen, err := client.GetLastSeen(ctx, users, groups)
	if err != nil {
		logf("what was read elsewhere could not be asked: %T", err)
	}
	mutes, muteErr := client.GetMute(ctx)
	s.queue(s.jobs, func() {
		for _, at := range seen {
			s.readUpTo(at)
		}
		if muteErr != nil {
			return
		}
		silent := map[string]bool{}
		for kind, list := range map[model.ThreadType][]api.MuteEntry{model.ThreadUser: mutes.ChatEntries, model.ThreadGroup: mutes.GroupChatEntries} {
			for _, m := range list {
				if until := m.Until(); until.IsZero() || until.After(time.Now()) {
					silent[chatKey(kind, m.ID)] = true
				}
			}
		}
		s.lock.Lock()
		keys := make([]string, 0, len(s.chats))
		for key, c := range s.chats {
			if c.LastMS > 0 {
				keys = append(keys, key)
			}
		}
		s.lock.Unlock()
		for _, key := range keys {
			s.mute(key, silent[key])
		}
	})
}

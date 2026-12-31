package main

import (
	"encoding/json"
	"fmt"
	"slices"

	"go.mau.fi/mautrix-meta/pkg/messagix/table"
)

const cutoverFolder = "e2ee_cutover"

// look is a theme of Messenger, reduced to what the app draws.
type look struct {
	catalogLook
	Color    int64
	Gradient map[int64]map[int64]int64 `json:",omitempty"` // kind -> place -> color
	Picture  string                    `json:",omitempty"`
}

type nickKey struct{ thread, person int64 }

// threadsOf lists the thread keys a chat is known by; the caller holds the lock.
func (s *session) threadsOf(id int64) []int64 {
	keys := []int64{id}
	for thread, chat := range s.links {
		if chat == id {
			keys = append(keys, thread)
		}
	}
	return keys
}

// nickname is what a person is called in one chat, or "".
func (s *session) nickname(chat, person int64) string {
	s.lock.Lock()
	defer s.lock.Unlock()
	if len(s.nicks) == 0 {
		return ""
	}
	for _, thread := range s.threadsOf(chat) {
		if nick := s.nicks[nickKey{thread, person}]; nick != "" {
			return nick
		}
	}
	return ""
}

func (s *session) nameIn(chat, person int64) string {
	return firstOf(s.nickname(chat, person), s.name(person))
}

func (s *session) readNicknames(tbl *table.LSTable, touched map[int64]string) {
	for _, p := range tbl.LSAddParticipantIdToGroupThread {
		at := nickKey{p.ThreadKey, p.ContactId}
		s.lock.Lock()
		same := s.nicks[at] == p.Nickname
		if p.Nickname == "" {
			delete(s.nicks, at)
		} else {
			s.nicks[at] = p.Nickname
		}
		s.lock.Unlock()
		if same {
			continue
		}
		s.store.saveNickname(at, p.Nickname)
		id := s.chatID(p.ThreadKey)
		c, known := s.chat(id)
		if known && !c.Group && p.ContactId != s.me {
			if _, listed := touched[id]; !listed {
				touched[id] = ""
			}
		}
		if name := s.nameIn(id, p.ContactId); name != someone {
			s.event("sender.renamed", object{"remote_id": key(id), "sender_id": key(p.ContactId), "name": name})
		}
	}
}

// readLooks follows the colours and background of each chat.
func (s *session) readLooks(tbl *table.LSTable) {
	changed := map[int64]bool{}
	alter := func(theme int64, change func(*look)) {
		if theme == 0 {
			return
		}
		s.lock.Lock()
		l := s.looks[theme]
		if l.Asked { // already known better than the tables tell
			s.lock.Unlock()
			return
		}
		change(&l)
		s.looks[theme] = l
		s.lock.Unlock()
		changed[theme] = true
	}
	for _, t := range tbl.LSUpsertTheme {
		alter(t.Fbid, func(l *look) { l.Color, l.Picture = t.FallbackColor, t.BackgroundUrl })
	}
	for _, g := range tbl.LSUpsertGradientColor {
		alter(g.ThemeFbid, func(l *look) {
			if l.Gradient == nil {
				l.Gradient = map[int64]map[int64]int64{}
			}
			if l.Gradient[g.Type] == nil {
				l.Gradient[g.Type] = map[int64]int64{}
			}
			l.Gradient[g.Type][g.GradientIndex] = g.Color
		})
	}
	for theme := range changed {
		s.lock.Lock()
		data, _ := json.Marshal(s.looks[theme])
		s.lock.Unlock()
		s.store.saveLook(theme, string(data))
	}

	tell := map[int64]bool{}
	wear := func(threadKey, theme, color int64, folder string) {
		id := s.chatID(threadKey)
		c, known := s.chat(id)
		// The plain chat an encrypted one replaced keeps its old row, which knows nothing of the
		// theme shown today. For two people both rows even lead to the same chat.
		if !known || c.Encrypted && (threadKey == id || threadKey == c.OpenThread || folder == cutoverFolder) {
			return
		}
		s.edit(id, func(c *chat) { c.Theme, c.Color = theme, color })
		tell[id] = true
	}
	for _, t := range tbl.LSDeleteThenInsertThread {
		wear(t.ThreadKey, t.ThemeFbid, t.OutgoingBubbleColor, t.FolderName)
	}
	for _, t := range tbl.LSUpdateOrInsertThread {
		if t.ThemeFbid != 0 { // this row leaves out what did not change
			wear(t.ThreadKey, t.ThemeFbid, 0, t.FolderName)
		}
	}
	for _, t := range tbl.LSUpdateThreadTheme {
		// Someone picked another theme just now. An encrypted chat goes by its person here.
		id := s.chatID(t.ThreadKey)
		if _, known := s.chat(id); known {
			s.edit(id, func(c *chat) { c.Theme, c.Color = t.Unknown1, 0 })
			tell[id] = true
		}
	}
	s.lock.Lock()
	for id, c := range s.chats {
		if changed[c.Theme] {
			tell[id] = true
		}
	}
	s.lock.Unlock()
	for id := range tell {
		s.queue(s.files, func() { s.tellLook(id) })
	}
}

func hexColor(argb int64) string {
	if argb == 0 {
		return ""
	}
	return fmt.Sprintf("#%06x", argb&0xffffff)
}

// ends returns the first and last colour of a theme's bubbles.
func (l look) ends() (first, last int64) {
	if len(l.Gradient) == 0 {
		return
	}
	kinds := make([]int64, 0, len(l.Gradient))
	for kind := range l.Gradient {
		kinds = append(kinds, kind)
	}
	row := l.Gradient[slices.Min(kinds)]
	places := make([]int64, 0, len(row))
	for place := range row {
		places = append(places, place)
	}
	return row[slices.Min(places)], row[slices.Max(places)]
}

// tellLook runs on a files line, since a background has to be downloaded first.
func (s *session) tellLook(id int64) {
	turn := s.turn(-id) // chats take turns with themselves only
	turn.Lock()
	defer turn.Unlock()
	c, known := s.chat(id)
	if !known {
		return
	}
	l := s.describe(c.Theme)
	first, last := l.ends()
	color := hexColor(firstColor(c.Color, first, l.Color))
	end := firstOf(hexColor(last), color)
	if l.Asked {
		color, end = "", ""
		if n := len(l.Bubbles); n > 0 {
			color, end = l.Bubbles[0], l.Bubbles[n-1]
		}
	}
	name := key(c.Theme)
	if l.Asked {
		name += "-dark" // the tables describe the light side
	}
	picture := s.background(name, l.Picture)
	if picture == "" && l.Asked && l.Picture != "" {
		// Addresses run out after a few days: ask for a new one, for the next time as well.
		s.lock.Lock()
		delete(s.looks, c.Theme)
		s.lock.Unlock()
		picture = s.background(name, s.describe(c.Theme).Picture)
	}
	var theme any
	told := ""
	if picture != "" || color != "" && !(isDefault(color) && isDefault(end)) {
		theme = object{"color": color, "end": end, "picture": picture, "backdrop": l.Backdrop, "incoming": l.Incoming, "incoming_text": l.IncomingText}
		data, _ := json.Marshal(theme)
		told = string(data)
	}
	if told != c.Look {
		s.edit(id, func(c *chat) { c.Look = told })
		s.event("chat.theme", object{"remote_id": key(id), "theme": theme})
	}
}

// Messenger's own blue is what the app already uses for the network.
func isDefault(color string) bool {
	return color == "#0084ff" || color == "#0a7cff" || color == "#0099ff"
}

func firstColor(colors ...int64) int64 {
	for _, c := range colors {
		if c != 0 {
			return c
		}
	}
	return 0
}

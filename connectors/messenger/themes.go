package main

import (
	"context"
	"encoding/json"
	"errors"
	"slices"
	"strconv"
	"strings"
	"time"

	"go.mau.fi/mautrix-meta/pkg/messagix/graphql"
	"go.mau.fi/mautrix-meta/pkg/messagix/socket"
)

// The question messenger.com asks about one theme. The tables only describe the themes everyone
// has, so newer ones, and those people make themselves, have to be asked for. Facebook changes
// these numbers now and then, and themes stop arriving until the new one is put here.
const themeQuery = "MWPThreadThemeProviderQuery"

func init() {
	graphql.GraphQLDocs[themeQuery] = graphql.GraphQLDoc{DocID: "27838938182397954", FriendlyName: themeQuery}
}

// catalogLook is what that question answers.
type catalogLook struct {
	Asked        bool     `json:",omitempty"`
	Bubbles      []string `json:",omitempty"` // own bubbles, first colour to last
	Backdrop     []string `json:",omitempty"`
	Incoming     []string `json:",omitempty"`
	IncomingText string   `json:",omitempty"`
}

type themeVariant struct {
	Mode     string   `json:"app_color_mode"`
	Fallback string   `json:"fallback_color"`
	Gradient []string `json:"gradient_colors"`
	Asset    *struct {
		Image struct {
			URI string `json:"uri"`
		} `json:"image"`
	} `json:"background_asset"`
	Backdrop     []string `json:"background_gradient_colors"`
	Incoming     []string `json:"inbound_message_gradient_colors"`
	IncomingText string   `json:"inbound_message_text_color"`
}

// hexColors turns AARRGGBB into #rrggbb and leaves out what is not a colour.
func hexColors(values ...string) (colors []string) {
	for _, v := range values {
		v = strings.TrimPrefix(v, "#")
		if len(v) == 8 {
			v = v[2:]
		}
		if _, err := strconv.ParseUint(v, 16, 32); err == nil && len(v) == 6 {
			colors = append(colors, "#"+strings.ToLower(v))
		}
	}
	return
}

func readTheme(body []byte) (l look, err error) {
	var answer struct {
		Data struct {
			Theme *struct {
				themeVariant
				Others []themeVariant `json:"alternative_themes"`
			} `json:"messenger_thread_theme"`
		} `json:"data"`
	}
	if err = json.Unmarshal(body, &answer); err != nil {
		return l, errors.New("the answer is not JSON")
	}
	if answer.Data.Theme == nil {
		return l, errors.New("the answer holds no theme")
	}
	plain := answer.Data.Theme.themeVariant
	v := plain
	// The app is dark, so the theme's dark side is the one that fits.
	if i := slices.IndexFunc(answer.Data.Theme.Others, func(o themeVariant) bool { return o.Mode == "DARK" }); i >= 0 {
		v = answer.Data.Theme.Others[i]
	}
	l.Asked = true
	for _, colors := range [][]string{v.Gradient, {v.Fallback}, plain.Gradient, {plain.Fallback}} {
		if l.Bubbles = hexColors(colors...); len(l.Bubbles) > 0 {
			break
		}
	}
	l.Backdrop, l.Incoming = hexColors(v.Backdrop...), hexColors(v.Incoming...)
	if text := hexColors(v.IncomingText); len(text) > 0 {
		l.IncomingText = text[0]
	}
	for _, side := range []themeVariant{v, plain} {
		if l.Picture == "" && side.Asset != nil {
			l.Picture = side.Asset.Image.URI
		}
	}
	return l, nil
}

var errOffline = errors.New(notConnected)

// askTheme is replaced in tests.
var askTheme = func(s *session, theme int64) ([]byte, error) {
	s.lock.Lock()
	client := s.client
	s.lock.Unlock()
	if client == nil {
		return nil, errOffline
	}
	ctx, stop := context.WithTimeout(s.ctx, 20*time.Second)
	defer stop()
	_, body, err := client.GetHTTP().MakeGraphQLRequest(ctx, themeQuery, map[string]string{"id": key(theme)})
	return body, err
}

// describe returns a theme, asking Facebook the first time. What the tables said stands in when
// there is no answer, and the next run asks again.
func (s *session) describe(theme int64) look {
	s.lock.Lock()
	l, failed := s.looks[theme], s.undescribed[theme]
	s.lock.Unlock()
	if theme == 0 || l.Asked || failed {
		return l
	}
	body, err := askTheme(s, theme)
	if err == nil {
		var found look
		if found, err = readTheme(body); err == nil {
			s.lock.Lock()
			s.looks[theme] = found
			s.lock.Unlock()
			data, _ := json.Marshal(found)
			s.store.saveLook(theme, string(data))
			return found
		}
	}
	if err != errOffline {
		s.lock.Lock()
		s.undescribed[theme] = true
		s.lock.Unlock()
		logf("a chat theme could not be read: %.120v", err)
	}
	return l
}

// How many of the newest encrypted chats are asked for their theme after signing in.
const themedChats = 40

// refreshLooks brings the themes up to date once per run. Rows of plain chats arrive by
// themselves; the row of an encrypted chat has to be asked for, as messenger.com does when one
// is opened.
func (s *session) refreshLooks() {
	s.lock.Lock()
	var chats []chat
	for id, c := range s.chats {
		if !s.hidden[id] {
			chats = append(chats, *c)
		}
	}
	threads := map[int64]int64{} // chat -> its encrypted thread
	for thread, id := range s.links {
		if c := s.chats[id]; c != nil && c.Encrypted && thread != c.OpenThread {
			threads[id] = thread
		}
	}
	s.lock.Unlock()
	slices.SortFunc(chats, func(a, b chat) int { return int(b.LastMS/1000 - a.LastMS/1000) })
	asked, answered := 0, 0
	for _, c := range chats {
		if c.Theme != 0 {
			s.queue(s.files, func() { s.tellLook(c.ID) })
		}
		thread := threads[c.ID]
		if thread == 0 || asked == themedChats {
			continue
		}
		asked++
		client, err := s.plain()
		if err != nil {
			return
		}
		tbl, err := client.ExecuteTasks(s.ctx, &socket.CreateThreadTask{ThreadFBID: thread, SyncGroup: 95})
		if err == nil && tbl != nil {
			answered++
			s.queue(s.jobs, func() { s.onTable(tbl, false) })
		}
		if !s.pause(700 * time.Millisecond) {
			return
		}
	}
	s.lock.Lock()
	themed := 0
	for _, c := range s.chats {
		if c.Theme != 0 {
			themed++
		}
	}
	s.lock.Unlock()
	logf("themes: %d encrypted chats asked, %d answered, %d chats have a theme", asked, answered, themed)
}

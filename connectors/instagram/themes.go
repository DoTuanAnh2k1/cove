package main

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"time"

	"go.mau.fi/mautrix-meta/pkg/instameow/slidetypes"
)

const (
	themedChats  = 25              // how many of the newest chats are asked for their theme after signing in
	themeKeeps   = 5 * time.Minute // a chat opened again within this time is not asked again
	betweenLooks = 2 * time.Second
)

// themeSide is a theme in light or dark. The library asks for chats without it.
type themeSide struct {
	Mode         string   `json:"app_color_mode"`
	Fallback     string   `json:"fallback_color"`
	Gradient     []string `json:"gradient_colors"`
	Backdrop     string   `json:"thread_background_color"`
	Incoming     string   `json:"incoming_message_bubble_color"`
	IncomingText string   `json:"inbound_message_text_color"`
	Asset        *struct {
		Large string `json:"url_1024"`
		Small string `json:"url_480"`
	} `json:"thread_background_asset"`
}

type chatTheme struct {
	themeSide
	Others []themeSide `json:"alternative_themes"`
}

// themeOf is replaced in tests.
var themeOf = func(ctx context.Context, client network, id string) (*chatTheme, error) {
	web, ok := client.(website)
	if !ok {
		return nil, errors.New("not the website")
	}
	req := slidetypes.MakeGetThreadInfoRequest(id)
	req.EnableOffMsysChatThemesQE, req.InitialMessagePageCount = true, 1
	_, body, err := web.GetHTTP().MakeGraphQLRequest(ctx, "IGDThreadDetailQuery", req)
	if err != nil {
		return nil, err
	}
	return readTheme(body)
}

// readTheme returns nil for a chat that looks the usual way.
func readTheme(body []byte) (*chatTheme, error) {
	var answer struct {
		Data struct {
			Thread *struct {
				Chat *struct {
					Theme *chatTheme `json:"theme_data"`
				} `json:"as_ig_direct_thread"`
			} `json:"get_slide_thread_nullable"`
		} `json:"data"`
	}
	if json.Unmarshal(body, &answer) != nil {
		return nil, errors.New("the answer is not JSON")
	}
	if answer.Data.Thread == nil || answer.Data.Thread.Chat == nil {
		return nil, errors.New("the answer holds no chat")
	}
	return answer.Data.Thread.Chat.Theme, nil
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

// dress reads the theme of one chat and tells the app when it changed.
func (s *session) dress(client network, id string) {
	turn := s.turn("theme " + id)
	turn.Lock()
	defer turn.Unlock()
	s.lock.Lock()
	recent := time.Since(s.dressed[id]) < themeKeeps
	s.lock.Unlock()
	if c, known := s.chat(id); recent || !known || c.Hidden {
		return
	}
	ctx, cancel := context.WithTimeout(s.ctx, 30*time.Second)
	defer cancel()
	t, err := themeOf(ctx, client, id)
	if err != nil {
		logf("a chat theme could not be read: %T", err)
		return
	}
	s.lock.Lock()
	s.dressed[id] = time.Now()
	s.lock.Unlock()
	var theme any
	told := ""
	if t != nil {
		if look := s.look(t); look != nil {
			theme = look
			data, _ := json.Marshal(look)
			told = string(data)
		}
	}
	if c, _ := s.chat(id); c.Look != told {
		s.edit(id, func(c *chat) { c.Look = told })
		s.event("chat.theme", object{"remote_id": id, "theme": theme})
	}
}

func (s *session) look(t *chatTheme) object {
	v := t.themeSide
	// The app is dark, so the theme's dark side is the one that fits.
	if i := slices.IndexFunc(t.Others, func(o themeSide) bool { return o.Mode == "DARK" }); i >= 0 {
		v = t.Others[i]
	}
	bubbles := hexColors(v.Gradient...)
	if len(bubbles) == 0 {
		bubbles = hexColors(v.Fallback, t.Fallback)
	}
	if len(bubbles) == 0 {
		return nil
	}
	picture := ""
	if v.Asset != nil {
		picture = s.background(firstOf(v.Asset.Large, v.Asset.Small))
	}
	return object{
		"color": bubbles[0], "end": bubbles[len(bubbles)-1], "picture": picture,
		"backdrop": hexColors(v.Backdrop), "incoming": hexColors(v.Incoming),
		"incoming_text": strings.Join(hexColors(v.IncomingText), ""),
	}
}

func (s *session) background(address string) string {
	if address == "" {
		return ""
	}
	dir, err := s.folder("avatars")
	if err != nil {
		return ""
	}
	path := filepath.Join(dir, "theme-"+safeName(strings.TrimSuffix(samePicture(address), ".jpg"))+".jpg")
	if _, err = os.Stat(path); err == nil {
		return path
	}
	raw := s.fetchUpTo(address, 12<<20)
	if raw == nil || os.WriteFile(path+".part", raw, 0o600) != nil || os.Rename(path+".part", path) != nil {
		return ""
	}
	return path
}

// dressAll brings the themes of the newest chats up to date once per run, without haste.
func (s *session) dressAll(client network) {
	if !rest(s.ctx, betweenLooks*5) { // the messages come first
		return
	}
	s.lock.Lock()
	var chats []chat
	for _, c := range s.chats {
		if !c.Hidden {
			chats = append(chats, c)
		}
	}
	s.lock.Unlock()
	slices.SortFunc(chats, func(a, b chat) int { return int(b.LastMS/1000 - a.LastMS/1000) })
	for _, c := range chats[:min(len(chats), themedChats)] {
		s.dress(client, c.ID)
		if !rest(s.ctx, betweenLooks) {
			return
		}
	}
	themed := 0
	s.lock.Lock()
	for _, c := range s.chats {
		if c.Look != "" {
			themed++
		}
	}
	s.lock.Unlock()
	logf("themes: %d chats asked, %d have a theme", min(len(chats), themedChats), themed)
}

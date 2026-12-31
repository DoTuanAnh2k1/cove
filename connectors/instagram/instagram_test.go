package main

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/rs/zerolog"

	"go.mau.fi/mautrix-meta/pkg/instameow"
	"go.mau.fi/mautrix-meta/pkg/instameow/slidetypes"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
)

const (
	me    = 1
	ann   = 2
	ben   = 3
	annID = "2002" // the chat with Ann
	group = "9009"
)

var testKey = json.RawMessage(`{"database_encryption_key":"` + base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{7}, 32)) + `"}`)

type recorder struct {
	lock  sync.Mutex
	lines []object
}

func (r *recorder) find(match func(object) bool) (found []object) {
	r.lock.Lock()
	defer r.lock.Unlock()
	for _, l := range r.lines {
		if match(l) {
			found = append(found, l)
		}
	}
	return
}

func (r *recorder) events(name string) (found []object) {
	for _, l := range r.find(func(l object) bool { return l["event"] == name }) {
		found = append(found, l["payload"].(object))
	}
	return
}

func (r *recorder) kind(name string) []object {
	return r.find(func(l object) bool { return l["type"] == name })
}

func (r *recorder) message(id string) object {
	for _, name := range []string{"message.received", "message.sent"} {
		for _, e := range r.events(name) {
			if m := e["message"].(object); m["id"] == id {
				m["history"] = e["history"]
				return m
			}
		}
	}
	return nil
}

func (r *recorder) clear() {
	r.lock.Lock()
	defer r.lock.Unlock()
	r.lines = nil
}

func until(t *testing.T, what string, done func() bool) {
	t.Helper()
	for range 500 {
		if done() {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatalf("did not happen: %s", what)
}

// pretend stands for Instagram. Everything it says goes through the library's own decoding.
type pretend struct {
	t       *testing.T
	lock    sync.Mutex
	handler instameow.EventHandler
	cookies *cookies.Cookies
	threads map[string]object
	msgs    map[string][]object // newest first
	order   []string
	page    int
	loadErr error
	sendErr error
	echo    bool // bring the message back live before answering
	calls   []string
	texts   []*slidetypes.SendTextRequest
	media   []*slidetypes.SendMediaRequest
	uploads []*httpclient.MercuryUploadMedia
	reads   []*slidetypes.MarkReadRequest
	next    int
}

func decode[T any](t *testing.T, from any) *T {
	raw, err := json.Marshal(from)
	if err != nil {
		t.Fatal(err)
	}
	to := new(T)
	if err = json.Unmarshal(raw, to); err != nil {
		t.Fatal(err)
	}
	return to
}

func (p *pretend) called(name string) {
	p.calls = append(p.calls, name)
}

func (p *pretend) count(prefix string) (n int) {
	p.lock.Lock()
	defer p.lock.Unlock()
	for _, c := range p.calls {
		if strings.HasPrefix(c, prefix) {
			n++
		}
	}
	return
}

func edges(list []object, more bool) object {
	nodes := []object{}
	for _, m := range list {
		nodes = append(nodes, object{"node": m})
	}
	return object{"edges": nodes, "page_info": object{"has_next_page": more, "end_cursor": "c"}}
}

func (p *pretend) GetOwnFBID() int64            { return me }
func (p *pretend) GetCookies() *cookies.Cookies { return p.cookies }
func (p *pretend) Logout(context.Context) error {
	p.lock.Lock()
	defer p.lock.Unlock()
	p.called("logout")
	return nil
}

func (p *pretend) LoadIndex(context.Context) (*types.PolarisViewer, *slidetypes.Mailbox, error) {
	p.lock.Lock()
	defer p.lock.Unlock()
	p.called("index")
	if p.loadErr != nil {
		return nil, nil, p.loadErr
	}
	var list []object
	for _, id := range p.order {
		list = append(list, object{"as_ig_direct_thread": p.threads[id], "id": id})
	}
	viewer := &types.PolarisViewer{ID: "77", Data: types.ViewerData{Username: "me.gram", FullName: "Me"}}
	return viewer, decode[slidetypes.Mailbox](p.t, object{"iris_inactive_subscription_uq_seq_id": "5", "threads_by_folder": edges(list, false)}), nil
}

func (p *pretend) Connect(ctx context.Context) {
	_ = p.handler(ctx, &slidetypes.Connected{})
	<-ctx.Done()
}

func (p *pretend) PaginateMailbox(context.Context, *slidetypes.PaginateMailboxRequest) (*slidetypes.PaginateMailboxResponse, error) {
	return nil, errors.New("there is one page")
}

func (p *pretend) from(list []object) object {
	return edges(list[:min(len(list), p.page)], len(list) > p.page)
}

func (p *pretend) GetThread(_ context.Context, req *slidetypes.GetThreadInfoRequest) (*slidetypes.ThreadInfoResponse, error) {
	p.lock.Lock()
	defer p.lock.Unlock()
	p.called("thread " + req.ThreadFBID)
	if p.threads[req.ThreadFBID] == nil {
		return nil, errors.New("no such chat")
	}
	full := object{}
	for k, v := range p.threads[req.ThreadFBID] {
		full[k] = v
	}
	full["slide_messages"] = p.from(p.msgs[req.ThreadFBID])
	return decode[slidetypes.ThreadInfoResponse](p.t, object{"get_slide_thread_nullable": object{"as_ig_direct_thread": full}}), nil
}

func (p *pretend) PaginateMessages(_ context.Context, req *slidetypes.PaginateMessagesRequest) (*slidetypes.PaginateMessagesResponse, error) {
	p.lock.Lock()
	defer p.lock.Unlock()
	p.called("older " + *req.OlderThanMessageID)
	list := p.msgs[req.ThreadID]
	for i, m := range list {
		if m["id"] == *req.OlderThanMessageID {
			return decode[slidetypes.PaginateMessagesResponse](p.t, object{"fetch__SlideThread": object{"as_ig_direct_thread": object{
				"id": req.ThreadID, "slide_messages": p.from(list[i+1:]),
			}}}), nil
		}
	}
	return nil, errors.New("no such message")
}

func (p *pretend) sent(number string, content object) (slidetypes.SentMessage, error) {
	p.lock.Lock()
	p.next++
	id, echo, err := fmt.Sprintf("sent.%d", p.next), p.echo, p.sendErr
	p.lock.Unlock()
	if echo {
		m := message(id, me, 9000, content)
		m["offline_threading_id"] = number
		p.live("SlideUQPPNewMessage", annID, object{"message": m})
	}
	if err != nil {
		return slidetypes.SentMessage{}, err
	}
	return *decode[slidetypes.SentMessage](p.t, object{"id": id, "message_id": id, "timestamp_ms": "9000"}), nil
}

func (p *pretend) SendMessage(_ context.Context, req *slidetypes.SendTextRequest) (*slidetypes.SendTextResponse, error) {
	p.lock.Lock()
	p.texts = append(p.texts, req)
	p.lock.Unlock()
	m, err := p.sent(req.OfflineThreadingID, text(req.Text.Value))
	return &slidetypes.SendTextResponse{Message: m}, err
}

func (p *pretend) SendMedia(_ context.Context, req *slidetypes.SendMediaRequest) (*slidetypes.SendMediaResponse, error) {
	p.lock.Lock()
	p.media = append(p.media, req)
	p.lock.Unlock()
	m, err := p.sent(req.OfflineThreadingID, pictures("https://x.cdninstagram.com/mine.jpg"))
	return &slidetypes.SendMediaResponse{Message: m}, err
}

func (p *pretend) MarkRead(_ context.Context, req *slidetypes.MarkReadRequest) (*slidetypes.MarkReadResponse, error) {
	p.lock.Lock()
	defer p.lock.Unlock()
	p.reads = append(p.reads, req)
	return nil, nil
}

func (p *pretend) MarkReadValidation(context.Context, *slidetypes.MarkReadRequest) (*slidetypes.MarkReadValidationResponse, error) {
	return nil, nil
}

func (p *pretend) Upload(_ context.Context, _ int64, media *httpclient.MercuryUploadMedia) (int64, error) {
	p.lock.Lock()
	defer p.lock.Unlock()
	p.uploads = append(p.uploads, media)
	return 555, nil
}

// live delivers one event of the live connection.
func (p *pretend) live(kind, chat string, data object) {
	data["__typename"], data["uq_seq_id"], data["thread_fbid"] = kind, "6", chat
	if err := p.handler(context.Background(), decode[slidetypes.Delta](p.t, data)); err != nil {
		p.t.Error(err)
	}
}

func message(id string, sender, ms int, content object) object {
	return object{
		"id": id, "message_id": id, "sender_fbid": fmt.Sprint(sender), "timestamp_ms": fmt.Sprint(ms), "content": content,
		"offline_threading_id": "o" + id,
	}
}

func text(words string) object { return object{"__typename": "SlideMessageText", "text_body": words} }

func pictures(urls ...string) object {
	list := []object{}
	for _, u := range urls {
		list = append(list, object{"attachment_cdn_url": u})
	}
	return object{"__typename": "SlideMessageImageContent", "attachments": list}
}

func user(id int, name string) object {
	return object{
		"interop_messaging_user_fbid": fmt.Sprint(id), "username": strings.ToLower(name), "full_name": name, "id": fmt.Sprint(70 + id),
		"profile_pic_url": "https://x.cdninstagram.com/" + name + ".jpg?sig=1",
	}
}

func with(base object, more object) object {
	for k, v := range more {
		base[k] = v
	}
	return base
}

type cdn struct {
	lock sync.Mutex
	gone map[string]bool
	seen []string
}

func (f *cdn) RoundTrip(r *http.Request) (*http.Response, error) {
	f.lock.Lock()
	defer f.lock.Unlock()
	f.seen = append(f.seen, r.URL.Host+r.URL.Path)
	code := http.StatusOK
	if f.gone[r.URL.Path] {
		code = http.StatusForbidden
	}
	return &http.Response{StatusCode: code, Header: http.Header{}, Body: io.NopCloser(strings.NewReader("\xff\xd8\xffpicture")), Request: r}, nil
}

type world struct {
	*testing.T
	insta *pretend
	files *cdn
	rec   *recorder
	dir   string
}

func start(t *testing.T) *world {
	t.Helper()
	w := &world{T: t, rec: &recorder{}, dir: t.TempDir(), files: &cdn{gone: map[string]bool{}}}
	w.insta = &pretend{t: t, page: 20, order: []string{annID, group}, threads: map[string]object{
		annID: {
			"id": annID, "thread_fbid": annID, "thread_key": fmt.Sprint(ann), "thread_id": "long-ann", "users": []object{user(ann, "Ann")},
			"viewer": user(me, "Me"), "last_activity_timestamp_ms": "3000", "is_muted": true,
			"nicknames":           []object{{"eimu_id": fmt.Sprint(ann), "nickname": "Annie"}},
			"slide_read_receipts": []object{{"participant_fbid": fmt.Sprint(me), "watermark_timestamp_ms": "2000"}},
		},
		group: {
			"id": group, "thread_fbid": group, "thread_key": group, "thread_id": "long-group", "is_group": true, "thread_title": "Trip",
			"users": []object{user(ann, "Ann"), user(ben, "Ben")}, "viewer": user(me, "Me"), "last_activity_timestamp_ms": "1500",
		},
	}, msgs: map[string][]object{
		annID: {message("m3", ann, 3000, text("third")), message("m2", me, 2000, text("second")), message("m1", ann, 1000, text("first"))},
		group: {message("g1", ben, 1500, text("hello all"))},
	}}
	t.Setenv("SHUTTLE_DATA_DIR", w.dir)
	t.Setenv("SHUTTLE_FILES_ROOT", w.dir)
	oldOut, oldDial, oldPace, oldTransport := out, dial, between, transport
	between, transport = time.Millisecond, w.files
	dial = func(c *cookies.Cookies, _ zerolog.Logger, handler instameow.EventHandler) network {
		w.insta.lock.Lock()
		defer w.insta.lock.Unlock()
		w.insta.cookies, w.insta.handler = c, handler
		return w.insta
	}
	out = func(line []byte) {
		var msg object
		if err := json.Unmarshal(line, &msg); err != nil {
			t.Errorf("not JSON: %s", line)
		}
		w.rec.lock.Lock()
		w.rec.lines = append(w.rec.lines, msg)
		w.rec.lock.Unlock()
	}
	t.Cleanup(func() { out, dial, between, transport = oldOut, oldDial, oldPace, oldTransport })
	return w
}

func login() string {
	raw, _ := json.Marshal(savedSession{Cookies: map[cookies.MetaCookieName]string{"sessionid": "s", "csrftoken": "c", "ds_user_id": "77"}})
	return base64.StdEncoding.EncodeToString(raw)
}

func (w *world) open(blob string) *session {
	w.Helper()
	s, err := newSession(&request{AccountID: "acc", Credentials: testKey, SessionBlob: blob})
	if err != nil {
		w.Fatal(err)
	}
	s.start()
	w.Cleanup(s.shutdown)
	return s
}

// ready opens a session and waits until the first reading is over.
func (w *world) ready() *session {
	w.Helper()
	s := w.open(login())
	until(w.T, "the first reading", func() bool { return len(w.rec.events("history.sync.completed")) == 1 })
	return s
}

// settle waits until everything queued so far was done.
func settle(s *session) { s.wait(func() {}) }

func (w *world) ask(s *session, req *request) object {
	w.Helper()
	req.RequestID = fmt.Sprint("r", time.Now().UnixNano())
	s.handle(req)
	var found []object
	until(w.T, "an answer", func() bool {
		found = w.rec.find(func(l object) bool { return l["request_id"] == req.RequestID })
		return len(found) > 0
	})
	return found[0]
}

func TestSigningIn(t *testing.T) {
	w := start(t)
	s := w.open("")
	if asked := w.rec.kind("auth_required"); len(asked) != 1 || asked[0]["method"] != "web_cookies" || asked[0]["url"] != loginPage {
		t.Fatalf("asked %v", asked)
	}
	s.handle(&request{Type: "submit_auth", Credentials: json.RawMessage(`{"callback_url":""}`)})
	if e := w.rec.kind("error"); len(e) != 1 {
		t.Fatalf("a closed window said %v", e)
	}
	s.handle(&request{Type: "submit_auth", Credentials: json.RawMessage(`{"cookies":{"sessionid":"s","csrftoken":"c","ds_user_id":"77"}}`)})
	until(t, "connected", func() bool {
		return len(w.rec.find(func(l object) bool { return l["status"] == "connected" && l["identity"] == "1" })) == 1
	})
	if saved := w.rec.kind("session_save"); len(saved) == 0 {
		t.Error("the login was not saved")
	}
	if who := w.rec.events("account.connected"); len(who) != 1 || who[0]["identity"] != "me.gram" {
		t.Errorf("identity %v", who)
	}
}

func TestALoginThatEnded(t *testing.T) {
	for _, c := range []struct {
		err   error
		says  string
		wipes bool
	}{
		{fmt.Errorf("load: %w", httpclient.ErrTokenInvalidated), expired, true},
		{fmt.Errorf("load: %w", httpclient.ErrChallengeRequired), checkNeeded, false},
	} {
		w := start(t)
		w.insta.loadErr = c.err
		w.open(login())
		until(t, "an error", func() bool { return len(w.rec.kind("error")) == 1 })
		if got := w.rec.kind("error")[0]["message"]; got != c.says {
			t.Errorf("said %v", got)
		}
		if saved := w.rec.kind("session_save"); (len(saved) == 1) != c.wipes {
			t.Errorf("saved %v", saved)
		}
		time.Sleep(30 * time.Millisecond)
		if w.insta.count("index") != 1 {
			t.Error("tried again on its own")
		}
	}
}

func TestTheFirstReading(t *testing.T) {
	w := start(t)
	w.insta.msgs[annID][0]["replied_to_message_id"] = "m2"
	w.insta.msgs[annID][0]["replied_to_message"] = message("m2", me, 2000, text("second"))
	w.insta.msgs[annID][0]["reactions"] = []object{{"reaction": "❤", "sender_fbid": "1", "reaction_timestamp_ms": "3100"}}
	w.ready()
	chats := map[any]object{}
	for _, c := range w.rec.events("conversation.updated") {
		chats[c["remote_id"]] = c
	}
	if chats[annID]["title"] != "Annie" || chats[annID]["conversation_type"] != "direct" {
		t.Errorf("Ann's chat: %v", chats[annID])
	}
	if chats[group]["title"] != "Trip" || chats[group]["conversation_type"] != "group" {
		t.Errorf("the group: %v", chats[group])
	}
	m := w.rec.message("m3")
	if m == nil || m["text"] != "third" || m["sender_name"] != "Annie" || m["history"] != true || m["from_me"] != false {
		t.Fatalf("message %v", m)
	}
	if q := m["reply_to"].(object); q["remote_id"] != "m2" || q["snippet"] != "second" || q["sender_name"] != "Me" {
		t.Errorf("quote %v", q)
	}
	if w.rec.message("m2")["from_me"] != true {
		t.Error("my own message is not mine")
	}
	if path, _ := w.rec.message("g1")["sender_avatar_path"].(string); path == "" {
		t.Error("no picture of the sender in a group")
	}
	if r := w.rec.events("reaction"); len(r) != 1 || r[0]["reactions"].([]any)[0].(object)["emoji"] != "❤" {
		t.Errorf("reactions %v", r)
	}
	if r := w.rec.events("chat.read"); len(r) != 1 || r[0]["read_through"] != "1970-01-01T00:00:02Z" {
		t.Errorf("read marks %v", r)
	}
	if r := w.rec.events("chat.muted"); len(r) != 1 || r[0]["remote_id"] != annID {
		t.Errorf("muted %v", r)
	}
}

func TestOnlyWhatWasMissedIsReadAgain(t *testing.T) {
	w := start(t)
	w.insta.page = 2
	w.ready().shutdown()
	w.rec.clear()
	w.insta.calls = nil
	w.insta.msgs[annID] = append([]object{
		message("m6", ann, 6000, text("sixth")), message("m5", ann, 5000, text("fifth")), message("m4", ann, 4000, text("fourth")),
	}, w.insta.msgs[annID]...)
	w.insta.threads[annID]["last_activity_timestamp_ms"] = "6000"
	s := w.open(login())
	until(t, "the missed messages", func() bool { return w.rec.message("m6") != nil })
	settle(s)
	for _, id := range []string{"m4", "m5", "m6"} {
		if m := w.rec.message(id); m == nil || m["history"] != false {
			t.Errorf("%s: %v", id, m)
		}
	}
	if w.rec.message("m3") != nil {
		t.Error("a known message was sent again")
	}
	if w.insta.count("thread "+group) != 0 || w.insta.count("thread "+annID) != 1 {
		t.Errorf("asked for %v", w.insta.calls)
	}
}

func TestLiveEvents(t *testing.T) {
	w := start(t)
	s := w.ready()
	w.insta.live("SlideUQPPNewMessage", annID, object{"message": message("n1", ann, 7000, text("new"))})
	w.insta.live("SlideUQPPNewMessage", annID, object{"message": message("n1", ann, 7000, text("new"))})
	w.insta.live("SlideUQPPNewMessage", annID, object{"message": message("n2", me, 7100, text("from my phone"))})
	w.insta.live("SlideUQPPCreateReaction", annID, object{"message_id": "n1", "reaction": object{"reaction": "😂", "sender_fbid": "2"}})
	w.insta.live("SlideUQPPDeleteReaction", annID, object{"message_id": "n1", "reaction": object{"reaction": "😂", "sender_fbid": "2"}})
	w.insta.live("SlideUQPPEditMessage", annID, object{"message_id": "n1", "text_body": "newer"})
	w.insta.live("SlideUQPPDeleteMessage", annID, object{"message_id": "n1"})
	w.insta.live("SlideUQPPReadReceipt", annID, object{"read_receipt": object{"participant_fbid": "2", "watermark_timestamp_ms": "7200"}})
	w.insta.live("SlideUQPPMarkRead", annID, object{"read_timestamp_ms": "7300"})
	w.insta.live("SlideUQPPChangeMuteSettings", annID, object{"is_muted_now": false})
	w.insta.live("SlideUQPPThreadName", group, object{"thread_name": "Long trip"})
	settle(s)
	if n := len(w.rec.events("message.received")); n != 4 {
		t.Errorf("%d messages from others", n)
	}
	if m := w.rec.message("n1"); m["history"] != false || m["text"] != "new" {
		t.Errorf("new message %v", m)
	}
	if m := w.rec.message("n2"); m == nil || m["from_me"] != true {
		t.Errorf("my message from the phone: %v", m)
	}
	reactions := w.rec.events("reaction")
	if len(reactions) != 2 || reactions[1]["reactions"].([]any)[0].(object)["emoji"] != "" {
		t.Errorf("reactions %v", reactions)
	}
	changes := w.rec.events("message.changed")
	if len(changes) != 2 || changes[0]["change"].(object)["text"] != "newer" || changes[1]["change"].(object)["kind"] != "revoked" {
		t.Errorf("changes %v", changes)
	}
	if r := w.rec.events("message.status"); len(r) != 1 || r[0]["message_ids"].([]any)[0] != "n2" || r[0]["status"] != "read" {
		t.Errorf("status %v", r)
	}
	if r := w.rec.events("chat.read"); r[len(r)-1]["read_through"] != "1970-01-01T00:00:07.3Z" {
		t.Errorf("read marks %v", r)
	}
	if r := w.rec.events("chat.muted"); len(r) != 2 || r[1]["muted"] != false {
		t.Errorf("muted %v", r)
	}
	if c := w.rec.events("conversation.updated"); c[len(c)-1]["title"] != "Long trip" {
		t.Errorf("renamed %v", c)
	}
}

func TestANewChatAndAMessageRequest(t *testing.T) {
	w := start(t)
	s := w.ready()
	for id, folder := range map[string]string{"3003": "INBOX", "4004": "PENDING"} {
		w.insta.lock.Lock()
		w.insta.threads[id] = object{"id": id, "thread_fbid": id, "thread_key": "3", "thread_id": "l", "users": []object{user(ben, "Ben")}, "system_folder": folder}
		w.insta.msgs[id] = []object{message("x"+id, ben, 8000, text("hi"))}
		w.insta.lock.Unlock()
		w.insta.live("SlideUQPPNewMessage", id, object{"message": message("x"+id, ben, 8000, text("hi"))})
	}
	settle(s)
	if m := w.rec.message("x3003"); m == nil || m["sender_name"] != "Ben" || m["history"] != false {
		t.Errorf("new chat: %v", m)
	}
	if w.rec.message("x4004") != nil {
		t.Error("a message request showed up")
	}
	w.insta.lock.Lock()
	w.insta.threads["4004"]["system_folder"] = "INBOX"
	w.insta.lock.Unlock()
	w.insta.live("SlideUQPPUpdateThreadFolder", "4004", object{"folder": "INBOX"})
	until(t, "the accepted request", func() bool { return w.rec.message("x4004") != nil })
}

func TestSending(t *testing.T) {
	w := start(t)
	s := w.ready()
	w.insta.echo = true
	got := w.ask(s, &request{Type: "send_message", ConversationID: annID, Text: "hey", ReplyToID: "m3#1"})
	if got["type"] != "ok" || got["message_id"] != "sent.1" {
		t.Fatalf("answer %v", got)
	}
	if r := w.insta.texts[0]; *r.IGThreadIGID != annID || r.Text.Value != "hey" || *r.ReplyToMessageID != "m3" {
		t.Errorf("request %+v", r)
	}
	got = w.ask(s, &request{Type: "send_attachment", ConversationID: annID, Caption: "look", DataBase64: base64.StdEncoding.EncodeToString([]byte("\xff\xd8\xffpicture"))})
	if got["message_id"] != "sent.2" {
		t.Fatalf("answer %v", got)
	}
	settle(s)
	if u := w.insta.uploads[0]; u.Filename != "file.jpg" || u.MimeType != "image/jpeg" {
		t.Errorf("uploaded %q as %q", u.Filename, u.MimeType)
	}
	if m := w.insta.media[0]; m.AttachmentFBID != "555" || m.ThreadID != annID {
		t.Errorf("request %+v", m)
	}
	if len(w.insta.texts) != 2 || w.insta.texts[1].Text.Value != "look" {
		t.Error("the caption did not follow")
	}
	for _, id := range []string{"sent.1", "sent.2", "sent.3"} {
		if m := w.rec.message(id); m != nil {
			t.Errorf("the echo of %s showed up", id)
		}
	}
	if m := s.store.message(annID, "sent.2"); m == nil || m.Media == nil {
		t.Error("the picture sent from here cannot be fetched again")
	}
}

func TestSendingThatFails(t *testing.T) {
	w := start(t)
	s := w.ready()
	w.insta.sendErr = fmt.Errorf("send: %w", &types.GraphQLError{Message: "secret words"})
	if got := w.ask(s, &request{Type: "send_message", ConversationID: annID, Text: "a"}); got["message"] != errRejected.Error() {
		t.Errorf("refused: %v", got)
	}
	w.insta.sendErr = context.DeadlineExceeded
	if got := w.ask(s, &request{Type: "send_message", ConversationID: annID, Text: "b"}); got["message"] != errUncertain.Error() {
		t.Errorf("no answer: %v", got)
	}
	// The answer got lost, but the live connection proves that it arrived.
	w.insta.echo = true
	if got := w.ask(s, &request{Type: "send_message", ConversationID: annID, Text: "c"}); got["message_id"] != "sent.3" {
		t.Errorf("a lost answer: %v", got)
	}
	if w.rec.message("sent.3") != nil {
		t.Error("a message shows up twice")
	}
	if len(w.insta.texts) != 3 {
		t.Error("something was sent twice")
	}
}

func TestPicturesAndTheirAddresses(t *testing.T) {
	w := start(t)
	w.insta.msgs[annID][0]["content"] = pictures("https://x.cdninstagram.com/a.jpg", "https://x.cdninstagram.com/b.jpg", "https://evil.test/c.jpg")
	s := w.ready()
	for _, id := range []string{"m3", "m3#1", "m3#2"} {
		if m := w.rec.message(id); m == nil || m["media_type"] != "image" {
			t.Fatalf("%s: %v", id, m)
		}
	}
	fetch := func(id string) object {
		n := len(w.rec.events("media.downloaded"))
		s.handle(&request{Type: "download_media", ConversationID: annID, MessageID: id})
		until(t, "a download", func() bool { return len(w.rec.events("media.downloaded")) > n })
		return w.rec.events("media.downloaded")[n]
	}
	path, _ := fetch("m3#1")["media_path"].(string)
	if raw, err := os.ReadFile(path); err != nil || !strings.HasPrefix(string(raw), "\xff\xd8\xff") || filepath.Ext(path) != ".jpg" {
		t.Errorf("saved %q: %v", path, err)
	}
	if fetch("m3#2")["error"] == nil {
		t.Error("a file on a strange server was fetched")
	}
	// The address ran out; Instagram gives a new one for the same message.
	w.files.lock.Lock()
	w.files.gone["/a.jpg"] = true
	w.files.lock.Unlock()
	w.insta.lock.Lock()
	w.insta.msgs[annID][0]["content"] = pictures("https://x.cdninstagram.com/a2.jpg", "https://x.cdninstagram.com/b.jpg")
	w.insta.lock.Unlock()
	if got := fetch("m3"); got["media_path"] == nil {
		t.Errorf("after the address ran out: %v", got)
	}
	for _, at := range w.files.seen {
		if strings.HasPrefix(at, "evil") {
			t.Error("contacted a strange server")
		}
	}
}

func TestAPictureToViewOnceStaysInInstagram(t *testing.T) {
	w := start(t)
	at := object{"attachment_cdn_url": "https://x.cdninstagram.com/once.jpg", "preview_cdn_url": "https://x.cdninstagram.com/once-small.jpg"}
	w.insta.msgs[annID][0]["content"] = object{"__typename": "SlideMessageRavenImageContent", "view_mode": 0, "attachment": at}
	w.insta.msgs[annID][1]["content"] = object{"__typename": "SlideMessageRavenVideoContent", "view_mode": 1, "attachment": at}
	w.insta.msgs[annID][2]["content"] = object{"__typename": "SlideMessageRavenImageContent", "view_mode": 2, "attachment": at}
	s := w.ready()
	for _, id := range []string{"m3", "m2"} {
		m := w.rec.message(id)
		if m == nil || m["media_type"] != nil || !strings.Contains(m["text"].(string), "view once") {
			t.Errorf("%s: %v", id, m)
		}
		if kept := s.store.message(annID, id); kept == nil || kept.Media != nil {
			t.Errorf("%s: its address was kept", id)
		}
	}
	if m := w.rec.message("m1"); m["media_type"] != "image" {
		t.Errorf("one that stays in the chat: %v", m)
	}
}

func TestOtherKindsOfMessages(t *testing.T) {
	for name, c := range map[string]struct {
		content object
		text    string
		kind    string
	}{
		"a shared post": {object{"__typename": "SlideMessageXMAContent", "xma": object{
			"title_text": "studio", "target_id": "1", "target_url": "https://l.instagram.com/?u=https%3A%2F%2Fwww.instagram.com%2Fp%2FAb%2F",
			"preview_image": object{"url": "https://x.cdninstagram.com/p.jpg"},
		}}, "studio\nhttps://www.instagram.com/p/Ab/", "image"},
		"a link":          {object{"__typename": "SlideMessageXMAContent", "xma_text_body": "see https://example.test", "xma": object{"title_text": "Example"}}, "see https://example.test", ""},
		"a video":         {object{"__typename": "SlideMessageVideosContent", "videos": []object{{"attachment_cdn_url": "https://x.cdninstagram.com/v.mp4"}}}, "", "video"},
		"a voice message": {object{"__typename": "SlideMessageAudiosContent", "audio_attachments": []object{{"attachment_cdn_url": "https://x.cdninstagram.com/v.mp4"}}}, "", "audio"},
		"mixed media":     {object{"__typename": "SlideMessageMultiMediaContent", "ordered_photo_video_attachments": []object{{"attachment_cdn_url": "https://x.cdninstagram.com/v.mp4?x=1"}}}, "", "video"},
		"a GIF":           {object{"__typename": "SlideMessageAnimatedMediaContent", "animated_media": []object{{"attachment_mp4_url": "https://media.giphy.com/g.mp4"}}}, "", "video"},
		"a sticker":       {object{"__typename": "SlideMessageStoreStickerContent", "preview_url": "https://x.cdninstagram.com/s.webp"}, "", "sticker"},
		"a new kind":      {object{"__typename": "SlideMessageFromTheFuture"}, unsupported, ""},
	} {
		parts := contents(decode[slidetypes.Message](t, message("a", ann, 1, c.content)))
		if len(parts) != 1 || parts[0].text != c.text || (parts[0].file == nil) != (c.kind == "") || c.kind != "" && parts[0].file.Kind != c.kind {
			t.Errorf("%s: %+v", name, parts)
		}
	}
	if parts := contents(decode[slidetypes.Message](t, message("a", ann, 1, object{"__typename": "SlideMessageAdminText"}))); parts != nil {
		t.Errorf("a notice: %+v", parts)
	}
}

func TestOlderMessages(t *testing.T) {
	w := start(t)
	w.insta.page = 1
	s := w.ready()
	if w.rec.message("m2") != nil {
		t.Fatal("more than one page was read")
	}
	for n, id := range []string{"m2", "m1"} {
		s.handle(&request{Type: "sync_chat", RemoteID: annID})
		until(t, "a page", func() bool { return len(w.rec.events("chat.synced")) == n+1 })
		if m := w.rec.message(id); m == nil || m["history"] != true {
			t.Errorf("%s: %v", id, m)
		}
		if more := w.rec.events("chat.synced")[n]["has_more"]; more != (id == "m2") {
			t.Errorf("after %s there is more: %v", id, more)
		}
	}
}

func TestMarkingAsRead(t *testing.T) {
	w := start(t)
	s := w.ready()
	for range 2 {
		s.handle(&request{Type: "mark_read", ConversationID: annID})
	}
	until(t, "the read mark", func() bool { w.insta.lock.Lock(); defer w.insta.lock.Unlock(); return len(w.insta.reads) > 0 })
	w.ask(s, &request{Type: "send_message", ConversationID: annID, Text: "x"}) // the same line, so both are done
	if r := w.insta.reads; len(r) != 1 || r[0].Metadata.IGThreadIGID != "long-ann" || r[0].Data.MessageID != "m3" {
		t.Errorf("marked %+v", r)
	}
}

func TestTheConnectionStartsOver(t *testing.T) {
	w := start(t)
	w.ready()
	w.insta.lock.Lock()
	w.insta.loadErr = httpclient.ErrTokenInvalidated
	w.insta.lock.Unlock()
	_ = w.insta.handler(context.Background(), &slidetypes.AuthError{Error: httpclient.ErrTokenInvalidated})
	until(t, "the end of the login", func() bool {
		e := w.rec.kind("error")
		return len(e) == 1 && e[0]["message"] == expired
	})
}

func TestSigningOut(t *testing.T) {
	w := start(t)
	s := w.ready()
	s.handle(&request{Type: "revoke_session"})
	until(t, "the sign-out", func() bool { return len(w.rec.kind("session_revoked")) == 1 })
	if r := w.rec.kind("session_revoked")[0]; r["status"] != "requested" || w.insta.count("logout") != 1 {
		t.Errorf("answered %v", r)
	}
}

func TestTheStoreIsEncryptedAndMovesToANewKey(t *testing.T) {
	path := filepath.Join(t.TempDir(), "instagram.db")
	old, fresh := bytes.Repeat([]byte{1}, 32), bytes.Repeat([]byte{2}, 32)
	st, err := openStore(path, old, nil)
	if err != nil {
		t.Fatal(err)
	}
	st.savePerson(ann, person{Name: "Ann"})
	_ = st.db.Close()
	if raw, _ := os.ReadFile(path); bytes.HasPrefix(raw, []byte("SQLite format 3")) {
		t.Fatal("the file is not encrypted")
	}
	if _, err = openStore(path, fresh, nil); err == nil {
		t.Fatal("opened with a wrong key")
	}
	if st, err = openStore(path, fresh, old); err != nil {
		t.Fatal(err)
	}
	defer st.db.Close()
	if _, people, _ := st.load(); people[ann].Name != "Ann" {
		t.Error("the restored copy lost its contents")
	}
}

func TestAChatTheme(t *testing.T) {
	before := themeOf
	defer func() { themeOf = before }()
	var answer atomic.Value
	answer.Store(`{"data":{"get_slide_thread_nullable":{"as_ig_direct_thread":{"theme_data":{"app_color_mode":"LIGHT","fallback_color":"FF123456","gradient_colors":[],
		"alternative_themes":[{"app_color_mode":"DARK","fallback_color":"FF1AE6FF","gradient_colors":["FFFF5CA1","FFA033FF"],"thread_background_color":"FF110055",
		"incoming_message_bubble_color":"FF1A0E40","inbound_message_text_color":"FFFFFFFF","thread_background_asset":{"url_1024":"https://x.cdninstagram.com/back.jpg?sig=1"}}]}}}}}`)
	themeOf = func(context.Context, network, string) (*chatTheme, error) {
		return readTheme([]byte(answer.Load().(string)))
	}
	w := start(t)
	s := w.ready()
	s.dress(w.insta, annID)
	s.dress(w.insta, annID) // too soon to ask again
	told := w.rec.events("chat.theme")
	if len(told) != 1 {
		t.Fatal(told)
	}
	theme := told[0]["theme"].(map[string]any)
	if theme["color"] != "#ff5ca1" || theme["end"] != "#a033ff" || fmt.Sprint(theme["backdrop"], theme["incoming"]) != "[#110055] [#1a0e40]" || theme["incoming_text"] != "#ffffff" {
		t.Error(theme)
	}
	if _, err := os.Stat(theme["picture"].(string)); err != nil {
		t.Error(err)
	}
	answer.Store(`{"data":{"get_slide_thread_nullable":{"as_ig_direct_thread":{"theme_data":null}}}}`)
	s.lock.Lock()
	clear(s.dressed)
	s.lock.Unlock()
	s.dress(w.insta, annID)
	if told = w.rec.events("chat.theme"); len(told) != 2 || told[1]["theme"] != nil {
		t.Error("the theme was not taken off", told)
	}
	if _, err := readTheme([]byte(`{"errors":[]}`)); err == nil {
		t.Error("an answer without a chat was taken for one without a theme")
	}
}

func TestAnAnswerDoesNotReplaceTheFullerCopy(t *testing.T) {
	s := start(t).ready()
	s.store.saveMessage(annID, stored{ID: "early", Sender: me, MS: 9000, Media: &mediaRef{}})
	s.store.addMessage(annID, stored{ID: "early", Sender: me, MS: 9000})
	s.store.addMessage(annID, stored{ID: "alone", Sender: me, MS: 9000})
	if m := s.store.message(annID, "early"); m == nil || m.Media == nil {
		t.Error("the file of a sent message was forgotten")
	}
	if s.store.message(annID, "alone") == nil {
		t.Error("a sent message was not stored")
	}
}

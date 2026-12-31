package main

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	zca "github.com/panoti/zca-go"
	"github.com/panoti/zca-go/api"
	"github.com/panoti/zca-go/model"
	"github.com/panoti/zca-go/testzalo"
)

const (
	an    = "111"
	binh  = "222"
	group = "900"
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

func (r *recorder) messages() (found []object) {
	for _, name := range []string{"message.received", "message.sent"} {
		for _, e := range r.events(name) {
			found = append(found, e["message"].(object))
		}
	}
	return
}

func until(t *testing.T, what string, done func() bool) {
	t.Helper()
	for range 400 {
		if done() {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatalf("did not happen: %s", what)
}

type world struct {
	*testing.T
	zalo *testzalo.Server
	rec  *recorder
	dir  string
}

func start(t *testing.T) *world {
	t.Helper()
	w := &world{T: t, zalo: testzalo.New(t), rec: &recorder{}, dir: t.TempDir()}
	t.Setenv("SHUTTLE_DATA_DIR", w.dir)
	t.Setenv("SHUTTLE_FILES_ROOT", w.dir)
	oldOut, oldTransport := out, transport
	transport = w.zalo.Transport()
	out = func(line []byte) {
		var msg object
		if err := json.Unmarshal(line, &msg); err != nil {
			t.Errorf("not JSON: %s", line)
		}
		w.rec.lock.Lock()
		w.rec.lines = append(w.rec.lines, msg)
		w.rec.lock.Unlock()
	}
	t.Cleanup(func() { out, transport = oldOut, oldTransport })
	w.zalo.Handle("wpa.chat.zalo.me/api/login/getLoginInfo", func(rw http.ResponseWriter, r *http.Request) {
		if cookie, err := r.Cookie(testzalo.SessionCookie); err != nil || cookie.Value == "" {
			testzalo.WriteJSON(rw, object{"error_code": 102, "error_message": "over", "data": nil})
			return
		}
		data := testzalo.LoginData()
		services := data["zpw_service_map_v3"].(map[string][]string)
		for _, name := range []string{"alias", "file", "sticker", "reaction", "friend"} {
			services[name] = []string{"https://" + name + "-test.chat.zalo.me"}
		}
		testzalo.WriteLogin(rw, r, object{"error_code": 0, "error_message": "", "data": data})
	})
	w.answer("profile-test.chat.zalo.me/api/social/friend/getfriends", []object{
		{"userId": an, "displayName": "An Nguyen", "zaloName": "An", "avatar": "https://s120-ava-talk.zadn.vn/an.jpg"},
		{"userId": binh, "displayName": "Binh", "zaloName": "Binh", "avatar": "https://elsewhere.test/binh.jpg"},
	})
	w.answer("alias-test.chat.zalo.me/api/alias/list", object{"items": []object{{"userId": an, "alias": "Boss An"}}, "updateTime": "1"})
	w.answer("group-poll-test.chat.zalo.me/api/group/getlg/v4", object{"version": "1", "gridVerMap": object{group: "1"}})
	w.answer("group-test.chat.zalo.me/api/group/getmg-v2", object{"gridInfoMap": object{group: object{"groupId": group, "name": "Trip"}}})
	w.answer("profile-test.chat.zalo.me/api/social/profile/me-v2", object{"profile": object{"userId": testzalo.UID, "displayName": "Me"}})
	w.answer("profile-test.chat.zalo.me/api/social/profile/getmute", object{"chatEntries": []object{}, "groupChatEntries": []object{}})
	w.zalo.Handle("s120-ava-talk.zadn.vn/an.jpg", func(rw http.ResponseWriter, _ *http.Request) { _, _ = rw.Write([]byte("\xff\xd8\xffpicture")) })
	return w
}

func (w *world) answer(place string, data any) {
	w.zalo.Answer(place, func(map[string]any) (any, int) { return data, 0 })
}

func (w *world) open(blob string) *session {
	w.Helper()
	s, err := newSession(&request{AccountID: "acc", Credentials: testKey, SessionBlob: blob})
	if err != nil {
		w.Fatal(err)
	}
	// The phone is asked in a test of its own.
	s.store.setNote("phone", "done")
	s.start()
	w.Cleanup(s.shutdown)
	return s
}

// signedIn returns a session whose live connection is up.
func (w *world) signedIn() (*session, *testzalo.Conn) {
	w.Helper()
	s := w.open("")
	conn := w.zalo.Accept()
	until(w.T, "connected", func() bool {
		return len(w.rec.find(func(l object) bool { return l["type"] == "status" && l["status"] == "connected" })) > 0
	})
	return s, conn
}

func msg(id, from, to string, content any, more object) object {
	m := object{
		"msgId": id, "cliMsgId": "7" + id, "msgType": "webchat", "uidFrom": from, "idTo": to, "dName": "Name",
		"ts": fmt.Sprint(time.Now().UnixMilli()), "content": content, "ttl": 0,
	}
	for k, v := range more {
		m[k] = v
	}
	return m
}

func live(conn *testzalo.Conn, messages ...object) {
	conn.Send(501, 0, 1, object{"data": object{"msgs": messages}})
}

func liveGroup(conn *testzalo.Conn, messages ...object) {
	conn.Send(521, 0, 2, object{"data": object{"groupMsgs": messages}})
}

func TestSignInWithCodeAndAgainWithTheSavedLogin(t *testing.T) {
	w := start(t)
	first := w.open("")
	w.zalo.Accept()
	codes := w.rec.kind("auth_required")
	if len(codes) != 2 || codes[0]["method"] != "qr" || codes[0]["qr_data"] != "data:image/png;base64,"+base64.StdEncoding.EncodeToString([]byte("picture")) {
		t.Fatalf("codes: %v", codes)
	}
	if codes[1]["message"] == nil || codes[1]["qr_data"] != codes[0]["qr_data"] {
		t.Fatalf("after the scan: %v", codes[1])
	}
	until(t, "name", func() bool { e := w.rec.events("account.connected"); return len(e) == 1 && e[0]["identity"] == "Me" })
	saves := w.rec.kind("session_save")
	first.shutdown()

	w.rec.lock.Lock()
	w.rec.lines = nil
	w.rec.lock.Unlock()
	w.open(saves[len(saves)-1]["data_base64"].(string))
	w.zalo.Accept()
	if len(w.rec.kind("auth_required")) != 0 {
		t.Fatal("the saved login was not used")
	}
}

func TestMessagesNamesAndRepliesInBothKindsOfChat(t *testing.T) {
	w := start(t)
	_, conn := w.signedIn()
	live(conn, msg("1001", an, "0", "hello", nil))
	liveGroup(conn, msg("1002", binh, group, "in the group", object{"quote": object{
		"ownerId": "0", "cliMsgId": "5", "globalMsgId": "990", "msg": "what I said", "fromD": "Me"}}))
	live(conn, msg("1001", an, "0", "hello", nil)) // the same again
	live(conn, msg("1003", "0", an, "from my phone", nil))
	until(t, "three messages", func() bool { return len(w.rec.messages()) == 3 })

	titles := map[any]object{}
	for _, c := range w.rec.events("conversation.updated") {
		titles[c["remote_id"]] = c
	}
	if c := titles[an]; c["title"] != "Boss An" || c["conversation_type"] != "direct" {
		t.Errorf("the owner's name for a friend is not used: %v", c)
	}
	if c := titles["g:"+group]; c["title"] != "Trip" || c["conversation_type"] != "group" {
		t.Errorf("group: %v", c)
	}
	byID := map[any]object{}
	for _, m := range w.rec.messages() {
		byID[m["id"]] = m
	}
	if m := byID["1001"]; m["sender_name"] != "Boss An" || m["text"] != "hello" || m["from_me"] != false {
		t.Errorf("message: %v", m)
	}
	if m := byID["1003"]; m["from_me"] != true {
		t.Errorf("own message: %v", m)
	}
	reply := byID["1002"]["reply_to"].(object)
	if reply["remote_id"] != "990" || reply["snippet"] != "what I said" || reply["sender_name"] != "Me" {
		t.Errorf("reply: %v", reply)
	}
	until(t, "picture of the chat", func() bool { return len(w.rec.events("avatar.updated")) == 1 })
	if len(w.zalo.Seen("elsewhere.test/binh.jpg")) != 0 {
		t.Error("a server that is not Zalo's was contacted")
	}
}

func TestFilesAreFetchedFromZaloOnly(t *testing.T) {
	w := start(t)
	s, conn := w.signedIn()
	w.zalo.Handle("f1-zpc.zdn.vn/hd.jpg", func(rw http.ResponseWriter, _ *http.Request) { _, _ = rw.Write([]byte("\xff\xd8\xfffull size")) })
	w.zalo.Handle("f1-zpc.zdn.vn/away", func(rw http.ResponseWriter, r *http.Request) {
		http.Redirect(rw, r, "https://elsewhere.test/x", http.StatusFound)
	})
	live(conn,
		msg("1", an, "0", object{"title": "look", "href": "https://f1-zpc.zdn.vn/small.jpg", "params": `{"hd":"https://f1-zpc.zdn.vn/hd.jpg","fileSize":"12"}`}, object{"msgType": "chat.photo"}),
		msg("2", an, "0", object{"title": "plan.pdf", "href": "https://elsewhere.test/plan.pdf", "params": `{"fileSize":"99","fileExt":"pdf"}`}, object{"msgType": "share.file"}),
		msg("3", an, "0", object{"title": "x.zip", "href": "https://f1-zpc.zdn.vn/away"}, object{"msgType": "share.file"}),
	)
	until(t, "three files", func() bool { return len(w.rec.messages()) == 3 })
	picture, file := w.rec.messages()[0], w.rec.messages()[1]
	if picture["media_type"] != "image" || picture["text"] != "look" || picture["file_length"] != 12.0 {
		t.Errorf("picture: %v", picture)
	}
	if file["media_type"] != "document" || file["filename"] != "plan.pdf" || file["text"] != "[document]" {
		t.Errorf("file: %v", file)
	}
	results := map[string]object{}
	for i, id := range []string{"1", "2", "3"} {
		s.handle(&request{Type: "download_media", ConversationID: an, MessageID: id})
		until(t, "an answer", func() bool { return len(w.rec.events("media.downloaded")) == i+1 })
		results[id] = w.rec.events("media.downloaded")[i]
	}
	raw, err := os.ReadFile(results["1"]["media_path"].(string))
	if err != nil || !strings.HasSuffix(string(raw), "full size") || filepath.Ext(results["1"]["media_path"].(string)) != ".jpg" {
		t.Errorf("downloaded %v: %v", results["1"], err)
	}
	if results["2"]["error"] == nil || results["3"]["error"] == nil {
		t.Errorf("a file from elsewhere was taken: %v %v", results["2"], results["3"])
	}
	for _, place := range []string{"elsewhere.test/plan.pdf", "elsewhere.test/x"} {
		if len(w.zalo.Seen(place)) != 0 {
			t.Errorf("%s was contacted", place)
		}
	}
	if left, _ := filepath.Glob(filepath.Join(w.dir, "acc", "media", "*.part")); len(left) != 0 {
		t.Errorf("left behind: %v", left)
	}
}

func TestSendingShowsAMessageOnce(t *testing.T) {
	w := start(t)
	s, conn := w.signedIn()
	live(conn, msg("50", an, "0", "question", nil))
	until(t, "question", func() bool { return len(w.rec.messages()) == 1 })
	asked := make(chan map[string]any, 2)
	echoFirst := func(place, id string) {
		w.zalo.Answer(place, func(params map[string]any) (any, int) {
			asked <- params
			live(conn, msg(id, "0", an, "answer", nil)) // the echo is faster than the answer
			time.Sleep(50 * time.Millisecond)
			return object{"msgId": id}, 0
		})
	}
	echoFirst("chat-test.chat.zalo.me/api/message/sms", "60")
	echoFirst("chat-test.chat.zalo.me/api/message/quote", "61")
	s.handle(&request{Type: "send_message", ConversationID: an, RequestID: "r1", Text: "answer"})
	s.handle(&request{Type: "send_message", ConversationID: an, RequestID: "r2", Text: "answer", ReplyToID: "50"})
	until(t, "both answers", func() bool { return len(w.rec.kind("ok")) == 2 })
	if ok := w.rec.kind("ok"); ok[0]["message_id"] != "60" || ok[0]["request_id"] != "r1" || ok[1]["message_id"] != "61" {
		t.Errorf("answers: %v", ok)
	}
	<-asked
	if reply := <-asked; reply["qmsg"] != "question" {
		t.Errorf("the reply does not quote: %v", reply)
	}
	// The echo is kept for later replies, but not shown a second time.
	until(t, "echo stored", func() bool { return s.store.message(an, "60") != nil && s.store.message(an, "61") != nil })
	time.Sleep(50 * time.Millisecond)
	if n := len(w.rec.messages()); n != 1 {
		t.Errorf("%d messages shown", n)
	}
	w.zalo.Answer("chat-test.chat.zalo.me/api/message/sms", func(map[string]any) (any, int) { return nil, 114 })
	s.handle(&request{Type: "send_message", ConversationID: an, RequestID: "r3", Text: "no"})
	until(t, "refusal", func() bool { return len(w.rec.kind("error")) == 1 })
	if e := w.rec.kind("error")[0]; e["request_id"] != "r3" || e["message"] != errRejected.Error() {
		t.Errorf("refusal: %v", e)
	}
}

func TestRecallReactionReadAndMute(t *testing.T) {
	w := start(t)
	s, conn := w.signedIn()
	live(conn, msg("70", an, "0", "oops", nil), msg("71", "0", an, "mine", nil))
	until(t, "messages", func() bool { return len(w.rec.messages()) == 2 })
	conn.Send(612, 0, 1, object{"data": object{"reacts": []object{{
		"actionId": "1", "msgId": "80", "uidFrom": an, "idTo": "0", "ts": "1700000000000",
		"content": object{"rMsg": []object{{"gMsgID": "71", "cMsgID": "771"}}, "rIcon": "/-heart", "rType": 5}}}}})
	until(t, "reaction", func() bool { return len(w.rec.events("reaction")) == 1 })
	r := w.rec.events("reaction")[0]["reactions"].([]any)[0].(object)
	if r["emoji"] != "❤️" || r["target_message_id"] != "71" || r["reactor_name"] != "Boss An" {
		t.Errorf("reaction: %v", r)
	}
	conn.Send(502, 0, 1, object{"data": object{"seens": []object{{"msgId": "71", "idTo": an}}}})
	until(t, "seen", func() bool { return len(w.rec.events("message.status")) == 1 })
	if e := w.rec.events("message.status")[0]; e["status"] != "read" || e["remote_id"] != an {
		t.Errorf("seen: %v", e)
	}
	conn.Send(601, 0, 1, object{"data": object{"controls": []object{{"content": object{
		"act_type": "mute", "act": "set", "data": object{"toId": an, "muteType": 1, "duration": -1, "systemTime": "1"}}}}}})
	until(t, "mute", func() bool { e := w.rec.events("chat.muted"); return len(e) == 1 && e[0]["muted"] == true })
	live(conn, msg("72", an, "0", object{"globalMsgId": 70, "cliMsgId": 770, "deleteMsg": 1}, object{"msgType": "chat.undo"}))
	until(t, "recall", func() bool { return len(w.rec.events("message.changed")) == 1 })
	if e := w.rec.events("message.changed")[0]; e["message_id"] != "70" || e["change"].(object)["kind"] != "revoked" {
		t.Errorf("recall: %v", e)
	}

	live(conn, msg("73", an, "0", "unread", nil))
	until(t, "next", func() bool { return s.store.message(an, "73") != nil })
	receipts := make(chan map[string]any, 1)
	w.zalo.Answer("chat-test.chat.zalo.me/api/message/seenv2", func(params map[string]any) (any, int) { receipts <- params; return "", 0 })
	s.handle(&request{Type: "mark_read", ConversationID: an})
	if text := fmt.Sprint(<-receipts); !strings.Contains(text, "73") || strings.Contains(text, "msgId:71") {
		t.Errorf("marked as read: %v", text)
	}
}

func TestAnotherZaloWebIsNotFought(t *testing.T) {
	w := start(t)
	_, conn := w.signedIn()
	conn.Close(3003, "")
	until(t, "a word about it", func() bool { return len(w.rec.kind("error")) == 1 })
	if e := w.rec.kind("error")[0]; e["message"] != takenOver {
		t.Errorf("said %v", e)
	}
	time.Sleep(200 * time.Millisecond)
	if n := len(w.zalo.Dials()); n != 1 {
		t.Errorf("%d connections", n)
	}
}

func TestDisappearingMessagesDisappear(t *testing.T) {
	w := start(t)
	s, conn := w.signedIn()
	live(conn, msg("90", an, "0", "soon gone", object{"ttl": 300}), msg("91", an, "0", "stays", nil),
		msg("92", an, "0", "long gone", object{"ttl": 1000, "ts": "1700000000000"}))
	until(t, "messages", func() bool { return s.store.message(an, "91") != nil })
	time.Sleep(350 * time.Millisecond)
	s.forget()
	if e := w.rec.events("message.changed"); len(e) != 1 || e[0]["message_id"] != "90" || e[0]["change"].(object)["kind"] != "deleted_for_me" {
		t.Errorf("changes: %v", e)
	}
	if s.store.message(an, "90") != nil || len(w.rec.messages()) != 2 {
		t.Error("it is still kept, or an old one was shown")
	}
}

func TestMessageFromThePhoneAndTheSameFromZalo(t *testing.T) {
	w := start(t)
	s, _ := w.signedIn()
	client, _ := s.connected()
	old := model.NewMessage(testzalo.UID, model.MessageData{CliMsgID: "7300", MsgType: "webchat", UIDFrom: an, IDTo: "0",
		TS: "1700000000000", Content: model.Content{Text: "before"}}, model.ThreadUser)
	again := *old
	again.Data.MsgID = "300"
	done := make(chan struct{})
	s.queue(s.jobs, func() { s.read(client, old, true); s.read(client, &again, true); close(done) })
	<-done
	if m := w.rec.messages(); len(m) != 1 || m[0]["id"] != "c7300" {
		t.Fatalf("messages: %v", m)
	}
	if m := s.store.message(an, "c7300"); m == nil || m.Quote.MsgID != "300" {
		t.Errorf("its id was not learned: %+v", m)
	}
}

// The live connection drops many times a day; the phone must not ask its owner each time.
func TestThePhoneIsAskedOnlyOnce(t *testing.T) {
	before := syncPhone
	defer func() { syncPhone = before }()
	var asked atomic.Int32
	syncPhone = func(context.Context, *zca.Client, api.SyncMessagesOptions) (api.SyncMessagesResponse, error) {
		asked.Add(1)
		return api.SyncMessagesResponse{}, zca.ErrSyncNotConfirmed
	}
	w := start(t)
	s, _ := w.signedIn()
	client, err := s.connected()
	if err != nil {
		t.Fatal(err)
	}
	s.store.setNote("phone", "")
	for range 3 {
		done := make(chan struct{})
		s.queue(s.jobs, func() { defer close(done); s.up(s.ctx, client) })
		<-done
		until(t, "the end of the sync", func() bool { s.lock.Lock(); defer s.lock.Unlock(); return asked.Load() > 0 && !s.syncing })
	}
	if asked.Load() != 1 {
		t.Fatalf("asked %d times", asked.Load())
	}
}

func TestTheDatabaseIsUnreadableWithoutItsKey(t *testing.T) {
	w := start(t)
	s, conn := w.signedIn()
	live(conn, msg("5", an, "0", "a secret sentence", nil))
	until(t, "message", func() bool { return len(w.rec.messages()) == 1 })
	s.store.exec(`PRAGMA wal_checkpoint(TRUNCATE)`)
	path := filepath.Join(w.dir, "connectors", "zalo", "acc", "zalo.db")
	raw, err := os.ReadFile(path)
	if err != nil || len(raw) == 0 || bytes.Contains(raw, []byte("a secret sentence")) || bytes.HasPrefix(raw, []byte("SQLite format")) {
		t.Fatalf("%d bytes are readable: %v", len(raw), err)
	}
	s.shutdown()
	old, fresh := bytes.Repeat([]byte{7}, 32), bytes.Repeat([]byte{9}, 32)
	if _, err = openStore(path, fresh, nil); err == nil {
		t.Fatal("it opened with another key")
	}
	// A backup restored on another installation gets the key of that one.
	moved, err := openStore(path, fresh, old)
	if err != nil {
		t.Fatal(err)
	}
	defer moved.db.Close()
	if m := moved.message(an, "5"); m == nil || m.Quote.Content.Text != "a secret sentence" {
		t.Errorf("after the move: %+v", m)
	}
	if opens(path, old) {
		t.Error("the old key still opens it")
	}
}

func TestContents(t *testing.T) {
	for name, c := range map[string]struct{ kind, raw, text, media string }{
		"voice":        {"chat.voice", `{"href":"https://voice.zdn.vn/a.m4a","title":"x"}`, "", "audio"},
		"video":        {"chat.video.msg", `{"href":"https://video.zdn.vn/a.mp4","title":"clip"}`, "clip", "video"},
		"sticker":      {"chat.sticker", `{"id":23,"catId":1,"type":7}`, "", "sticker"},
		"link":         {"chat.recommended", `{"title":"News","description":"Today","href":"https://news.test/a"}`, "News\nToday\nhttps://news.test/a", ""},
		"missed call":  {"chat.recommended", `{"action":"recommened.misscall","title":"x"}`, "Missed call", ""},
		"unknown":      {"chat.new", `{"something":1}`, unsupported, ""},
		"script":       {"chat.recommended", `{"title":"t","href":"javascript:alert(1)"}`, "t", ""},
		"lost picture": {"chat.photo", `{"title":""}`, unsupported, ""},
	} {
		text, file, _, ok := contents(c.kind, model.Content{Object: json.RawMessage(c.raw)})
		media := ""
		if file != nil {
			media = file.Kind
		}
		if !ok || text != c.text || media != c.media {
			t.Errorf("%s: %q %q %v", name, text, media, ok)
		}
	}
	if _, _, _, ok := contents("webchat", model.Content{}); ok {
		t.Error("an empty message is shown")
	}
}

func TestSendingAPictureWithACaption(t *testing.T) {
	w := start(t)
	s, _ := w.signedIn()
	sent := make(chan map[string]any, 1)
	w.answer("file-test.chat.zalo.me/api/message/photo_original/upload", object{
		"photoId": "44", "clientFileId": "1", "normalUrl": "https://f1-zpc.zdn.vn/n.png", "hdUrl": "https://f1-zpc.zdn.vn/h.png",
		"thumbUrl": "https://f1-zpc.zdn.vn/t.png", "finished": 1})
	w.zalo.Answer("file-test.chat.zalo.me/api/message/photo_original/send", func(params map[string]any) (any, int) {
		sent <- params
		return object{"msgId": "70"}, 0
	})
	// One white pixel, pasted without a file name ending.
	const pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg=="
	s.handle(&request{Type: "send_attachment", ConversationID: an, RequestID: "p", Filename: "pasted", Mime: "image/png", DataBase64: pixel, Caption: "look"})
	until(t, "an answer", func() bool { return len(w.rec.kind("ok"))+len(w.rec.kind("error")) == 1 })
	if ok := w.rec.kind("ok"); len(ok) != 1 || ok[0]["message_id"] != "70" {
		t.Fatalf("answer: %v %v", ok, w.rec.kind("error"))
	}
	if params := <-sent; params["desc"] != "look" || params["width"] != 1.0 || params["toid"] != an {
		t.Errorf("sent: %v", params)
	}
	s.handle(&request{Type: "send_attachment", ConversationID: an, RequestID: "q", Filename: "empty.txt"})
	until(t, "a refusal", func() bool { return len(w.rec.kind("error")) == 1 })
}

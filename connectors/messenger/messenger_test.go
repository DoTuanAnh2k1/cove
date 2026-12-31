package main

import (
	"bytes"
	"database/sql"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"image"
	"image/png"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"go.mau.fi/whatsmeow/proto/waArmadilloApplication"
	"go.mau.fi/whatsmeow/proto/waArmadilloBackupCommon"
	"go.mau.fi/whatsmeow/proto/waArmadilloBackupMessage"
	"go.mau.fi/whatsmeow/proto/waCommon"
	"go.mau.fi/whatsmeow/proto/waConsumerApplication"
	"go.mau.fi/whatsmeow/proto/waMediaTransport"
	"go.mau.fi/whatsmeow/proto/waMsgApplication"
	wa "go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"

	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/securehistory"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
)

type recorder struct {
	lock  sync.Mutex
	lines []object
}

func (r *recorder) events(name string) (found []object) {
	r.lock.Lock()
	defer r.lock.Unlock()
	for _, l := range r.lines {
		if l["event"] == name {
			found = append(found, l["payload"].(object))
		}
	}
	return
}

func (r *recorder) messages(name string) (found []object) {
	for _, e := range r.events(name) {
		found = append(found, e["message"].(object))
	}
	return
}

func open(t *testing.T, dir string) (*session, *recorder) {
	t.Helper()
	t.Setenv("SHUTTLE_DATA_DIR", dir)
	t.Setenv("SHUTTLE_FILES_ROOT", dir)
	rec := &recorder{}
	old := out
	out = func(line []byte) {
		var msg object
		if err := json.Unmarshal(line, &msg); err != nil {
			t.Errorf("not JSON: %s", line)
		}
		rec.lock.Lock()
		rec.lines = append(rec.lines, msg)
		rec.lock.Unlock()
	}
	s, err := newSession(&request{AccountID: "acc", Credentials: testKey})
	if err != nil {
		t.Fatal(err)
	}
	s.me = 1
	if len(rec.lines) != 1 || rec.lines[0]["type"] != "database_key_current" {
		t.Fatalf("opening said %v", rec.lines)
	}
	rec.lines = nil
	t.Cleanup(func() { s.shutdown(); time.Sleep(20 * time.Millisecond); out = old })
	return s, rec
}

func inbox() *table.LSTable {
	return &table.LSTable{
		LSDeleteThenInsertContact: []*table.LSDeleteThenInsertContact{{Id: 7, Name: "Lan Anh"}, {Id: 8, Name: "Minh"}},
		LSDeleteThenInsertThread: []*table.LSDeleteThenInsertThread{
			{ThreadKey: 7, ThreadType: table.ONE_TO_ONE, FolderName: "inbox", LastActivityTimestampMs: 5000, LastReadWatermarkTimestampMs: 4000, Snippet: "hi"},
			{ThreadKey: 90, ThreadType: table.GROUP_THREAD, FolderName: "inbox", LastActivityTimestampMs: 6000},
			{ThreadKey: 66, ThreadType: table.ONE_TO_ONE, FolderName: "spam", LastActivityTimestampMs: 6000},
		},
		LSAddParticipantIdToGroupThread: []*table.LSAddParticipantIdToGroupThread{{ThreadKey: 90, ContactId: 7}, {ThreadKey: 90, ContactId: 8}, {ThreadKey: 90, ContactId: 1}},
	}
}

func TestInboxShowsChatsAndLeavesOutSpam(t *testing.T) {
	s, rec := open(t, t.TempDir())
	s.onTable(inbox(), true)
	got := map[string]object{}
	for _, c := range rec.events("conversation.updated") {
		got[c["remote_id"].(string)] = c
	}
	if len(got) != 2 || got["7"]["title"] != "Lan Anh" || got["7"]["conversation_type"] != "direct" || got["7"]["preview"] != "hi" {
		t.Fatalf("chats: %v", got)
	}
	if got["90"]["title"] != "Lan Anh, Minh" || got["90"]["conversation_type"] != "group" {
		t.Fatalf("group: %v", got["90"])
	}
	if reads := rec.events("chat.read"); len(reads) != 1 || reads[0]["remote_id"] != "7" {
		t.Fatalf("reads: %v", reads)
	}
	s.onTable(&table.LSTable{LSInsertMessage: []*table.LSInsertMessage{{ThreadKey: 66, SenderId: 66, MessageId: "mid.s", Text: "win"}}}, false)
	if len(rec.messages("message.received")) != 0 {
		t.Fatal("a spam message was shown")
	}
}

func TestMessageWithSeveralPictures(t *testing.T) {
	s, rec := open(t, t.TempDir())
	s.onTable(inbox(), true)
	s.onTable(&table.LSTable{
		LSInsertMessage: []*table.LSInsertMessage{{ThreadKey: 90, SenderId: 8, MessageId: "mid.1", Text: "look", TimestampMs: 7000, ReplySourceId: "mid.0", ReplyToUserId: 7, ReplySnippet: "where?"}},
		LSInsertBlobAttachment: []*table.LSInsertBlobAttachment{
			{MessageId: "mid.1", AttachmentFbid: "a", AttachmentType: table.AttachmentTypeImage, PreviewUrl: "https://x.fbcdn.net/a.jpg", PreviewUrlMimeType: "image/jpeg"},
			{MessageId: "mid.1", AttachmentFbid: "a", AttachmentType: table.AttachmentTypeImage, PreviewUrl: "https://x.fbcdn.net/a.jpg"},
			{MessageId: "mid.1", AttachmentFbid: "b", AttachmentType: table.AttachmentTypeVideo, PlayableUrl: "https://x.fbcdn.net/b.mp4", PlayableUrlMimeType: "video/mp4", Filesize: 9},
		},
	}, false)
	rows := rec.messages("message.received")
	if len(rows) != 2 || rows[0]["id"] != "mid.1" || rows[0]["text"] != "look" || rows[0]["media_type"] != "image" || rows[0]["sender_name"] != "Minh" {
		t.Fatalf("rows: %v", rows)
	}
	if rows[1]["id"] != "mid.1#1" || rows[1]["media_type"] != "video" || rows[1]["text"] != "[video]" {
		t.Fatalf("second: %v", rows[1])
	}
	if q := rows[0]["reply_to"].(object); q["sender_name"] != "Lan Anh" || q["snippet"] != "where?" {
		t.Fatalf("quote: %v", q)
	}
	if ref, _ := s.store.media("mid.1#1"); ref == nil || ref.URL != "https://x.fbcdn.net/b.mp4" {
		t.Fatalf("media: %v", ref)
	}
	if messageOf("mid.1#1") != "mid.1" || messageOf("mid.1") != "mid.1" {
		t.Fatal("part ids")
	}
}

func TestChangesReachTheRightChat(t *testing.T) {
	s, rec := open(t, t.TempDir())
	s.onTable(inbox(), true)
	s.expect("555")
	s.onTable(&table.LSTable{LSInsertMessage: []*table.LSInsertMessage{
		{ThreadKey: 7, SenderId: 7, MessageId: "mid.1", Text: "helo"},
		{ThreadKey: 7, SenderId: 1, MessageId: "mid.2", Text: "sent here", OfflineThreadingId: "555"},
		{ThreadKey: 7, SenderId: 1, MessageId: "mid.3", Text: "sent on the phone", OfflineThreadingId: "556"},
	}}, false)
	if mine := rec.messages("message.sent"); len(mine) != 1 || mine[0]["id"] != "mid.3" || mine[0]["from_me"] != true {
		t.Fatalf("own messages: %v", mine)
	}
	s.onTable(&table.LSTable{
		LSEditMessage:             []*table.LSEditMessage{{MessageID: "mid.1", Text: "hello"}},
		LSUpsertReaction:          []*table.LSUpsertReaction{{ThreadKey: 7, MessageId: "mid.1", ActorId: 7, Reaction: "❤", TimestampMs: 1}},
		LSDeleteThenInsertMessage: []*table.LSDeleteThenInsertMessage{{ThreadKey: 7, MessageId: "mid.1", IsUnsent: true}},
	}, false)
	kinds := []string{}
	for _, c := range rec.events("message.changed") {
		if c["remote_id"] != "7" || c["message_id"] != "mid.1" {
			t.Fatalf("change: %v", c)
		}
		kinds = append(kinds, c["change"].(object)["kind"].(string))
	}
	if strings.Join(kinds, ",") != "edited,revoked" || len(rec.events("reaction")) != 1 {
		t.Fatalf("changes: %v", kinds)
	}
}

func TestHistoryPageMovesTheMark(t *testing.T) {
	dir := t.TempDir()
	s, rec := open(t, dir)
	s.onTable(inbox(), true)
	done := make(chan struct{})
	s.waiting[7] = append(s.waiting[7], done)
	s.onTable(&table.LSTable{
		LSUpsertMessage:         []*table.LSUpsertMessage{{ThreadKey: 7, SenderId: 7, MessageId: "mid.b", Text: "second", TimestampMs: 300}, {ThreadKey: 7, SenderId: 7, MessageId: "mid.a", Text: "first", TimestampMs: 200}},
		LSInsertNewMessageRange: []*table.LSInsertNewMessageRange{{ThreadKey: 7, MinTimestampMs: 200, MinMessageId: "mid.a", MaxTimestampMs: 300, HasMoreBefore: true}},
	}, true)
	select {
	case <-done:
	default:
		t.Fatal("the waiting request was not woken")
	}
	rows := rec.messages("message.received")
	if len(rows) != 2 || rows[0]["text"] != "first" {
		t.Fatalf("rows: %v", rows)
	}
	s.shutdown()
	again, _ := open(t, dir)
	if c, known := again.chat(7); !known || c.OldestID != "mid.a" || !c.More || c.OldestMS != 200 {
		t.Fatalf("after a restart: %+v", c)
	}
	if again.person(7).Name != "Lan Anh" {
		t.Fatal("contacts were lost")
	}
}

func TestEncryptedChatKeepsItsId(t *testing.T) {
	s, rec := open(t, t.TempDir())
	s.onTable(inbox(), true)
	s.onTable(&table.LSTable{LSVerifyHybridThreadExists: []*table.LSVerifyHybridThreadExists{{ThreadKey: 12345, ThreadJID: 7, ThreadType: table.ENCRYPTED_OVER_WA_ONE_TO_ONE}}}, false)
	if c, _ := s.chat(s.chatID(12345)); c.ID != 7 || !c.Encrypted {
		t.Fatalf("chat: %+v", c)
	}
	dm := wa.NewJID("7", wa.MessengerServer)
	receive := func(id string, content *waConsumerApplication.ConsumerApplication_Content, meta *waMsgApplication.MessageApplication_Metadata) {
		s.readSecure(&events.FBMessage{
			Info: wa.MessageInfo{ID: id, Timestamp: time.UnixMilli(9000), MessageSource: wa.MessageSource{Chat: dm, Sender: wa.JID{User: "7", Device: 3, Server: wa.MessengerServer}}},
			Message: &waConsumerApplication.ConsumerApplication{Payload: &waConsumerApplication.ConsumerApplication_Payload{
				Payload: &waConsumerApplication.ConsumerApplication_Payload_Content{Content: content},
			}},
			FBApplication: &waMsgApplication.MessageApplication{Metadata: meta},
		})
	}
	receive("10", &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_MessageText{
		MessageText: &waCommon.MessageText{Text: proto.String("secret")},
	}}, &waMsgApplication.MessageApplication_Metadata{QuotedMessage: &waMsgApplication.MessageApplication_Metadata_QuotedMessage{StanzaID: proto.String("9"), Participant: proto.String("7@msgr")}})
	picture := &waConsumerApplication.ConsumerApplication_ImageMessage{Caption: &waCommon.MessageText{Text: proto.String("the view")}}
	if err := picture.Set(&waMediaTransport.ImageTransport{Integral: &waMediaTransport.ImageTransport_Integral{Transport: &waMediaTransport.WAMediaTransport{
		Integral:  &waMediaTransport.WAMediaTransport_Integral{DirectPath: proto.String("/v/1"), MediaKey: []byte{1, 2}},
		Ancillary: &waMediaTransport.WAMediaTransport_Ancillary{Mimetype: proto.String("image/jpeg"), FileLength: proto.Uint64(42)},
	}}}); err != nil {
		t.Fatal(err)
	}
	receive("11", &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_ImageMessage{ImageMessage: picture}}, nil)
	receive("12", &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_ReactionMessage{ReactionMessage: &waConsumerApplication.ConsumerApplication_ReactionMessage{
		Key: &waCommon.MessageKey{ID: proto.String("10")}, Text: proto.String("👍"),
	}}}, nil)
	rows := rec.messages("message.received")
	if len(rows) != 2 || rows[0]["text"] != "secret" || rows[0]["sender_name"] != "Lan Anh" || rows[0]["reply_to"].(object)["remote_id"] != "9" {
		t.Fatalf("rows: %v", rows)
	}
	if rows[1]["text"] != "the view" || rows[1]["media_type"] != "image" || rows[1]["mime"] != "image/jpeg" {
		t.Fatalf("picture: %v", rows[1])
	}
	if ref, _ := s.store.media("11"); ref == nil || len(ref.Transport) == 0 || ref.WAType != "image" {
		t.Fatalf("media: %+v", ref)
	}
	if r := rec.events("reaction"); len(r) != 1 {
		t.Fatalf("reactions: %v", r)
	}
	if c, _ := s.chat(7); c.jid() != dm || c.LastInID != "11" || c.LastInSender != 7 {
		t.Fatalf("chat: %+v", c)
	}
}

func TestReplyIDs(t *testing.T) {
	resp := &table.LSTable{LSReplaceOptimsiticMessage: []*table.LSReplaceOptimsiticMessage{{OfflineThreadingId: "5", MessageId: "mid.x"}}}
	if id, err := sentID(resp, "5"); id != "mid.x" || err != nil {
		t.Fatal(id, err)
	}
	if _, err := sentID(resp, "6"); err != errUncertain {
		t.Fatal(err)
	}
	if _, err := sentID(&table.LSTable{LSMarkOptimisticMessageFailed: []*table.LSMarkOptimisticMessageFailed{{OTID: "6"}}}, "6"); err != errRejected {
		t.Fatal(err)
	}
}

func TestDownloadsOnlyFromFacebook(t *testing.T) {
	for address, want := range map[string]bool{
		"https://scontent.xx.fbcdn.net/v/a.jpg": true, "https://cdn.fbsbx.com/v/a": true, "https://www.facebook.com/a": true,
		"http://scontent.xx.fbcdn.net/a": false, "https://fbcdn.net.evil.com/a": false, "https://evilfbcdn.net/a": false, "https://127.0.0.1/a": false,
	} {
		u, _ := url.Parse(address)
		if facebookHost(u) != want {
			t.Errorf("%s: %v", address, !want)
		}
	}
	if got := realAddress("https://l.facebook.com/l.php?u=https%3A%2F%2Fexample.com%2Fa&h=x"); got != "https://example.com/a" {
		t.Error(got)
	}
	if got := withLink("see https://example.com/a", "A page", "https://example.com/a"); got != "see https://example.com/a" {
		t.Error(got)
	}
}

func TestCookiesAreNeeded(t *testing.T) {
	s, rec := open(t, t.TempDir())
	s.start()
	s.submitAuth(json.RawMessage(`{"cookies":{"c_user":"1"}}`))
	kinds := []any{}
	for _, l := range rec.lines {
		kinds = append(kinds, l["type"])
	}
	if len(kinds) != 3 || kinds[0] != "auth_required" || kinds[2] != "error" || rec.lines[0]["method"] != "web_cookies" {
		t.Fatalf("lines: %v", rec.lines)
	}
	if usableCookies(map[cookies.MetaCookieName]string{"c_user": "12", "xs": "a", "datr": "b"}) == nil {
		t.Fatal("complete cookies were refused")
	}
}

func TestFilesToSend(t *testing.T) {
	png, _ := base64.StdEncoding.DecodeString("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==")
	f, err := readFile(&request{DataBase64: base64.StdEncoding.EncodeToString(png), Filename: "a.png"})
	if err != nil || f.kind != "image" || f.mime != "image/png" || f.width != 1 {
		t.Fatalf("%+v %v", f, err)
	}
	if w, h := fit(1600, 1000, 400); w != 400 || h != 250 {
		t.Fatal(w, h)
	}
	if _, err = readFile(&request{}); err == nil {
		t.Fatal("an empty request was accepted")
	}
}

func backup(t *testing.T, id, sender string, ms int64, content *waConsumerApplication.ConsumerApplication_Content) *securehistory.DecryptedProtobuf {
	t.Helper()
	inner := &waMsgApplication.MessageApplication_SubProtocolPayload_ConsumerMessage{ConsumerMessage: &waCommon.SubProtocol{}}
	app := &waConsumerApplication.ConsumerApplication{Payload: &waConsumerApplication.ConsumerApplication_Payload{
		Payload: &waConsumerApplication.ConsumerApplication_Payload_Content{Content: content},
	}}
	if err := inner.Set(app); err != nil {
		t.Fatal(err)
	}
	raw, err := proto.Marshal(&waMsgApplication.MessageApplication{Payload: &waMsgApplication.MessageApplication_Payload{
		Content: &waMsgApplication.MessageApplication_Payload_SubProtocol{SubProtocol: &waMsgApplication.MessageApplication_SubProtocolPayload{SubProtocol: inner}},
	}})
	if err != nil {
		t.Fatal(err)
	}
	return &securehistory.DecryptedProtobuf{TimestampMS: ms, Message: &waArmadilloBackupMessage.BackupMessage{
		Metadata: &waArmadilloBackupCommon.Metadata{SenderID: &sender, MessageID: &id, TimestampMS: &ms},
		Payload:  &waArmadilloBackupMessage.BackupMessage_EncryptedTransportMessage{EncryptedTransportMessage: raw},
	}}
}

func says(text string) *waConsumerApplication.ConsumerApplication_Content {
	return &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_MessageText{MessageText: &waCommon.MessageText{Text: &text}}}
}

func TestOldEncryptedMessages(t *testing.T) {
	s, rec := open(t, t.TempDir())
	s.onTable(inbox(), true)
	c := s.edit(7, func(c *chat) { c.Encrypted = true })
	edit := &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_EditMessage{EditMessage: &waConsumerApplication.ConsumerApplication_EditMessage{
		Key: &waCommon.MessageKey{ID: proto.String("20")}, Message: &waCommon.MessageText{Text: proto.String("fixed")},
	}}}
	heart := &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_ReactionMessage{ReactionMessage: &waConsumerApplication.ConsumerApplication_ReactionMessage{
		Key: &waCommon.MessageKey{ID: proto.String("20")}, Text: proto.String("❤"),
	}}}
	s.readArchived(c, &securehistory.DecryptedMessage{ID: "20", Message: backup(t, "20", "7", 1000, says("typo")), Supplementals: map[string]*securehistory.DecryptedProtobuf{
		"a": backup(t, "21", "7", 1100, edit), "b": backup(t, "22", "1", 1200, heart),
		// Only the sender can edit a message.
		"c": backup(t, "23", "1", 1300, says("noise")),
	}})
	s.readArchived(c, &securehistory.DecryptedMessage{ID: "30", Message: backup(t, "30", "1", 2000, says("mine"))})
	in, out := rec.events("message.received"), rec.events("message.sent")
	if len(in) != 1 || in[0]["history"] != true || in[0]["message"].(object)["text"] != "fixed" || in[0]["conversation_id"] != "7" {
		t.Fatalf("received: %v", in)
	}
	if len(out) != 1 || out[0]["message"].(object)["text"] != "mine" {
		t.Fatalf("sent: %v", out)
	}
	if r := rec.events("reaction"); len(r) != 1 || r[0]["history"] != true {
		t.Fatalf("reactions: %v", r)
	}
	if c, _ := s.chat(7); c.LastInID != "" {
		t.Fatal("an old message would be marked as the one to answer")
	}
}

func TestOldPicturesUseTheNewAddress(t *testing.T) {
	s, _ := open(t, t.TempDir())
	s.onTable(inbox(), true)
	picture := &waConsumerApplication.ConsumerApplication_ImageMessage{Caption: &waCommon.MessageText{}}
	if err := picture.Set(&waMediaTransport.ImageTransport{Integral: &waMediaTransport.ImageTransport_Integral{Transport: &waMediaTransport.WAMediaTransport{
		Integral:  &waMediaTransport.WAMediaTransport_Integral{DirectPath: proto.String("/old")},
		Ancillary: &waMediaTransport.WAMediaTransport_Ancillary{Mimetype: proto.String("image/jpeg"), ObjectID: proto.String("ob")},
	}}}); err != nil {
		t.Fatal(err)
	}
	content := &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_ImageMessage{ImageMessage: picture}}
	c, _ := s.chat(7)
	s.readArchived(c, &securehistory.DecryptedMessage{ID: "40", Message: backup(t, "40", "7", 1000, content), Attachments: []securehistory.ArchiveAttachment{{URL: "/new", ObjectID: "ob"}}})
	if ref, _ := s.store.media("40"); ref == nil || ref.Path != "/new" || ref.Object != "ob" || ref.Chat != 7 || ref.MS != 1000 {
		t.Fatalf("media: %+v", ref)
	}
}

func TestWhatIsOlder(t *testing.T) {
	s, rec := open(t, t.TempDir())
	secret := chat{ID: 7, Encrypted: true}
	s.historyState = historyLocked
	if s.older(secret) {
		t.Error("a locked chat offered more")
	}
	s.history = &securehistory.Device{ID: "d"}
	s.historyState = historyOpen
	if !s.older(secret) {
		t.Error("an opened backup was not read")
	}
	secret.ArchiveDone = true
	if !s.older(secret) {
		t.Error("what came before encryption was left out")
	}
	secret.NoPlain = true
	if s.older(secret) || s.older(chat{ID: 9, Encrypted: true, Group: true, ArchiveDone: true}) {
		t.Error("an exhausted chat offered more")
	}
	if !s.older(chat{ID: 8}) || s.older(chat{ID: 8, OldestID: "a"}) {
		t.Error("plain chats")
	}
	s.history = nil
	s.unlock("12")
	if h := rec.events("history.state"); len(h) != 1 || !strings.Contains(h[0]["error"].(string), "6-digit PIN") {
		t.Fatalf("a short PIN: %v", h)
	}
	two := 2
	if got := pinProblem(&securehistory.RecoveryError{Code: "x", AttemptsRemaining: &two}).Error(); got != "Wrong PIN. Attempts left: 2" {
		t.Error(got)
	}
}

func TestTheKeyIsKeptWithTheLogin(t *testing.T) {
	s, rec := open(t, t.TempDir())
	s.cookies = usableCookies(map[cookies.MetaCookieName]string{"c_user": "12", "xs": "a", "datr": "b"})
	s.keepHistory(&securehistory.Device{ID: "d", MailboxRootKey: []byte{1}})
	last := rec.lines[len(rec.lines)-1]
	again, err := newSession(&request{AccountID: "other", Credentials: testKey, SessionBlob: last["data_base64"].(string)})
	if err != nil {
		t.Fatal(err)
	}
	defer again.shutdown()
	if last["type"] != "session_save" || again.archive() == nil || again.archive().ID != "d" || again.cookies == nil {
		t.Fatal("the key was lost")
	}
}

func TestViewOnceStaysInMessenger(t *testing.T) {
	for kind, want := range map[table.AttachmentType]string{table.AttachmentTypeEphemeralImage: oncePhoto, table.AttachmentTypeEphemeralVideo: onceVideo} {
		msg := &table.WrappedMessage{LSInsertMessage: &table.LSInsertMessage{}, BlobAttachments: []*table.LSInsertBlobAttachment{{AttachmentFbid: "1", AttachmentType: kind, PlayableUrl: "https://x.fbcdn.net/a"}}}
		if p := plainParts(msg); len(p) != 1 || p[0].file != nil || p[0].text != want {
			t.Errorf("%v: %+v", kind, p)
		}
	}
	s, _ := open(t, t.TempDir())
	secret := &waConsumerApplication.ConsumerApplication_Content{Content: &waConsumerApplication.ConsumerApplication_Content_ViewOnceMessage{ViewOnceMessage: &waConsumerApplication.ConsumerApplication_ViewOnceMessage{}}}
	if p := s.secureParts(secret); p[0].file != nil || p[0].text != oncePhoto {
		t.Errorf("encrypted: %+v", p)
	}
	raven := &waArmadilloApplication.Armadillo_Content{Content: &waArmadilloApplication.Armadillo_Content_RavenMessage_{RavenMessage: &waArmadilloApplication.Armadillo_Content_RavenMessage{}}}
	if p := galleryParts(raven); p[0].file != nil || p[0].text != oncePhoto {
		t.Errorf("encrypted: %+v", p)
	}
}

func TestNicknamesFromMessenger(t *testing.T) {
	dir := t.TempDir()
	s, rec := open(t, dir)
	first := inbox()
	first.LSAddParticipantIdToGroupThread = append(first.LSAddParticipantIdToGroupThread,
		&table.LSAddParticipantIdToGroupThread{ThreadKey: 7, ContactId: 7, Nickname: "Boss"},
		&table.LSAddParticipantIdToGroupThread{ThreadKey: 7, ContactId: 1, Nickname: "Me"})
	first.LSAddParticipantIdToGroupThread[1].Nickname = "Minh lead"
	s.onTable(first, true)
	title := func() any {
		var last any
		for _, c := range rec.events("conversation.updated") {
			if c["remote_id"] == "7" {
				last = c["title"]
			}
		}
		return last
	}
	if title() != "Boss" {
		t.Fatal(title())
	}
	s.onTable(&table.LSTable{LSInsertMessage: []*table.LSInsertMessage{
		{ThreadKey: 90, SenderId: 8, MessageId: "mid.1", Text: "a"}, {ThreadKey: 90, SenderId: 7, MessageId: "mid.2", Text: "b"},
	}}, false)
	if m := rec.messages("message.received"); len(m) != 2 || m[0]["sender_name"] != "Minh lead" || m[1]["sender_name"] != "Lan Anh" {
		t.Fatal(m)
	}
	nicks, _, err := s.store.loadLooks()
	if err != nil || nicks[nickKey{7, 7}] != "Boss" || nicks[nickKey{90, 8}] != "Minh lead" {
		t.Fatal(nicks, err)
	}
	// The encrypted chat that continues a plain one keeps its nickname; taking it off brings the name back.
	s.link(7, 70)
	if got := s.nameIn(70, 7); got != "Boss" {
		t.Fatal(got)
	}
	s.links = map[int64]int64{}
	s.onTable(&table.LSTable{LSAddParticipantIdToGroupThread: []*table.LSAddParticipantIdToGroupThread{{ThreadKey: 7, ContactId: 7}, {ThreadKey: 90, ContactId: 8}}}, false)
	if title() != "Lan Anh" {
		t.Fatal(title())
	}
	renamed := rec.events("sender.renamed")
	if last := renamed[len(renamed)-1]; last["remote_id"] != "90" || last["sender_id"] != "8" || last["name"] != "Minh" {
		t.Fatal(renamed)
	}
}

func TestThemesFromMessenger(t *testing.T) {
	s, rec := open(t, t.TempDir())
	theme := func(after int) any { // what the app was told last
		for range 100 {
			if e := rec.events("chat.theme"); len(e) == after {
				return e[after-1]["theme"]
			}
			time.Sleep(10 * time.Millisecond)
		}
		t.Fatalf("no event %d: %v", after, rec.events("chat.theme"))
		return nil
	}
	first := inbox()
	first.LSDeleteThenInsertThread[0].ThemeFbid = 500
	first.LSDeleteThenInsertThread[1].ThemeFbid = 600 // Messenger's own blue is not worth telling
	first.LSUpsertTheme = []*table.LSUpsertTheme{{Fbid: 500, FallbackColor: 0xffff5ca1}, {Fbid: 600, FallbackColor: 0xff0084ff}, {Fbid: 700, FallbackColor: 0xff44bec7}}
	first.LSUpsertGradientColor = []*table.LSUpsertGradientColor{{ThemeFbid: 500, GradientIndex: 1, Color: 0xff0000ff}, {ThemeFbid: 500, GradientIndex: 0, Color: 0xffff0000}}
	s.onTable(first, true)
	if got := theme(1).(object); got["color"] != "#ff0000" || got["end"] != "#0000ff" || got["picture"] != "" {
		t.Fatal(got)
	}
	s.onTable(first, true) // nothing new
	s.onTable(&table.LSTable{LSUpdateThreadTheme: []*table.LSUpdateThreadTheme{{ThreadKey: 7, Unknown1: 700}}}, false)
	if got := theme(2).(object); got["color"] != "#44bec7" || got["end"] != "#44bec7" {
		t.Fatal(got)
	}
	s.onTable(inbox(), true) // back to the default theme
	if got := theme(3); got != nil {
		t.Fatal(got)
	}
}

const darkTheme = `{"data":{"messenger_thread_theme":{"app_color_mode":"LIGHT","fallback_color":"FF123456","gradient_colors":["FF111111"],
	"background_asset":{"id":"1","image":{"uri":""}},"alternative_themes":[{"app_color_mode":"DARK","fallback_color":"FF1AE6FF","gradient_colors":[],
	"background_gradient_colors":["FF4422CC","FF110055"],"inbound_message_gradient_colors":["FF1A0E40"],"inbound_message_text_color":"FFFFFFFF"}]}}}`

func TestAThemeIsAskedForOnce(t *testing.T) {
	before := askTheme
	defer func() { askTheme = before }()
	asked := 0
	askTheme = func(_ *session, theme int64) ([]byte, error) {
		asked++
		return []byte(darkTheme), nil
	}
	s, _ := open(t, t.TempDir())
	for range 2 {
		l := s.describe(900)
		if fmt.Sprint(l.Bubbles, l.Backdrop, l.Incoming) != "[#1ae6ff] [#4422cc #110055] [#1a0e40]" || l.IncomingText != "#ffffff" {
			t.Fatal(l)
		}
	}
	if asked != 1 {
		t.Fatal(asked)
	}
	_, looks, err := s.store.loadLooks()
	if err != nil || !looks[900].Asked || looks[900].Bubbles[0] != "#1ae6ff" {
		t.Fatal(looks, err)
	}
	if _, err := readTheme([]byte(`{"errors":[{"message":"unknown doc"}]}`)); err == nil {
		t.Fatal("an answer without a theme was taken for one")
	}
}

// The row of the plain chat from before the encryption must not take the theme off again.
func TestTheOldRowOfAnEncryptedChatIsIgnored(t *testing.T) {
	s, _ := open(t, t.TempDir())
	s.onTable(inbox(), true)
	s.link(5555, 7)
	s.edit(7, func(c *chat) { c.Encrypted = true })
	row := func(thread, theme int64, folder string) {
		s.onTable(&table.LSTable{LSDeleteThenInsertThread: []*table.LSDeleteThenInsertThread{{ThreadKey: thread, ThemeFbid: theme, FolderName: folder, ThreadType: table.ONE_TO_ONE}}}, false)
	}
	row(5555, 900, "inbox")
	row(7, 0, cutoverFolder)
	row(7, 600, "inbox")
	if c, _ := s.chat(7); c.Theme != 900 {
		t.Fatal(c.Theme)
	}
	s.onTable(&table.LSTable{LSUpdateThreadTheme: []*table.LSUpdateThreadTheme{{ThreadKey: 7, Unknown1: 901}}}, false)
	if c, _ := s.chat(7); c.Theme != 901 {
		t.Fatal(c.Theme)
	}
	row(5555, 0, "inbox")
	if c, _ := s.chat(7); c.Theme != 0 {
		t.Fatal(c.Theme)
	}
}

func TestMutedOnMessenger(t *testing.T) {
	s, rec := open(t, t.TempDir())
	s.onTable(inbox(), true)
	set := func(until int64) {
		s.onTable(&table.LSTable{LSUpdateThreadMuteSetting: []*table.LSUpdateThreadMuteSetting{{ThreadKey: 7, MuteExpireTimeMS: until}}}, false)
	}
	set(-1)
	set(-1)
	set(0)
	set(time.Now().Add(time.Hour).UnixMilli())
	s.edit(7, func(c *chat) { c.MutedUntil = 5 }) // ran out
	s.tellMute(7)
	var got []any
	for _, e := range rec.events("chat.muted") {
		got = append(got, e["muted"])
	}
	if fmt.Sprint(got) != "[true false true false]" {
		t.Fatal(got)
	}
}

var testKey = json.RawMessage(`{"database_encryption_key":"` + base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{7}, 32)) + `"}`)

func TestTheStoreIsEncrypted(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "messenger.db")
	one, two := bytes.Repeat([]byte{1}, 32), bytes.Repeat([]byte{2}, 32)

	// As an older version left it: unencrypted, with rows still in the write-ahead log.
	old, err := sql.Open("sqlite3", "file:"+path+"?_journal_mode=WAL")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = old.Exec(`CREATE TABLE shuttle_contacts (id INTEGER PRIMARY KEY, name TEXT NOT NULL, avatar TEXT NOT NULL);
		CREATE TABLE keys (k BLOB, n TEXT); CREATE INDEX by_n ON keys (n);
		INSERT INTO shuttle_contacts VALUES (7, 'SECRETNAME', ''); INSERT INTO keys VALUES (x'0102', 'SECRETNAME');`); err != nil {
		t.Fatal(err)
	}
	_ = old.Close()

	if _, err = openStore(path, nil, nil); err == nil || !plaintext(path) {
		t.Fatal("without a key the store must stay as it is and not be used")
	}
	check := func(key, previous []byte) {
		t.Helper()
		st, err := openStore(path, key, previous)
		if err != nil {
			t.Fatal(err)
		}
		defer st.db.Close()
		var blob []byte
		if err = st.db.QueryRow(`SELECT k FROM keys WHERE n='SECRETNAME'`).Scan(&blob); err != nil || !bytes.Equal(blob, []byte{1, 2}) {
			t.Fatalf("lost rows: %v %v", blob, err)
		}
		st.saveContact(8, contact{Name: "SECRETNAME"})
		files, _ := os.ReadDir(dir)
		for _, f := range files {
			raw, _ := os.ReadFile(filepath.Join(dir, f.Name()))
			if bytes.Contains(raw, []byte("SECRETNAME")) || bytes.Contains(raw, []byte("SQLite format 3")) {
				t.Fatalf("%s can be read", f.Name())
			}
		}
	}
	check(one, nil)
	check(one, nil)
	if _, err = openStore(path, two, nil); err == nil {
		t.Fatal("another key opened it")
	}
	check(two, one) // restored from another installation
	if opens(path, one) {
		t.Fatal("the old key still opens it")
	}
}

func TestALargeBackdropIsMadeSmaller(t *testing.T) {
	encoded := func(alpha uint8) []byte {
		img := image.NewNRGBA(image.Rect(0, 0, 2048, 1024))
		for i := range img.Pix {
			img.Pix[i] = uint8(i * 7)
			if i%4 == 3 {
				img.Pix[i] = alpha
			}
		}
		var b bytes.Buffer
		if err := png.Encode(&b, img); err != nil {
			t.Fatal(err)
		}
		return b.Bytes()
	}
	for alpha, want := range map[uint8]string{255: "jpeg", 90: "png"} {
		head, kind, err := image.DecodeConfig(bytes.NewReader(fitBackdrop(encoded(alpha))))
		if err != nil || kind != want || head.Width != 1440 || head.Height != 720 {
			t.Error(alpha, kind, head.Width, head.Height, err)
		}
	}
	if string(fitBackdrop([]byte("no picture"))) != "no picture" {
		t.Error("something unreadable was changed")
	}
}

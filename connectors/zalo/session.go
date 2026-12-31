package main

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"os"
	"path/filepath"
	"sync"
	"time"

	zca "github.com/panoti/zca-go"
	"github.com/panoti/zca-go/api"
	"github.com/panoti/zca-go/model"
)

const (
	notConnected = "Zalo is not connected"
	expired      = "Your Zalo login is no longer valid. Remove this account and sign in again."
	takenOver    = "Zalo Web was opened somewhere else, and Zalo allows one at a time. Close it there, then reconnect this account."
	codeUnused   = "The QR code was not scanned in time. Try again to get a new one."
	declined     = "The sign-in was declined on the phone. Try again to get a new code."

	readyTimeout = 30 * time.Second
	codeRounds   = 3 // QR codes shown one after another, 100 seconds each
	saveEvery    = 3 * time.Hour
	// What is asked of the phone after the first sign-in.
	syncDays  = 30
	syncChats = 60
)

// transport reaches Zalo; tests replace it.
var transport http.RoundTripper

type savedSession struct {
	Credentials *zca.Credentials `json:"credentials,omitempty"`
	SignedOut   bool             `json:"signed_out,omitempty"`
}

type session struct {
	account string
	ctx     context.Context
	cancel  context.CancelFunc
	store   *store
	saved   *zca.Credentials
	running sync.WaitGroup // everything that uses the store

	// jobs change the state below, one after another; sends and downloads have their own lines.
	jobs   chan func()
	outbox chan func()
	files  chan func()

	lock     sync.Mutex // guards everything below
	client   *zca.Client
	ready    chan struct{} // closed while the live connection is up
	me       model.ID
	chats    map[string]chat
	people   map[model.ID]person
	asked    map[model.ID]bool // people already looked up in this run
	told     map[string]string // chat -> title the app was given in this run
	pictures map[string]string // chat -> address of the picture already delivered
	faces    map[model.ID]bool // people whose picture was fetched in this run
	sending  int               // sends whose answer is still open
	held     []func()          // own messages that arrived meanwhile
	sent     map[model.ID]bool // sent from here, so the echo is left out
	syncing  bool
	greeted  bool
}

func newSession(req *request) (*session, error) {
	dir := filepath.Join(os.Getenv("SHUTTLE_DATA_DIR"), "connectors", "zalo", req.AccountID)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	var given struct {
		Key      []byte `json:"database_encryption_key"`
		Previous []byte `json:"database_encryption_key_previous"`
	}
	_ = json.Unmarshal(req.Credentials, &given)
	st, err := openStore(filepath.Join(dir, "zalo.db"), given.Key, given.Previous)
	if err != nil {
		return nil, fmt.Errorf("could not open the Zalo data: %w", err)
	}
	send(object{"type": "database_key_current", "account_id": req.AccountID})
	s := &session{
		account: req.AccountID, store: st,
		jobs: make(chan func(), 1024), outbox: make(chan func(), 256), files: make(chan func(), 1024),
		ready: make(chan struct{}), asked: map[model.ID]bool{}, told: map[string]string{}, pictures: map[string]string{},
		faces: map[model.ID]bool{}, sent: map[model.ID]bool{},
	}
	if s.chats, s.people, err = st.load(); err != nil {
		_ = st.db.Close()
		return nil, fmt.Errorf("could not open the Zalo data: %w", err)
	}
	s.ctx, s.cancel = context.WithCancel(context.Background())
	if raw, err := base64.StdEncoding.DecodeString(req.SessionBlob); err == nil && len(raw) > 0 {
		var saved savedSession
		if json.Unmarshal(raw, &saved) == nil && !saved.SignedOut {
			s.saved = saved.Credentials
		}
	}
	for _, line := range []chan func(){s.jobs, s.outbox, s.files, s.files, s.files} {
		s.running.Go(func() { s.work(line) })
	}
	return s, nil
}

func (s *session) work(line chan func()) {
	for {
		select {
		case <-s.ctx.Done():
			return
		case job := <-line:
			guard(job)
		}
	}
}

func guard(job func()) {
	defer func() {
		if r := recover(); r != nil {
			// The value may quote message data, so only its type is logged.
			logf("a job failed: %T", r)
		}
	}()
	job()
}

// beside runs something that may take long next to everything else.
func (s *session) beside(job func()) {
	s.running.Go(func() { guard(job) })
}

func (s *session) queue(line chan func(), job func()) {
	select {
	case line <- job:
	case <-s.ctx.Done():
	}
}

func (s *session) event(name string, payload object) {
	send(object{"type": "event", "event": name, "account_id": s.account, "payload": payload})
}

func (s *session) status(status string) {
	msg := object{"type": "status", "account_id": s.account, "status": status, "identity": nil}
	if me := s.own(); me != "" {
		msg["identity"] = string(me)
	}
	send(msg)
}

func (s *session) own() model.ID {
	s.lock.Lock()
	defer s.lock.Unlock()
	return s.me
}

func (s *session) fail(message string) {
	send(object{"type": "error", "message": message, "account_id": s.account})
}

func (s *session) save(saved savedSession) {
	raw, _ := json.Marshal(saved)
	send(object{"type": "session_save", "account_id": s.account, "data_base64": base64.StdEncoding.EncodeToString(raw)})
}

// saveLogin hands the current login to the app, which seals it. Zalo renews its cookies as it goes.
func (s *session) saveLogin(client *zca.Client) {
	credentials := client.Credentials()
	s.save(savedSession{Credentials: &credentials})
}

func (s *session) pause(d time.Duration) bool {
	select {
	case <-time.After(d):
		return true
	case <-s.ctx.Done():
		return false
	}
}

func options() zca.Options {
	return zca.Options{Transport: transport, Logger: slog.New(slog.NewTextHandler(logOut, &slog.HandlerOptions{Level: slog.LevelWarn}))}
}

// logOut gets the library's warnings, which hold addresses and codes but no messages or cookies.
var logOut io.Writer = os.Stderr

// ---------------------------------------------------------------------------- signing in

// start runs the session in the background.
func (s *session) start() { s.running.Go(s.run) }

// run signs in and stays connected until that is no longer possible or wanted.
func (s *session) run() {
	var client *zca.Client
	if s.saved == nil {
		if client = s.scan(); client == nil {
			return
		}
	}
	failures := 0
	for s.ctx.Err() == nil {
		began := time.Now()
		err := s.connect(client)
		client = nil
		if s.ctx.Err() != nil {
			return
		}
		switch {
		case errors.Is(err, zca.ErrSessionRefused), errors.Is(err, zca.ErrLoggedOut):
			s.save(savedSession{SignedOut: true})
			s.fail(expired)
			return
		case errors.Is(err, zca.ErrKicked):
			// Never taken back on our own: two clients pulling at one session get an account noticed.
			s.fail(takenOver)
			return
		}
		if time.Since(began) > 10*time.Minute {
			failures = 0
		}
		failures++
		logf("connection attempt %d ended: %T", failures, err)
		if failures == 5 {
			s.fail("Could not reach Zalo. Still trying.")
		}
		s.pause(min(time.Duration(1<<min(failures, 9))*time.Second, 5*time.Minute))
	}
}

// scan shows QR codes until one is confirmed on the phone. nil means nobody did.
func (s *session) scan() *zca.Client {
	s.status("awaiting_auth")
	picture := ""
	for range codeRounds {
		client, err := zca.LoginQR(s.ctx, options(), func(e zca.QREvent) {
			message := any(nil)
			if e.Type == zca.QRCodeScanned {
				message = "Scanned. Now confirm the sign-in on your phone."
			} else {
				picture = "data:image/png;base64," + base64.StdEncoding.EncodeToString(e.Image)
			}
			send(object{"type": "auth_required", "method": "qr", "qr_data": picture, "url": nil, "message": message, "account_id": s.account})
		})
		switch {
		case s.ctx.Err() != nil:
			return nil
		case err == nil:
			s.saveLogin(client)
			return client
		case errors.Is(err, zca.ErrQRExpired):
			continue
		case errors.Is(err, zca.ErrQRDeclined):
			s.fail(declined)
			return nil
		}
		logf("the QR sign-in failed: %T", err)
		s.fail("Zalo could not be reached to sign in. Check your connection and try again.")
		return nil
	}
	s.fail(codeUnused)
	return nil
}

// connect holds the live connection until it ends. Without a client it signs in with the saved login.
func (s *session) connect(client *zca.Client) error {
	if client == nil {
		s.lock.Lock()
		saved := s.saved
		s.lock.Unlock()
		fresh, err := zca.Login(s.ctx, *saved, options())
		if err != nil {
			return err
		}
		client = fresh
		s.saveLogin(client)
	}
	credentials := client.Credentials()
	s.lock.Lock()
	s.client, s.saved, s.me = client, &credentials, client.GetOwnID()
	s.lock.Unlock()
	ctx, stop := context.WithCancel(s.ctx)
	defer func() {
		stop()
		s.lock.Lock()
		s.client = nil
		s.ready = reopened(s.ready)
		credentials := client.Credentials()
		s.saved = &credentials
		s.lock.Unlock()
	}()
	s.running.Go(func() { s.keepUp(ctx, client) })
	s.loadPeople(client) // before the first messages, which need the names
	return client.Listen(ctx, func(evt zca.Event) {
		s.queue(s.jobs, func() { s.onEvent(ctx, client, evt) })
	})
}

// keepUp saves the login and removes messages whose time is up.
func (s *session) keepUp(ctx context.Context, client *zca.Client) {
	saved := time.Now()
	tick := time.NewTicker(time.Minute)
	defer tick.Stop()
	for {
		s.queue(s.jobs, s.forget)
		select {
		case <-ctx.Done():
			return
		case <-tick.C:
		}
		if time.Since(saved) > saveEvery {
			saved = time.Now()
			s.saveLogin(client)
		}
	}
}

func reopened(gate chan struct{}) chan struct{} {
	select {
	case <-gate:
		return make(chan struct{})
	default:
		return gate
	}
}

// connected waits for the live connection.
func (s *session) connected() (*zca.Client, error) {
	s.lock.Lock()
	gate := s.ready
	s.lock.Unlock()
	select {
	case <-gate:
	case <-time.After(readyTimeout):
		return nil, errors.New(notConnected)
	case <-s.ctx.Done():
		return nil, errors.New(notConnected)
	}
	s.lock.Lock()
	defer s.lock.Unlock()
	if s.client == nil {
		return nil, errors.New(notConnected)
	}
	return s.client, nil
}

// up runs on the jobs line every time the live connection is there.
func (s *session) up(ctx context.Context, client *zca.Client) {
	s.lock.Lock()
	select {
	case <-s.ready:
	default:
		close(s.ready)
	}
	first := !s.greeted
	s.greeted = true
	s.lock.Unlock()
	s.status("connected")
	if first {
		s.beside(func() { s.greet(ctx, client) })
	}
	for _, kind := range []model.ThreadType{model.ThreadUser, model.ThreadGroup} {
		if err := client.RequestOldMessages(ctx, kind, model.ID(s.store.note(lastNote(kind)))); err != nil {
			logf("missed messages could not be requested")
		}
		if err := client.RequestOldReactions(ctx, kind, model.ID(s.store.note(reactionNote(kind == model.ThreadGroup)))); err != nil {
			logf("missed reactions could not be requested")
		}
	}
	s.beside(func() { s.readMarks(ctx, client) })
	if s.store.note("phone") == "" {
		// Once per sign-in, whatever comes of it: this runs at every reconnect, and each time the
		// phone would ask its owner again. What was missed in between comes from Zalo, above.
		s.store.setNote("phone", "asked")
		s.beside(func() { s.askPhone(ctx, client) })
	}
}

func lastNote(kind model.ThreadType) string {
	if kind == model.ThreadGroup {
		return "last-group"
	}
	return "last-user"
}

func reactionNote(group bool) string {
	if group {
		return "reactions-group"
	}
	return "reactions-user"
}

func (s *session) greet(ctx context.Context, client *zca.Client) {
	me, err := client.FetchAccountInfo(ctx)
	if err != nil {
		return
	}
	name := firstOf(me.Profile.DisplayName, me.Profile.ZaloName)
	s.know(client.GetOwnID(), func(p *person) { p.Name, p.Avatar = firstOf(name, p.Name), firstOf(me.Profile.Avatar, p.Avatar) })
	if name != "" {
		s.event("account.connected", object{"identity": name})
	}
	if raw := s.fetchPicture(me.Profile.Avatar); raw != nil {
		s.event("account.avatar", object{"avatar_data": dataURL(raw)})
	}
}

// syncPhone is replaced in tests.
var syncPhone = func(ctx context.Context, client *zca.Client, opts api.SyncMessagesOptions) (api.SyncMessagesResponse, error) {
	return client.SyncMessages(ctx, opts)
}

// askPhone fetches the recent chats from the phone, as Zalo Web's "Sync messages" does. The phone
// may ask its owner first.
func (s *session) askPhone(ctx context.Context, client *zca.Client) {
	s.lock.Lock()
	busy := s.syncing
	s.syncing = true
	s.lock.Unlock()
	if busy {
		return
	}
	s.event("history.sync.started", object{})
	defer func() {
		s.lock.Lock()
		s.syncing = false
		s.lock.Unlock()
		s.event("history.sync.completed", object{})
	}()
	answer, err := syncPhone(ctx, client, api.SyncMessagesOptions{
		From: time.Now().AddDate(0, 0, -syncDays), MaxConversations: syncChats, DeviceName: "Fedchat",
	})
	switch {
	case errors.Is(err, zca.ErrSyncDeclined):
		s.store.setNote("phone", "declined")
		return
	case errors.Is(err, zca.ErrSyncNotConfirmed):
		logf("the sync was not confirmed on the phone in time")
		return
	case err != nil:
		logf("the phone did not send its messages: %T", err)
		return
	}
	s.queue(s.jobs, func() {
		for i := len(answer.Conversations) - 1; i >= 0; i-- {
			page := answer.Conversations[i]
			messages := make([]*model.Message, 0, len(page.Messages))
			for j := range page.Messages {
				// 1 and 2 are messages the phone has not sent yet.
				if m := &page.Messages[j]; !m.Recalled && m.Status != 1 && m.Status != 2 {
					messages = append(messages, &m.Message)
				}
			}
			s.readAll(client, messages, true)
		}
		if answer.Stopped == nil {
			s.store.setNote("phone", "done")
		}
		s.beside(func() { s.readMarks(ctx, client) })
	})
}

// ------------------------------------------------------------------------------ requests

func (s *session) handle(req *request) {
	switch req.Type {
	case "send_message":
		s.queue(s.outbox, func() { s.answer(req, func() (string, error) { return s.sendText(req) }) })
	case "send_attachment":
		s.queue(s.outbox, func() { s.answer(req, func() (string, error) { return s.sendFile(req) }) })
	case "mark_read":
		s.queue(s.outbox, func() { s.markRead(req.chat()) })
	case "download_media":
		s.queue(s.files, func() { s.download(req) })
	case "fetch_avatar":
		s.queue(s.files, func() { s.deliverPicture(req.chat(), true) })
	case "sync_chat":
		// Zalo has no older pages to ask for; everything it gives out was read already.
		s.event("chat.synced", object{"remote_id": req.chat(), "conversation_id": req.chat(), "has_more": false})
	case "sync_history":
		send(object{"type": "ok", "request_id": nil})
		s.beside(func() {
			if client, err := s.connected(); err == nil {
				s.askPhone(s.ctx, client)
			}
		})
	case "revoke_session":
		go s.revoke()
	}
}

func (s *session) answer(req *request, job func() (string, error)) {
	id, err := "", errors.New("This message could not be sent")
	guard(func() { id, err = job() })
	if err != nil {
		send(object{"type": "error", "message": err.Error(), "account_id": s.account, "request_id": req.RequestID})
		return
	}
	send(object{
		"type": "ok", "account_id": s.account, "request_id": req.RequestID,
		"conversation_id": req.ConversationID, "message_id": id,
	})
}

func (s *session) revoke() {
	const hint = " Check Zalo on your phone: Settings, Account and security, Signed-in devices."
	result := func(status, message string) {
		send(object{"type": "session_revoked", "account_id": s.account, "status": status, "message": message + hint})
	}
	s.lock.Lock()
	client := s.client
	s.lock.Unlock()
	if client == nil {
		result("failed", "This account is not connected.")
		return
	}
	ctx, cancel := context.WithTimeout(context.Background(), 25*time.Second)
	defer cancel()
	// The run loop must not report the end of this login as a fault.
	s.cancel()
	if err := client.Logout(ctx); err != nil {
		result("failed", "Zalo did not receive the sign-out request.")
		return
	}
	result("requested", "Zalo received the sign-out request.")
}

func (s *session) shutdown() {
	s.cancel()
	ended := make(chan struct{})
	go func() { s.running.Wait(); close(ended) }()
	select {
	case <-ended:
	case <-time.After(3 * time.Second):
		logf("something did not stop in time")
	}
	_ = s.store.db.Close()
}

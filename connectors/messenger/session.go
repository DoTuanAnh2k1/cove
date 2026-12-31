package main

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"sync"
	"time"

	"github.com/coder/websocket"
	"github.com/rs/zerolog"
	"go.mau.fi/util/exhttp"
	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/store/sqlstore"
	waLog "go.mau.fi/whatsmeow/util/log"

	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/dgw"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/securehistory"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
)

const (
	loginPage    = "https://www.facebook.com/messages/"
	notConnected = "Messenger is not connected"
	expired      = "Your Facebook session expired. Remove this account and sign in again."
	checkNeeded  = "Facebook wants to verify your account. Open facebook.com in a browser, follow the steps, then try again."
	// The page data Facebook hands out with a login goes stale after about a day.
	refreshEvery = 20 * time.Hour
	reloadGap    = 10 * time.Minute
	readyTimeout = 30 * time.Second
)

type savedSession struct {
	Cookies   map[cookies.MetaCookieName]string `json:"cookies,omitempty"`
	SignedOut bool                              `json:"signed_out,omitempty"`
	History   *securehistory.Device             `json:"history,omitempty"`
}

type session struct {
	account string
	ctx     context.Context
	cancel  context.CancelFunc
	log     zerolog.Logger
	store   *store
	devices *sqlstore.Container

	// jobs change the state below, one after another; sends and downloads have their own lines.
	jobs   chan func()
	outbox chan func()
	files  chan func()

	lock        sync.Mutex // guards everything below
	cookies     *cookies.Cookies
	client      *messagix.Client
	secure      *whatsmeow.Client
	me          int64
	ready       chan struct{} // closed while the plain connection is up
	safe        chan struct{} // closed while the encrypted connection is up
	chats       map[int64]*chat
	contacts    map[int64]contact
	links       map[int64]int64 // Facebook's thread key -> the encrypted chat it stands for
	members     map[int64]map[int64]bool
	nicks       map[nickKey]string
	looks       map[int64]look   // themes by id
	dressed     sync.Once        // refreshLooks
	undescribed map[int64]bool   // themes Facebook would not describe in this run
	asked       map[int64]bool   // contacts already looked up
	pictures    map[int64]string // chat or person -> address of the picture already delivered
	waiting     map[int64][]chan struct{}
	hidden      map[int64]bool   // message requests, spam and community chats
	places      map[string]int64 // message -> chat, for edits, which do not name their chat
	sent        map[string]bool  // sent from here, so the echo is left out
	turns       map[int64]*sync.Mutex
	faces       map[int64]bool // people whose picture was already looked up in this run
	// registered is set once a lost encrypted device was replaced.
	registered bool

	// history opens the backup of the encrypted chats; without an ID it is not registered yet.
	history      *securehistory.Device
	historyState string

	unlocking  sync.Mutex
	epochs     sync.Mutex
	secureLock sync.Mutex // one attempt at the encrypted connection at a time

	reload     chan struct{}
	lastReload time.Time
	announced  bool
}

func newSession(req *request) (*session, error) {
	dir := filepath.Join(os.Getenv("SHUTTLE_DATA_DIR"), "connectors", "messenger", req.AccountID)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	var given struct {
		Key      []byte `json:"database_encryption_key"`
		Previous []byte `json:"database_encryption_key_previous"`
	}
	_ = json.Unmarshal(req.Credentials, &given)
	st, err := openStore(filepath.Join(dir, "messenger.db"), given.Key, given.Previous)
	if err != nil {
		return nil, fmt.Errorf("could not open the Messenger data: %w", err)
	}
	send(object{"type": "database_key_current", "account_id": req.AccountID})
	ctx, cancel := context.WithCancel(context.Background())
	s := &session{
		account: req.AccountID, store: st,
		log:  zerolog.New(quietLog{os.Stderr}).Level(zerolog.WarnLevel),
		jobs: make(chan func(), 1024), outbox: make(chan func(), 256), files: make(chan func(), 1024),
		ready: make(chan struct{}), safe: make(chan struct{}),
		members: map[int64]map[int64]bool{}, asked: map[int64]bool{}, pictures: map[int64]string{},
		waiting: map[int64][]chan struct{}{}, hidden: map[int64]bool{}, places: map[string]int64{},
		sent: map[string]bool{}, faces: map[int64]bool{}, turns: map[int64]*sync.Mutex{}, reload: make(chan struct{}, 1),
	}
	s.ctx, s.cancel = s.log.WithContext(ctx), cancel
	if s.chats, s.contacts, s.links, err = st.load(); err == nil {
		s.undescribed = map[int64]bool{}
		s.nicks, s.looks, err = st.loadLooks()
	}
	if err == nil {
		s.devices = sqlstore.NewWithDB(st.db, "sqlite3", waLog.Noop)
		err = s.devices.Upgrade(ctx)
	}
	if err != nil {
		cancel()
		_ = st.db.Close()
		return nil, fmt.Errorf("could not open the Messenger data: %w", err)
	}
	if raw, err := base64.StdEncoding.DecodeString(req.SessionBlob); err == nil && len(raw) > 0 {
		var saved savedSession
		if json.Unmarshal(raw, &saved) == nil && !saved.SignedOut {
			s.cookies, s.history = usableCookies(saved.Cookies), saved.History
		}
	}
	for _, line := range []chan func(){s.jobs, s.outbox, s.files, s.files, s.files} {
		go s.work(line)
	}
	return s, nil
}

func usableCookies(values map[cookies.MetaCookieName]string) *cookies.Cookies {
	c := &cookies.Cookies{Platform: types.Facebook}
	c.UpdateValues(values)
	if len(c.GetMissingCookieNames()) > 0 || c.GetUserID() == 0 {
		return nil
	}
	return c
}

func (s *session) work(line chan func()) {
	for {
		select {
		case <-s.ctx.Done():
			return
		case job := <-line:
			s.run(job)
		}
	}
}

func (s *session) run(job func()) {
	defer func() {
		if r := recover(); r != nil {
			// The value may quote message data, so only its type is logged.
			logf("a job failed: %T", r)
		}
	}()
	job()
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
	if s.me != 0 {
		msg["identity"] = strconv.FormatInt(s.me, 10)
	}
	send(msg)
}

func (s *session) fail(message string) {
	send(object{"type": "error", "message": message, "account_id": s.account})
}

func (s *session) save(saved savedSession) {
	raw, _ := json.Marshal(saved)
	send(object{"type": "session_save", "account_id": s.account, "data_base64": base64.StdEncoding.EncodeToString(raw)})
}

// saveLogin hands the current login to the app, which seals it.
func (s *session) saveLogin() {
	s.lock.Lock()
	c, history := s.cookies, s.history
	if s.client != nil {
		if fresh := s.client.GetCookies(); fresh.IsLoggedIn() {
			c = fresh
		}
	}
	s.lock.Unlock()
	if c != nil {
		s.save(savedSession{Cookies: c.GetAll(), History: history})
	}
}

// ---------------------------------------------------------------------------- signing in

func (s *session) start() {
	if s.cookies == nil {
		s.askLogin()
		return
	}
	go s.stayConnected(s.cookies)
}

func (s *session) askLogin() {
	send(object{
		"type": "auth_required", "method": "web_cookies", "url": loginPage, "account_id": s.account,
		"qr_data": nil, "message": "Sign in to Facebook in the window that opened",
	})
	s.status("awaiting_auth")
}

func (s *session) submitAuth(raw json.RawMessage) {
	var answer struct {
		Cookies map[cookies.MetaCookieName]string `json:"cookies"`
		Secret  string                            `json:"history_secret"`
	}
	_ = json.Unmarshal(raw, &answer)
	if answer.Secret != "" {
		go s.unlock(answer.Secret)
		return
	}
	c := usableCookies(answer.Cookies)
	if c == nil {
		s.fail("Facebook sign-in was not finished. Try again to reopen the sign-in window.")
		return
	}
	s.lock.Lock()
	busy := s.cookies != nil
	if !busy {
		s.cookies = c
	}
	s.lock.Unlock()
	if !busy {
		s.saveLogin()
		go s.stayConnected(c)
	}
}

func (s *session) signedOut() {
	s.save(savedSession{SignedOut: true})
	s.fail(expired)
	s.cancel()
}

// stayConnected loads Facebook's page data and holds the connection, starting over whenever that
// data stops being accepted.
func (s *session) stayConnected(c *cookies.Cookies) {
	failures := 0
	for s.ctx.Err() == nil {
		err := s.connectOnce(c)
		if s.ctx.Err() != nil {
			return
		}
		switch {
		case err == nil:
			failures = 0
			continue
		case errors.Is(err, httpclient.ErrTokenInvalidated):
			s.signedOut()
			return
		case errors.Is(err, httpclient.ErrChallengeRequired), errors.Is(err, httpclient.ErrCheckpointRequired),
			errors.Is(err, httpclient.ErrConsentRequired), errors.Is(err, httpclient.ErrAccountSuspended):
			s.fail(checkNeeded)
			return
		}
		failures++
		logf("connect attempt %d failed", failures)
		s.log.Warn().Err(err).Msg("could not connect")
		if failures == 5 {
			s.fail("Could not reach Facebook. Still trying.")
		}
		s.pause(min(time.Duration(1<<min(failures, 9))*time.Second, 5*time.Minute))
	}
}

func (s *session) pause(d time.Duration) bool {
	select {
	case <-time.After(d):
		return true
	case <-s.ctx.Done():
		return false
	}
}

// connectOnce returns nil when the page data has to be loaded again.
func (s *session) connectOnce(c *cookies.Cookies) error {
	ctx, stop := context.WithCancel(s.ctx)
	defer stop()
	client := messagix.NewClient(c, s.log, &messagix.Config{ClientSettings: exhttp.SensibleClientSettings})
	user, first, err := client.LoadMessagesPage(ctx)
	if err != nil {
		return err
	}
	select { // a request made for the connection being replaced
	case <-s.reload:
	default:
	}
	s.lock.Lock()
	s.client, s.me = client, user.GetFBID()
	s.lock.Unlock()
	client.SetEventHandler(func(ctx context.Context, evt any) { s.onPlain(client, first, evt) })
	defer func() {
		client.SetEventHandler(nil)
		client.Disconnect()
		s.lock.Lock()
		secure := s.secure
		s.client, s.secure = nil, nil
		s.ready, s.safe = reopened(s.ready), reopened(s.safe)
		s.lock.Unlock()
		if secure != nil {
			secure.Disconnect()
		}
	}()
	s.lastReload = time.Now()
	if !s.announced {
		s.announced = true
		s.event("account.connected", object{"identity": user.GetName()})
		if url := user.GetAvatarURL(); url != "" {
			s.queue(s.files, func() {
				if raw := s.fetchPicture(url); raw != nil {
					s.event("account.avatar", object{"avatar_data": dataURL(raw)})
				}
			})
		}
	}
	if err = client.Connect(ctx); err != nil {
		return err
	}
	select {
	case <-ctx.Done():
	case <-time.After(refreshEvery):
	case <-s.reload:
		// Reloading in a tight loop is the kind of thing that gets an account checked.
		s.pause(reloadGap - time.Since(s.lastReload))
	}
	return nil
}

func reopened(gate chan struct{}) chan struct{} {
	select {
	case <-gate:
		return make(chan struct{})
	default:
		return gate
	}
}

func opened(gate chan struct{}) {
	select {
	case <-gate:
	default:
		close(gate)
	}
}

func (s *session) askReload() {
	select {
	case s.reload <- struct{}{}:
	default:
	}
}

func (s *session) onPlain(client *messagix.Client, first *table.LSTable, raw any) {
	switch evt := raw.(type) {
	case *table.LSTable:
		s.queue(s.jobs, func() {
			s.onTable(evt, false)
			client.PostHandlePublishResponse(evt)
		})
	case *messagix.CookiesUpdatedEvent:
		s.saveLogin()
	case *messagix.ConnectedEvent:
		s.plainUp()
		go s.connectSecure(client)
		s.queue(s.jobs, func() { s.firstSync(client, first) })
	case *messagix.ReconnectedEvent:
		s.plainUp()
	case *messagix.TransientDisconnectEvent:
		s.lock.Lock()
		s.ready = reopened(s.ready)
		s.lock.Unlock()
		if errors.Is(evt.Err, messagix.ErrFatalSocketSyncError) {
			s.askReload()
		}
	case *messagix.PermanentErrorEvent:
		if websocket.CloseStatus(evt.Err) == dgw.CloseStatusUnauthorized {
			logf("the connection was refused, loading the page again")
		}
		s.askReload()
	}
}

func (s *session) plainUp() {
	s.lock.Lock()
	opened(s.ready)
	s.lock.Unlock()
	s.status("connected")
	s.dressed.Do(func() {
		go func() {
			if s.pause(4 * time.Second) { // the first tables come before
				s.refreshLooks()
			}
		}()
	})
}

// plain waits for the connection used by chats that are not encrypted.
func (s *session) plain() (*messagix.Client, error) {
	s.lock.Lock()
	gate := s.ready
	s.lock.Unlock()
	if !s.await(gate) {
		return nil, errors.New(notConnected)
	}
	s.lock.Lock()
	defer s.lock.Unlock()
	if s.client == nil {
		return nil, errors.New(notConnected)
	}
	return s.client, nil
}

func (s *session) await(gate chan struct{}) bool {
	select {
	case <-gate:
		return true
	case <-time.After(readyTimeout):
	case <-s.ctx.Done():
	}
	return false
}

// ------------------------------------------------------------------------------ requests

func (s *session) handle(req *request) {
	switch req.Type {
	case "submit_auth":
		s.submitAuth(req.Credentials)
	case "send_message":
		s.queue(s.outbox, func() { s.answer(req, func() (string, error) { return s.sendText(req) }) })
	case "send_attachment":
		s.queue(s.outbox, func() { s.answer(req, func() (string, error) { return s.sendFile(req) }) })
	case "mark_read":
		s.queue(s.outbox, func() { s.markRead(req) })
	case "download_media":
		s.queue(s.files, func() { s.download(req) })
	case "fetch_avatar":
		if id, err := strconv.ParseInt(req.chat(), 10, 64); err == nil {
			s.queue(s.files, func() { s.deliverPicture(id, true) })
		}
	case "sync_chat":
		// Waiting for the answer must not hold up the line that processes it.
		go s.syncChat(req.chat())
	case "sync_history":
		send(object{"type": "ok", "request_id": nil})
	case "revoke_session":
		go s.revoke()
	}
}

func (s *session) answer(req *request, job func() (string, error)) {
	id, err := "", errors.New("This message could not be sent")
	func() {
		defer func() {
			if r := recover(); r != nil {
				logf("sending failed: %T", r)
			}
		}()
		id, err = job()
	}()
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
	const hint = " Check Meta Accounts Center, Password and security, Where you’re logged in."
	result := func(status, message string) {
		send(object{"type": "session_revoked", "account_id": s.account, "status": status, "message": message + hint})
	}
	s.lock.Lock()
	client, secure := s.client, s.secure
	s.lock.Unlock()
	if client == nil {
		result("failed", "This account is not connected.")
		return
	}
	ctx, cancel := context.WithTimeout(s.ctx, 25*time.Second)
	defer cancel()
	if secure != nil && secure.IsConnected() {
		if err := secure.Logout(ctx); err != nil {
			logf("the encrypted device could not be removed")
		}
	}
	if err := client.Facebook.Logout(ctx); err != nil {
		result("failed", "Facebook did not receive the sign-out request.")
		return
	}
	result("requested", "Facebook received the sign-out request.")
	s.cancel()
}

func (s *session) shutdown() {
	s.cancel()
	s.lock.Lock()
	client, secure := s.client, s.secure
	s.lock.Unlock()
	if secure != nil {
		secure.Disconnect()
	}
	if client != nil {
		client.SetEventHandler(nil)
		client.Disconnect()
	}
	_ = s.store.db.Close()
}

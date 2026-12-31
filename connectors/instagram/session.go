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

	"github.com/rs/zerolog"
	"go.mau.fi/util/exhttp"

	"go.mau.fi/mautrix-meta/pkg/instameow"
	"go.mau.fi/mautrix-meta/pkg/instameow/slidetypes"
	"go.mau.fi/mautrix-meta/pkg/messagix/cookies"
	"go.mau.fi/mautrix-meta/pkg/messagix/dgw"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
)

const (
	notConnected = "Instagram is not connected"
	expired      = "Your Instagram login is no longer valid. Remove this account and sign in again."
	checkNeeded  = "Instagram wants you to confirm something first. Open instagram.com in your browser, follow the steps there, then reconnect this account."
	loginPage    = "https://www.instagram.com/accounts/login/"

	readyTimeout = 30 * time.Second
	saveEvery    = 3 * time.Hour
)

// network is what is used of Instagram's client; tests put their own in its place.
type network interface {
	LoadIndex(context.Context) (*types.PolarisViewer, *slidetypes.Mailbox, error)
	Connect(context.Context)
	Logout(context.Context) error
	GetOwnFBID() int64
	GetCookies() *cookies.Cookies
	PaginateMailbox(context.Context, *slidetypes.PaginateMailboxRequest) (*slidetypes.PaginateMailboxResponse, error)
	GetThread(context.Context, *slidetypes.GetThreadInfoRequest) (*slidetypes.ThreadInfoResponse, error)
	PaginateMessages(context.Context, *slidetypes.PaginateMessagesRequest) (*slidetypes.PaginateMessagesResponse, error)
	SendMessage(context.Context, *slidetypes.SendTextRequest) (*slidetypes.SendTextResponse, error)
	SendMedia(context.Context, *slidetypes.SendMediaRequest) (*slidetypes.SendMediaResponse, error)
	MarkRead(context.Context, *slidetypes.MarkReadRequest) (*slidetypes.MarkReadResponse, error)
	MarkReadValidation(context.Context, *slidetypes.MarkReadRequest) (*slidetypes.MarkReadValidationResponse, error)
	Upload(context.Context, int64, *httpclient.MercuryUploadMedia) (int64, error)
}

type website struct{ *instameow.Client }

func (w website) Upload(ctx context.Context, thread int64, media *httpclient.MercuryUploadMedia) (int64, error) {
	id, err := w.GetHTTP().SendInstagramRUploadRequest(ctx, media)
	if err == nil && id != 0 {
		return id, nil
	}
	// Some accounts only have the older way.
	resp, err := w.GetHTTP().SendMercuryUploadRequest(ctx, thread, media)
	if err != nil {
		return 0, err
	}
	if resp.Payload.RealMetadata == nil || resp.Payload.RealMetadata.GetFbId() == 0 {
		return 0, errRejected
	}
	return resp.Payload.RealMetadata.GetFbId(), nil
}

var dial = func(c *cookies.Cookies, log zerolog.Logger, handler instameow.EventHandler) network {
	return website{instameow.NewClient(instameow.ClientParams{
		Cookies: c, Log: log, Settings: exhttp.SensibleClientSettings, EventHandler: handler, DisableTyping: true,
	})}
}

type savedSession struct {
	Cookies   map[cookies.MetaCookieName]string `json:"cookies,omitempty"`
	SignedOut bool                              `json:"signed_out,omitempty"`
}

type session struct {
	account string
	log     zerolog.Logger
	ctx     context.Context
	cancel  context.CancelFunc
	store   *store
	running sync.WaitGroup // everything that uses the store

	// jobs change the state below, one after another; sends and downloads have their own lines.
	jobs   chan func()
	outbox chan func()
	files  chan func()

	themed   sync.Once  // dressAll
	lock     sync.Mutex // guards everything below
	cookies  *cookies.Cookies
	client   network
	ready    chan struct{} // closed while requests can be made
	me       int64
	chats    map[string]chat
	people   map[int64]person
	told     map[string]string      // chat -> title the app was given in this run
	dressed  map[string]time.Time   // chat -> when its theme was read in this run
	pictures map[string]string      // chat -> picture already delivered
	faces    map[int64]bool         // people whose picture was fetched in this run
	mine     map[string]string      // number given to a message sent from here -> its id, once known
	turns    map[string]*sync.Mutex // one page of a chat at a time
	greeted  bool
}

func newSession(req *request) (*session, error) {
	dir := filepath.Join(os.Getenv("SHUTTLE_DATA_DIR"), "connectors", "instagram", req.AccountID)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	var given struct {
		Key      []byte `json:"database_encryption_key"`
		Previous []byte `json:"database_encryption_key_previous"`
	}
	_ = json.Unmarshal(req.Credentials, &given)
	st, err := openStore(filepath.Join(dir, "instagram.db"), given.Key, given.Previous)
	if err != nil {
		return nil, fmt.Errorf("could not open the Instagram data: %w", err)
	}
	send(object{"type": "database_key_current", "account_id": req.AccountID})
	s := &session{
		account: req.AccountID, store: st, log: zerolog.New(quietLog{os.Stderr}).Level(zerolog.WarnLevel),
		jobs: make(chan func(), 1024), outbox: make(chan func(), 256), files: make(chan func(), 1024),
		ready: make(chan struct{}), told: map[string]string{}, dressed: map[string]time.Time{}, pictures: map[string]string{},
		faces: map[int64]bool{}, mine: map[string]string{}, turns: map[string]*sync.Mutex{},
	}
	if s.chats, s.people, err = st.load(); err != nil {
		_ = st.db.Close()
		return nil, fmt.Errorf("could not open the Instagram data: %w", err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	s.ctx, s.cancel = s.log.WithContext(ctx), cancel
	if raw, err := base64.StdEncoding.DecodeString(req.SessionBlob); err == nil && len(raw) > 0 {
		var saved savedSession
		if json.Unmarshal(raw, &saved) == nil && !saved.SignedOut {
			s.cookies = usableCookies(saved.Cookies)
		}
	}
	for _, line := range []chan func(){s.jobs, s.outbox, s.files, s.files, s.files} {
		s.running.Go(func() { s.work(line) })
	}
	return s, nil
}

func usableCookies(values map[cookies.MetaCookieName]string) *cookies.Cookies {
	c := &cookies.Cookies{Platform: types.Instagram}
	c.UpdateValues(values)
	if len(c.GetMissingCookieNames()) > 0 {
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

// wait runs something on the jobs line and returns when it is done.
func (s *session) wait(job func()) {
	done := make(chan struct{})
	s.queue(s.jobs, func() { defer close(done); job() })
	select {
	case <-done:
	case <-s.ctx.Done():
	}
}

func (s *session) event(name string, payload object) {
	send(object{"type": "event", "event": name, "account_id": s.account, "payload": payload})
}

func (s *session) status(status string) {
	msg := object{"type": "status", "account_id": s.account, "status": status, "identity": nil}
	if me := s.own(); me != 0 {
		msg["identity"] = strconv.FormatInt(me, 10)
	}
	send(msg)
}

func (s *session) own() int64 {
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

// saveLogin hands the login to the app, which seals it. Instagram renews its cookies as it goes.
func (s *session) saveLogin(c *cookies.Cookies) {
	if c.IsLoggedIn() {
		s.save(savedSession{Cookies: c.GetAll()})
	}
}

func (s *session) pause(d time.Duration) bool { return rest(s.ctx, d) }

func rest(ctx context.Context, d time.Duration) bool {
	select {
	case <-time.After(d):
		return true
	case <-ctx.Done():
		return false
	}
}

// ---------------------------------------------------------------------------- signing in

func (s *session) start() {
	if s.cookies == nil {
		send(object{
			"type": "auth_required", "method": "web_cookies", "url": loginPage, "account_id": s.account,
			"qr_data": nil, "message": "Sign in to Instagram in the window that opened",
		})
		s.status("awaiting_auth")
		return
	}
	s.running.Go(func() { s.stayConnected(s.cookies) })
}

func (s *session) submitAuth(raw json.RawMessage) {
	var answer struct {
		Cookies map[cookies.MetaCookieName]string `json:"cookies"`
	}
	_ = json.Unmarshal(raw, &answer)
	c := usableCookies(answer.Cookies)
	if c == nil {
		s.fail("Instagram sign-in was not finished. Try again to reopen the sign-in window.")
		return
	}
	s.lock.Lock()
	busy := s.cookies != nil
	if !busy {
		s.cookies = c
	}
	s.lock.Unlock()
	if !busy {
		s.saveLogin(c)
		s.running.Go(func() { s.stayConnected(c) })
	}
}

func needsOwner(err error) bool {
	return errors.Is(err, httpclient.ErrChallengeRequired) || errors.Is(err, httpclient.ErrCheckpointRequired) ||
		errors.Is(err, httpclient.ErrConsentRequired) || errors.Is(err, httpclient.ErrAccountSuspended)
}

func (s *session) stayConnected(c *cookies.Cookies) {
	failures := 0
	for s.ctx.Err() == nil {
		began := time.Now()
		err := s.connectOnce(c)
		if s.ctx.Err() != nil {
			return
		}
		if errors.Is(err, httpclient.ErrTokenInvalidated) {
			s.save(savedSession{SignedOut: true})
			s.fail(expired)
			return
		} else if needsOwner(err) {
			s.fail(checkNeeded)
			return
		}
		if time.Since(began) > 10*time.Minute {
			failures = 0
		}
		failures++
		logf("connection attempt %d ended: %T", failures, err)
		if failures == 5 {
			s.fail("Could not reach Instagram. Still trying.")
		}
		s.pause(min(time.Duration(1<<min(failures+1, 9))*time.Second, 5*time.Minute))
	}
}

// link is one connection: why it ended, and whether the chat list has to be read again.
type link struct {
	lock  sync.Mutex
	err   error
	again bool
	stop  context.CancelFunc
}

func (l *link) end(err error) error {
	l.lock.Lock()
	defer l.lock.Unlock()
	if l.err == nil {
		l.err = err
	}
	l.stop()
	return err
}

func (l *link) take() (again bool, err error) {
	l.lock.Lock()
	defer l.lock.Unlock()
	again, l.again = l.again, false
	return again, l.err
}

var errEnded = errors.New("the connection ended")

// connectOnce loads Instagram's page, reads what was missed and holds the live connection.
func (s *session) connectOnce(c *cookies.Cookies) error {
	ctx, stop := context.WithCancel(s.ctx)
	defer stop()
	l := &link{stop: stop}
	var client network
	client = dial(c, s.log, func(_ context.Context, evt slidetypes.ClientEvent) error {
		return s.onEvent(client, l, evt)
	})
	defer func() {
		s.lock.Lock()
		s.client, s.ready = nil, reopened(s.ready)
		s.lock.Unlock()
	}()
	began := false
	for {
		loading, done := context.WithTimeout(ctx, 2*time.Minute)
		viewer, mailbox, err := client.LoadIndex(loading)
		done()
		if err != nil {
			return err
		}
		me := client.GetOwnFBID()
		if me == 0 {
			return errors.New("Instagram did not say whose page this is")
		}
		s.lock.Lock()
		s.client, s.me = client, me
		opened(s.ready)
		s.lock.Unlock()
		s.saveLogin(client.GetCookies())
		if !began {
			began = true
			s.greet(viewer)
			s.running.Go(func() { s.keepUp(ctx, client) })
		}
		s.beside(func() { s.catchUp(ctx, client, mailbox) })
		s.themed.Do(func() { s.beside(func() { s.dressAll(client) }) })
		client.Connect(ctx)
		again, err := l.take()
		if err != nil {
			return err
		} else if ctx.Err() != nil || !again {
			return errEnded
		} else if !rest(ctx, 5*time.Second) {
			return errEnded
		}
	}
}

// onEvent must return quickly: the connection waits for it.
func (s *session) onEvent(client network, l *link, raw slidetypes.ClientEvent) error {
	switch evt := raw.(type) {
	case *slidetypes.Connected:
		s.status("connected")
	case *slidetypes.Disconnected:
		// The library tries again on its own, except where that cannot help.
		if dgw.IsUnauthorized(evt.Error) || errors.Is(evt.Error, instameow.ErrMainStreamRejected) ||
			errors.Is(evt.Error, instameow.ErrMainStreamClosed) && evt.FailureCount > 5 {
			return l.end(errEnded)
		}
	case *slidetypes.ResnapshotRequired:
		l.lock.Lock()
		l.again = true
		l.lock.Unlock()
	case *slidetypes.AuthError:
		_ = l.end(evt.Error)
	case *slidetypes.Delta:
		s.queue(s.jobs, func() { s.onDelta(client, evt) })
	}
	return nil
}

// keepUp saves the login and removes messages whose time is up.
func (s *session) keepUp(ctx context.Context, client network) {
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
			s.saveLogin(client.GetCookies())
		}
	}
}

func (s *session) greet(viewer *types.PolarisViewer) {
	s.lock.Lock()
	again := s.greeted
	s.greeted = true
	s.lock.Unlock()
	if again || viewer == nil {
		return
	}
	s.know(s.own(), func(p *person) {
		p.Name, p.Username = firstOf(viewer.GetName(), p.Name), firstOf(viewer.GetUsername(), p.Username)
	})
	if name := firstOf(viewer.GetUsername(), viewer.GetName()); name != "" {
		s.event("account.connected", object{"identity": name})
	}
	if address := viewer.GetAvatarURL(); address != "" {
		s.queue(s.files, func() {
			if raw := s.fetchPicture(address); raw != nil {
				s.event("account.avatar", object{"avatar_data": dataURL(raw)})
			}
		})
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

func opened(gate chan struct{}) {
	select {
	case <-gate:
	default:
		close(gate)
	}
}

// connected waits until requests can be made.
func (s *session) connected() (network, error) {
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
		s.queue(s.outbox, func() { s.markRead(req.chat()) })
	case "download_media":
		s.queue(s.files, func() { s.download(req) })
	case "fetch_avatar":
		s.queue(s.files, func() { s.deliverPicture(req.chat(), true) })
	case "sync_chat":
		s.beside(func() { s.readOlder(req.chat()) })
	case "sync_history":
		send(object{"type": "ok", "request_id": nil})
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
	const hint = " Check Meta Accounts Center, Password and security, Where you’re logged in."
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
	// The connection must not report the end of this login as a fault.
	s.cancel()
	if err := client.Logout(ctx); err != nil {
		result("failed", "Instagram did not receive the sign-out request.")
		return
	}
	result("requested", "Instagram received the sign-out request.")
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

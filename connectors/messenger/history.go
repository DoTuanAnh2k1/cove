package main

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"regexp"
	"slices"
	"strings"
	"time"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waArmadilloBackupMessage"
	"go.mau.fi/whatsmeow/proto/waCommon"
	"go.mau.fi/whatsmeow/proto/waConsumerApplication"
	"go.mau.fi/whatsmeow/proto/waMsgApplication"
	wa "go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"

	"go.mau.fi/mautrix-meta/pkg/messagix/securehistory"
)

// Encrypted chats keep their past in a backup that only the account's PIN (or its 40-character
// recovery code) opens. Once opened, this app has its own key to it.

const (
	historyLocked = "locked" // a backup exists and waits for the PIN
	historyOpen   = "open"
	historyNone   = "none" // the account has no backup

	archivePage = 40
	openingRead = 20 // chats read right after unlocking
)

var (
	pinShape  = regexp.MustCompile(`^[0-9]{6}$`)
	codeShape = regexp.MustCompile(`^[0-9A-Za-z]{40}$`)
	codeGaps  = strings.NewReplacer(" ", "", "-", "", "\t", "", "\n", "", "\r", "")
)

func (s *session) archive() *securehistory.Device {
	s.lock.Lock()
	defer s.lock.Unlock()
	if s.history != nil && s.history.ID != "" {
		return s.history
	}
	return nil
}

// keepHistory stores the key to the backup with the login, which the app keeps sealed.
func (s *session) keepHistory(device *securehistory.Device) {
	s.lock.Lock()
	s.history = device
	s.lock.Unlock()
	s.saveLogin()
}

// tellHistory reports whether the backup is open. A chat is named when it was just opened, which
// is also how the app learns that it is an encrypted one.
func (s *session) tellHistory(problem string, about ...int64) {
	s.lock.Lock()
	state := s.historyState
	s.lock.Unlock()
	if state == "" && problem == "" && about == nil {
		return
	}
	payload := object{"state": state}
	if problem != "" {
		payload["error"] = problem
	}
	if about != nil {
		payload["remote_id"] = key(about[0])
	}
	s.event("history.state", payload)
}

func (s *session) setHistory(state, problem string) {
	s.lock.Lock()
	s.historyState = state
	s.lock.Unlock()
	s.tellHistory(problem)
}

// checkHistory finds out whether there is a backup to open. Asking costs no PIN attempt.
func (s *session) checkHistory() {
	if s.archive() != nil {
		s.setHistory(historyOpen, "")
		return
	}
	client, err := s.plain()
	if err != nil {
		return
	}
	_, err = client.GetSecureHistoryClient().GetBackup(s.ctx)
	switch {
	case errors.Is(err, securehistory.ErrNoBackup):
		s.setHistory(historyNone, "")
	case err != nil:
		logf("the encrypted history could not be looked up")
	default:
		s.setHistory(historyLocked, "")
	}
}

func (s *session) unlock(secret string) {
	if !s.unlocking.TryLock() {
		return
	}
	defer s.unlocking.Unlock()
	if s.archive() == nil {
		if err := s.openArchive(codeGaps.Replace(secret)); err != nil {
			s.tellHistory(err.Error())
			return
		}
	}
	s.setHistory(historyOpen, "")
	s.readRecent()
}

func (s *session) openArchive(secret string) error {
	isPIN := pinShape.MatchString(secret)
	if !isPIN && !codeShape.MatchString(secret) {
		return errors.New("Enter your 6-digit PIN or your 40-character recovery code")
	}
	secure, err := s.encrypted()
	if err != nil {
		return err
	}
	client, err := s.plain()
	if err != nil {
		return err
	}
	ctx, cancel := context.WithTimeout(s.ctx, 90*time.Second)
	defer cancel()
	past := client.GetSecureHistoryClient()

	s.lock.Lock()
	waiting := s.history
	s.lock.Unlock()
	if waiting != nil && waiting.Enrollment != nil {
		// The answer to an earlier registration was lost; repeating it needs no PIN attempt.
		if device, err := past.AddDevice(ctx, &securehistory.Enrollment{Device: waiting, Info: waiting.Enrollment}); err == nil {
			s.keepHistory(device)
			return nil
		} else if refused := (*securehistory.EnrollmentError)(nil); !errors.As(err, &refused) {
			return errors.New("Messenger did not answer. Try again")
		}
		s.keepHistory(nil)
	}

	backup, err := past.GetBackup(ctx)
	if errors.Is(err, securehistory.ErrNoBackup) {
		return errors.New("This account has no backup of its encrypted chats")
	} else if err != nil {
		return errors.New("Messenger did not answer. Try again")
	}
	code := []byte(secret)
	if isPIN {
		recovery, err := past.RecoverPIN(ctx, backup, secret)
		if err != nil {
			return pinProblem(err)
		}
		code = recovery.Code
	}
	const failed = "Your older messages could not be opened. Try again later"
	virtual, err := past.GetVirtualDevice(ctx, backup, s.me, code)
	if err != nil {
		logf("the history key was not found")
		if !isPIN {
			return errors.New("Messenger did not accept this recovery code")
		}
		return errors.New(failed)
	}
	epochs, err := virtual.DeriveEpochs()
	if err != nil {
		logf("the history keys could not be read")
		return errors.New(failed)
	}
	enrollment, err := virtual.PrepareDevice(backup.ID, past.RegistrationID, secure.Store.IdentityKey, epochs)
	if err != nil {
		logf("the history registration could not be prepared")
		return errors.New(failed)
	}
	enrollment.Device.Enrollment = enrollment.Info
	s.keepHistory(enrollment.Device)
	device, err := past.AddDevice(ctx, enrollment)
	if err != nil {
		if refused := (*securehistory.EnrollmentError)(nil); errors.As(err, &refused) {
			s.keepHistory(nil)
		}
		logf("the history registration was not accepted: %T", err)
		return errors.New(failed)
	}
	s.keepHistory(device)
	return nil
}

func pinProblem(err error) error {
	var refused *securehistory.RecoveryError
	switch {
	case errors.Is(err, securehistory.ErrNoPINBackup):
		return errors.New("This account has no PIN. Enter its 40-character recovery code instead")
	case errors.Is(err, securehistory.ErrRecoveryUnavailable):
		return errors.New("Messenger does not allow opening older messages from this login right now")
	case errors.As(err, &refused) && refused.AttemptsRemaining != nil:
		left := *refused.AttemptsRemaining
		if left == 0 {
			return errors.New("No PIN attempts are left. Open Messenger on your phone to reset the PIN")
		}
		return fmt.Errorf("Wrong PIN. Attempts left: %d", left)
	}
	return errors.New("Messenger did not accept the PIN")
}

// readRecent fills the newest encrypted chats, so that they are not empty before being opened.
func (s *session) readRecent() {
	s.lock.Lock()
	var recent []chat
	for _, c := range s.chats {
		if c.Encrypted && !s.hidden[c.ID] {
			recent = append(recent, *c)
		}
	}
	s.lock.Unlock()
	slices.SortFunc(recent, func(a, b chat) int { return cmp.Compare(b.LastMS, a.LastMS) })
	for _, c := range recent[:min(len(recent), openingRead)] {
		if c.ArchiveMS == 0 && !c.ArchiveDone {
			s.readArchive(c)
			s.synced(c.ID)
			if !s.pause(time.Second) {
				return
			}
		}
	}
}

// readArchive stores the next older page of an encrypted chat.
func (s *session) readArchive(c chat) {
	device := s.archive()
	client, err := s.plain()
	if device == nil || err != nil {
		return
	}
	before := c.ArchiveMS
	if before == 0 {
		before = time.Now().Add(time.Minute).UnixMilli()
	}
	ctx, cancel := context.WithTimeout(s.ctx, 40*time.Second)
	defer cancel()
	page, err := client.GetSecureHistoryClient().FetchMessages(ctx, device, key(c.ID), true, before, archivePage)
	switch {
	case errors.Is(err, securehistory.ErrArchiveThreadNotFound):
		s.edit(c.ID, func(c *chat) { c.ArchiveDone = true })
		return
	case errors.Is(err, securehistory.ErrArchiveDeleted), errors.Is(err, securehistory.ErrArchiveBackupMismatch):
		s.keepHistory(nil)
		s.setHistory(historyLocked, "")
		return
	case err != nil:
		logf("a page of encrypted history could not be fetched: %T", err)
		return
	}
	if page.Epochs != nil && len(page.Epochs.Edges) > 0 {
		s.epochs.Lock()
		if current := s.archive(); current != nil && current.ID == device.ID {
			if device, err = current.WithEpochs(page.Epochs); err == nil {
				s.keepHistory(device)
			}
		}
		s.epochs.Unlock()
		if err != nil {
			logf("the keys of older messages could not be read")
			return
		}
	}
	messages := page.Decrypt(ctx, device, key(c.ID), s.me, c.Group)
	slices.SortFunc(messages, func(a, b *securehistory.DecryptedMessage) int {
		return cmp.Compare(a.Message.TimestampMS, b.Message.TimestampMS)
	})
	stored := make(chan struct{})
	s.queue(s.jobs, func() {
		defer close(stored)
		for _, m := range messages {
			s.run(func() { s.readArchived(c, m) })
		}
		next := page.Range.Before
		s.edit(c.ID, func(c *chat) {
			c.ArchiveMS = next
			c.ArchiveDone = !*page.Range.HasMoreBefore || next >= before
		})
	})
	select {
	case <-stored:
	case <-s.ctx.Done():
	}
}

// archived is one stored message in the form live ones arrive in; nil for anything else.
func archived(c chat, m *waArmadilloBackupMessage.BackupMessage, ms int64) *events.FBMessage {
	raw := m.GetEncryptedTransportMessage()
	who, id := m.GetMetadata().GetSenderID(), m.GetMetadata().GetMessageID()
	if len(raw) == 0 || who == "" || id == "" {
		return nil
	}
	var application waMsgApplication.MessageApplication
	if proto.Unmarshal(raw, &application) != nil {
		return nil
	}
	evt, err := whatsmeow.DecodeFBApplication(&application)
	if err != nil {
		return nil
	}
	evt.Info.ID, evt.Info.Timestamp = id, time.UnixMilli(ms)
	evt.Info.Chat, evt.Info.IsGroup = c.jid(), c.Group
	evt.Info.Sender = wa.NewJID(who, wa.MessengerServer)
	return &evt
}

// readArchived stores one old message with the edits and reactions kept beside it.
func (s *session) readArchived(c chat, m *securehistory.DecryptedMessage) {
	evt := archived(c, m.Message.Message, m.Message.TimestampMS)
	if evt == nil {
		return
	}
	type mark struct {
		emoji string
		ms    int64
	}
	marks := map[int64]mark{}
	var words *waCommon.MessageText
	var wordsMS int64
	for _, extra := range m.Supplementals {
		if extra == nil {
			continue
		}
		ms := extra.Message.GetMetadata().GetTimestampMS()
		more := archived(c, extra.Message, ms)
		if more == nil {
			continue
		}
		app, _ := more.Message.(*waConsumerApplication.ConsumerApplication)
		content, sender := app.GetPayload().GetContent(), chatOf(more.Info.Sender)
		if target := app.GetPayload().GetApplicationData().GetRevoke(); target != nil && about(target.GetKey(), evt) {
			return // taken back by its sender
		}
		if r := content.GetReactionMessage(); r != nil && about(r.GetKey(), evt) && ms >= marks[sender].ms {
			marks[sender] = mark{r.GetText(), ms}
		}
		if e := content.GetEditMessage(); e != nil && about(e.GetKey(), evt) && sender == chatOf(evt.Info.Sender) && ms >= wordsMS {
			words, wordsMS = e.GetMessage(), ms
		}
	}
	parts := s.contents(evt)
	if parts == nil {
		return
	}
	if words != nil {
		parts[0].text = s.words(words)
	}
	paths := map[string]string{}
	for _, a := range m.Attachments {
		if a.ObjectID != "" && a.URL != "" {
			paths[a.ObjectID] = a.URL
		}
	}
	for _, p := range parts {
		if p.file != nil {
			// The path inside the message is from when it was sent, and has expired since.
			p.file.Path = paths[p.file.Object]
		}
	}
	s.deliver(c.ID, evt.Info.ID, chatOf(evt.Info.Sender), m.Message.TimestampMS, true, s.quoted(c.ID, evt), parts)
	for who, r := range marks {
		if r.emoji != "" {
			s.react(c.ID, evt.Info.ID, who, r.emoji, r.ms, true)
		}
	}
}

// about tells whether something kept beside a message is meant for it.
func about(k *waCommon.MessageKey, evt *events.FBMessage) bool {
	return k.GetID() == "" || k.GetID() == evt.Info.ID
}

// freshPath asks for a new address of an old file whose address expired.
func (s *session) freshPath(messageID string, ref *mediaRef) string {
	device := s.archive()
	client, err := s.plain()
	if device == nil || err != nil || ref.Object == "" || ref.Chat == 0 {
		return ""
	}
	path, err := client.GetSecureHistoryClient().ResignAttachmentPath(
		s.ctx, device, key(ref.Chat), messageOf(messageID), ref.Object, ref.WAType, time.UnixMilli(ref.MS))
	if err != nil {
		return ""
	}
	return path
}

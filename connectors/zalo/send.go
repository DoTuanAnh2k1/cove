package main

import (
	"context"
	"encoding/base64"
	"errors"
	"mime"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"
	"unicode"

	zca "github.com/panoti/zca-go"
	"github.com/panoti/zca-go/model"
)

var (
	errRejected  = errors.New("Zalo did not accept this message")
	errUncertain = errors.New("Zalo did not confirm this message. Check the chat before sending it again")
)

func (s *session) sendText(req *request) (string, error) {
	content := model.MessageContent{Msg: req.Text}
	if req.ReplyToID != "" {
		m := s.store.message(req.chat(), req.ReplyToID)
		if m == nil || m.Quote.MsgID == "" {
			return "", errors.New("Zalo cannot reply to this message. Send it without the reply")
		}
		content.Quote = &m.Quote
	}
	return s.transmit(req.chat(), content, 45*time.Second)
}

func (s *session) sendFile(req *request) (string, error) {
	file, err := readFile(req)
	if err != nil {
		return "", err
	}
	return s.transmit(req.chat(), model.MessageContent{Msg: req.Caption, Attachments: []model.AttachmentSource{file}}, 10*time.Minute)
}

// transmit sends once. It is never repeated here: a message without an answer may have arrived.
func (s *session) transmit(key string, content model.MessageContent, wait time.Duration) (string, error) {
	client, err := s.connected()
	if err != nil {
		return "", err
	}
	id, kind := thread(key)
	ctx, cancel := context.WithTimeout(s.ctx, wait)
	defer cancel()
	s.lock.Lock()
	s.sending++
	s.lock.Unlock()
	var main model.ID
	defer func() { s.letGo(main) }()
	resp, err := client.SendMessage(ctx, content, id, kind)
	// A caption that Zalo cannot put on the file becomes a message of its own, and shows up as one.
	if len(resp.Attachments) > 0 {
		main = resp.Attachments[0].MsgID
	} else if resp.Message != nil && len(content.Attachments) == 0 {
		main = resp.Message.MsgID
	}
	if main != "" {
		return string(main), nil
	}
	return "", problem(err)
}

func problem(err error) error {
	var refused *zca.APIError
	var network net.Error
	switch {
	case err == nil:
		return errUncertain
	case errors.As(err, &refused):
		logf("a message was refused with status %d, code %d", refused.Status, refused.Code)
		return errRejected
	case errors.Is(err, zca.ErrNotListening), errors.Is(err, zca.ErrDisconnected):
		return errors.New(notConnected)
	case errors.Is(err, context.DeadlineExceeded), errors.Is(err, context.Canceled), errors.As(err, &network):
		return errUncertain
	}
	// What is left was refused before anything was sent, such as a kind of file Zalo does not take.
	text := []rune(strings.TrimPrefix(err.Error(), "zalo: "))
	if len(text) == 0 {
		return errRejected
	}
	text[0] = unicode.ToUpper(text[0])
	return errors.New(string(text))
}

func readFile(req *request) (file model.AttachmentSource, err error) {
	file.Name = req.Filename
	if req.DataBase64 != "" {
		file.Data, err = base64.StdEncoding.DecodeString(req.DataBase64)
	} else if req.Path != "" {
		file.Data, err = os.ReadFile(req.Path)
		file.Name = firstOf(file.Name, filepath.Base(req.Path))
	}
	if err != nil || len(file.Data) == 0 {
		return file, errors.New("This file could not be read")
	}
	file.Name = firstOf(file.Name, "file")
	if filepath.Ext(file.Name) == "" {
		// Zalo tells a picture from a file by the ending of its name.
		kind, _, _ := mime.ParseMediaType(firstOf(req.Mime, http.DetectContentType(file.Data)))
		file.Name += extensions[kind]
	}
	return file, nil
}

// markRead tells the others that their messages were read. The app asks for it only when the
// owner lets others see that.
func (s *session) markRead(key string) {
	c, known := s.chat(key)
	if !known || c.LastMS <= c.ReadMS {
		return
	}
	client, err := s.connected()
	if err != nil {
		return
	}
	id, kind := thread(key)
	unread := s.store.unread(key, client.GetOwnID(), c.ReadMS, 50)
	s.edit(key, func(at *chat) { at.ReadMS = max(at.ReadMS, c.LastMS) })
	refs := make([]model.MessageRef, 0, len(unread))
	for _, m := range unread {
		to := client.GetOwnID()
		if kind == model.ThreadGroup {
			to = id
		}
		refs = append(refs, model.MessageRef{
			MsgID: m.Quote.MsgID, CliMsgID: m.Quote.CliMsgID, UIDFrom: m.Quote.UIDFrom, IDTo: to, MsgType: m.Quote.MsgType,
		})
	}
	if len(refs) == 0 {
		return
	}
	ctx, cancel := context.WithTimeout(s.ctx, 20*time.Second)
	defer cancel()
	if err = client.SendSeenEvent(ctx, refs, kind); err != nil {
		logf("a chat could not be marked as read: %T", err)
	}
}

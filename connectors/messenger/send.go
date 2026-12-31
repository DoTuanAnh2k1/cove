package main

import (
	"bytes"
	"context"
	"encoding/base64"
	"errors"
	"image"
	_ "image/gif"
	_ "image/jpeg"
	_ "image/png"
	"mime"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"time"

	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/methods"
	"go.mau.fi/mautrix-meta/pkg/messagix/socket"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
)

var (
	errRejected  = errors.New("Facebook did not accept this message")
	errUncertain = errors.New("Facebook did not confirm this message. Check the chat before sending it again")
)

type outgoing struct {
	name, mime, kind string
	raw              []byte
	width, height    int
}

func (s *session) target(req *request) (chat, error) {
	id, err := strconv.ParseInt(req.chat(), 10, 64)
	if err != nil {
		return chat{}, errors.New("This chat is not on Messenger")
	}
	c, _ := s.chat(id)
	return c, nil
}

func (s *session) sendText(req *request) (string, error) {
	c, err := s.target(req)
	if err != nil {
		return "", err
	}
	if c.Encrypted {
		return s.sendSecure(c, req, req.Text, nil)
	}
	return s.sendPlain(c, req, req.Text, 0)
}

func (s *session) sendFile(req *request) (string, error) {
	c, err := s.target(req)
	if err != nil {
		return "", err
	}
	file, err := readFile(req)
	if err != nil {
		return "", err
	}
	if c.Encrypted {
		return s.sendSecure(c, req, req.Caption, file)
	}
	upload := func() (int64, error) {
		client, err := s.plain()
		if err != nil {
			return 0, err
		}
		ctx, cancel := context.WithTimeout(s.ctx, 10*time.Minute)
		defer cancel()
		resp, err := client.GetHTTP().SendMercuryUploadRequest(ctx, c.ID, &httpclient.MercuryUploadMedia{
			Filename: file.name, MimeType: file.mime, MediaData: file.raw,
		})
		if err != nil {
			return 0, err
		}
		if resp.Payload.RealMetadata == nil || resp.Payload.RealMetadata.GetFbId() == 0 {
			return 0, errRejected
		}
		return resp.Payload.RealMetadata.GetFbId(), nil
	}
	attachment, err := upload()
	if errors.Is(err, types.ErrPleaseReloadPage) {
		s.askReload()
		return "", errors.New("Messenger is reconnecting. Send this file again in a few minutes")
	} else if err != nil {
		logf("an upload failed: %T", err)
		return "", errors.New("Facebook did not accept this file")
	}
	return s.sendPlain(c, req, req.Caption, attachment)
}

func readFile(req *request) (*outgoing, error) {
	f := &outgoing{name: req.Filename, mime: req.Mime}
	var err error
	if req.DataBase64 != "" {
		f.raw, err = base64.StdEncoding.DecodeString(req.DataBase64)
	} else if req.Path != "" {
		f.raw, err = os.ReadFile(req.Path)
		f.name = firstOf(f.name, filepath.Base(req.Path))
	}
	if err != nil || len(f.raw) == 0 {
		return nil, errors.New("Messenger can send pictures and files from here, not this")
	}
	f.name = firstOf(f.name, "file")
	if f.mime == "" || f.mime == "application/octet-stream" {
		f.mime = firstOf(mime.TypeByExtension(filepath.Ext(f.name)), http.DetectContentType(f.raw))
	}
	f.mime, _, _ = mime.ParseMediaType(f.mime)
	f.kind = kindOf(f.mime)
	if f.kind == "image" {
		if cfg, _, err := image.DecodeConfig(bytes.NewReader(f.raw)); err == nil {
			f.width, f.height = cfg.Width, cfg.Height
		}
	}
	return f, nil
}

func (s *session) sendPlain(c chat, req *request, text string, attachment int64) (string, error) {
	client, err := s.plain()
	if err != nil {
		return "", err
	}
	otid := methods.GenerateEpochID()
	task := &socket.SendMessageTask{
		ThreadId: c.ID, Otid: otid, Source: table.MESSENGER_INBOX_IN_THREAD, InitiatingSource: table.FACEBOOK_INBOX,
		SendType: table.TEXT, SyncGroup: 1, Text: text,
	}
	if attachment != 0 {
		task.SendType, task.AttachmentFBIds = table.MEDIA, []int64{attachment}
	}
	if req.ReplyToID != "" {
		task.ReplyMetaData = &socket.ReplyMetaData{ReplyMessageId: messageOf(req.ReplyToID), ReplySourceType: 1}
	}
	s.expect(strconv.FormatInt(otid, 10))
	if err = client.WaitUntilCanSendMessages(s.ctx, 15*time.Second); err != nil {
		return "", errors.New(notConnected)
	}
	ctx, cancel := context.WithTimeout(s.ctx, 45*time.Second)
	defer cancel()
	// Marking the chat as read is left to mark_read, which is only asked for when the user lets
	// others see it.
	resp, err := client.ExecuteTasks(ctx, task)
	// Never repeated here: a task that was written may have been delivered.
	if err != nil || resp == nil {
		return "", errUncertain
	}
	return sentID(resp, strconv.FormatInt(otid, 10))
}

func sentID(resp *table.LSTable, otid string) (string, error) {
	for _, r := range resp.LSReplaceOptimsiticMessage {
		if r.OfflineThreadingId == otid && r.MessageId != "" {
			return r.MessageId, nil
		}
	}
	if len(resp.LSMarkOptimisticMessageFailed) > 0 {
		return "", errRejected
	}
	return "", errUncertain
}

// expect remembers a message sent from here, so its echo is not shown twice.
func (s *session) expect(id string) {
	s.lock.Lock()
	defer s.lock.Unlock()
	s.sent[id] = true
}

// messageOf drops the number that tells the files of one message apart.
func messageOf(id string) string {
	for i := len(id) - 1; i > 0; i-- {
		if id[i] == '#' {
			return id[:i]
		}
		if id[i] < '0' || id[i] > '9' {
			break
		}
	}
	return id
}

func (s *session) markRead(req *request) {
	c, err := s.target(req)
	if err != nil || c.LastMS == 0 {
		return
	}
	until := c.LastMS + 999
	if c.ReadMS < until {
		s.edit(c.ID, func(c *chat) { c.ReadMS = until })
	}
	task := &socket.ThreadMarkReadTask{ThreadId: c.ID, LastReadWatermarkTs: until, SyncGroup: 1}
	if c.Encrypted {
		task.SyncGroup = 95
		s.lock.Lock()
		for threadKey, id := range s.links {
			if id == c.ID {
				task.ThreadId = threadKey
			}
		}
		s.lock.Unlock()
		s.markSecure(c)
	}
	var client *messagix.Client
	if client, err = s.plain(); err == nil {
		ctx, cancel := context.WithTimeout(s.ctx, 20*time.Second)
		defer cancel()
		if _, err = client.ExecuteTasks(ctx, task); err != nil {
			logf("a chat could not be marked as read")
		}
	}
}

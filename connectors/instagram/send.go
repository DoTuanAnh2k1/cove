package main

import (
	"context"
	"encoding/base64"
	"errors"
	"mime"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"time"

	"go.mau.fi/util/jsontime"

	"go.mau.fi/mautrix-meta/pkg/instameow/slidetypes"
	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/methods"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
)

var (
	errRejected  = errors.New("Instagram did not accept this message")
	errUncertain = errors.New("Instagram did not confirm this message. Check the chat before sending it again")
)

// busyCode is Instagram's answer when it did nothing and wants to be asked again.
const busyCode = 1675030

func (s *session) sendText(req *request) (string, error) {
	client, err := s.connected()
	if err != nil {
		return "", err
	}
	return s.transmitText(client, req.chat(), req.Text, req.ReplyToID)
}

func (s *session) transmitText(client network, id, text, replyTo string) (string, error) {
	from := "igd_web_chat_tab:in_thread"
	return s.transmit(id, 45*time.Second, func(ctx context.Context, number string) (slidetypes.SentMessage, error) {
		resp, err := client.SendMessage(ctx, &slidetypes.SendTextRequest{
			IGThreadIGID: &id, OfflineThreadingID: number, ReplyToMessageID: reply(replyTo),
			Text: slidetypes.SensitiveString{Value: text}, SendAttribution: &from,
		})
		if resp == nil {
			return slidetypes.SentMessage{}, err
		}
		return resp.GetMessage(), err
	})
}

func reply(id string) *string {
	if id == "" {
		return nil
	}
	id = messageOf(id)
	return &id
}

func (s *session) sendFile(req *request) (string, error) {
	file, err := readFile(req)
	if err != nil {
		return "", err
	}
	client, err := s.connected()
	if err != nil {
		return "", err
	}
	id := req.chat()
	c, _ := s.chat(id)
	ctx, cancel := context.WithTimeout(s.ctx, 10*time.Minute)
	defer cancel()
	uploaded, err := client.Upload(ctx, c.Key, file)
	if err != nil {
		logf("an upload failed: %T", err)
		return "", errors.New("Instagram did not accept this file")
	}
	sent, err := s.transmit(id, 90*time.Second, func(ctx context.Context, number string) (slidetypes.SentMessage, error) {
		for attempt := 1; ; attempt++ {
			resp, err := client.SendMedia(ctx, &slidetypes.SendMediaRequest{
				AttachmentFBID: strconv.FormatInt(uploaded, 10), ThreadID: id, OfflineThreadingID: number, ReplyToMessageID: reply(req.ReplyToID),
			})
			var busy *types.GraphQLError
			if errors.As(err, &busy) && busy.Code == busyCode && attempt < 3 && rest(ctx, time.Duration(attempt)*between) {
				continue
			}
			if resp == nil {
				return slidetypes.SentMessage{}, err
			}
			return resp.GetMessage(), err
		}
	})
	if err == nil && req.Caption != "" {
		// Instagram has no captions: the words follow as a message of their own, while the app
		// shows them under the file.
		if _, err := s.transmitText(client, id, req.Caption, ""); err != nil {
			s.fail("The file was sent, but its caption was not: " + err.Error())
		}
	}
	return sent, err
}

// transmit sends once. It is never repeated here: a message without an answer may have arrived.
func (s *session) transmit(id string, wait time.Duration, job func(context.Context, string) (slidetypes.SentMessage, error)) (string, error) {
	number := strconv.FormatInt(methods.GenerateEpochID(), 10)
	s.lock.Lock()
	if len(s.mine) > 1000 {
		clear(s.mine)
	}
	s.mine[number] = ""
	s.lock.Unlock()
	ctx, cancel := context.WithTimeout(s.ctx, wait)
	defer cancel()
	sent, err := job(ctx, number)
	mid := firstOf(sent.ID, sent.MessageID)
	if mid == "" {
		// The live connection may have brought it back even though the answer got lost.
		s.wait(func() {})
		s.lock.Lock()
		mid = s.mine[number]
		if mid == "" {
			delete(s.mine, number)
		}
		s.lock.Unlock()
	}
	if mid == "" {
		return "", problem(err)
	}
	ms := orNow(sent.TimestampMS.Time)
	if s.store.message(id, mid) == nil {
		s.store.saveMessage(id, stored{ID: mid, Sender: s.own(), MS: ms})
	}
	s.edit(id, func(c *chat) { c.LastMS = max(c.LastMS, ms) })
	return mid, nil
}

func problem(err error) error {
	var refused *types.GraphQLError
	var answered *types.ErrorResponse
	switch {
	case err == nil:
		return errUncertain
	case errors.Is(err, httpclient.ErrRateLimited):
		return errors.New("Instagram asks to slow down. Try again in a few minutes")
	case errors.Is(err, types.ErrPleaseReloadPage):
		return errors.New("Instagram is reconnecting. Send this again in a few minutes")
	case errors.Is(err, httpclient.ErrTokenInvalidated), needsOwner(err):
		return errRejected
	case errors.As(err, &refused), errors.As(err, &answered):
		logf("a message was refused: %T", err)
		return errRejected
	}
	logf("a message got no answer: %T", err)
	return errUncertain
}

func readFile(req *request) (*httpclient.MercuryUploadMedia, error) {
	f := &httpclient.MercuryUploadMedia{Filename: req.Filename, MimeType: req.Mime}
	var err error
	if req.DataBase64 != "" {
		f.MediaData, err = base64.StdEncoding.DecodeString(req.DataBase64)
	} else if req.Path != "" {
		f.MediaData, err = os.ReadFile(req.Path)
		f.Filename = firstOf(f.Filename, filepath.Base(req.Path))
	}
	if err != nil || len(f.MediaData) == 0 {
		return nil, errors.New("This file could not be read")
	}
	if f.MimeType == "" || f.MimeType == "application/octet-stream" {
		f.MimeType = firstOf(mime.TypeByExtension(filepath.Ext(f.Filename)), http.DetectContentType(f.MediaData))
	}
	f.MimeType, _, _ = mime.ParseMediaType(f.MimeType)
	if f.Filename = firstOf(f.Filename, "file"); filepath.Ext(f.Filename) == "" {
		f.Filename += extensions[f.MimeType]
	}
	return f, nil
}

// markRead tells the others that their messages were read. The app asks for it only when the
// owner lets others see that.
func (s *session) markRead(id string) {
	c, known := s.chat(id)
	last := s.store.latestFromOthers(id, s.own())
	if !known || last == nil || c.Long == "" || last.MS <= c.ReadMS {
		return
	}
	client, err := s.connected()
	if err != nil {
		return
	}
	s.edit(id, func(c *chat) { c.ReadMS = max(c.ReadMS, last.MS) })
	ctx, cancel := context.WithTimeout(s.ctx, 20*time.Second)
	defer cancel()
	none := ""
	where, mid := slidetypes.MarkReadMetadata{IGThreadIGID: c.Long}, messageOf(last.ID)
	if _, err = client.MarkRead(ctx, &slidetypes.MarkReadRequest{Metadata: where, Data: slidetypes.MarkReadData{MessageID: mid, ItemID: &none}}); err != nil {
		logf("a chat could not be marked as read: %T", err)
		return
	}
	// The website always asks this afterwards.
	_, _ = client.MarkReadValidation(ctx, &slidetypes.MarkReadRequest{
		Metadata: where, Data: slidetypes.MarkReadData{MessageID: mid, MessageTimestampMS: jsontime.UnixMilliString{Time: time.UnixMilli(last.MS)}},
	})
}

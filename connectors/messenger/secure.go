package main

import (
	"context"
	"errors"
	"strconv"
	"strings"
	"time"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waArmadilloApplication"
	"go.mau.fi/whatsmeow/proto/waCommon"
	"go.mau.fi/whatsmeow/proto/waConsumerApplication"
	"go.mau.fi/whatsmeow/proto/waMediaTransport"
	"go.mau.fi/whatsmeow/proto/waMsgApplication"
	wa "go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"

	"go.mau.fi/mautrix-meta/pkg/messagix"
	"go.mau.fi/mautrix-meta/pkg/messagix/methods"
	"go.mau.fi/mautrix-meta/pkg/messagix/types"
)

// connectSecure brings up the second connection, which carries the encrypted chats. Plain chats
// keep working when it fails.
func (s *session) connectSecure(client *messagix.Client) {
	s.secureLock.Lock()
	defer s.secureLock.Unlock()
	s.lock.Lock()
	current := s.client == client && s.secure == nil
	me := s.me
	s.lock.Unlock()
	if !current {
		return
	}
	device, err := s.devices.GetFirstDevice(s.ctx)
	if err != nil {
		logf("the encrypted device could not be read")
		return
	}
	client.SetDevice(device)
	if device.ID == nil {
		if err = client.RegisterE2EE(s.ctx, me); err != nil {
			logf("Facebook did not register this app for encrypted chats")
			return
		}
		if err = device.Save(s.ctx); err != nil {
			logf("the encrypted device could not be saved")
			return
		}
	}
	secure, err := client.PrepareE2EEClient()
	if err != nil {
		logf("encrypted chats could not be prepared")
		return
	}
	secure.AddEventHandler(func(evt any) { s.onSecure(client, secure, evt) })
	s.lock.Lock()
	if s.client != client {
		s.lock.Unlock()
		return
	}
	s.secure = secure
	s.lock.Unlock()
	if err = secure.Connect(); err != nil {
		logf("encrypted chats are not connected yet")
	}
}

func (s *session) encrypted() (*whatsmeow.Client, error) {
	s.lock.Lock()
	gate := s.safe
	s.lock.Unlock()
	if s.await(gate) {
		s.lock.Lock()
		defer s.lock.Unlock()
		if s.secure != nil {
			return s.secure, nil
		}
	}
	return nil, errors.New("Encrypted Messenger chats are not connected yet")
}

func (s *session) onSecure(client *messagix.Client, secure *whatsmeow.Client, raw any) {
	switch evt := raw.(type) {
	case *events.FBMessage:
		s.queue(s.jobs, func() { s.readSecure(evt) })
	case *events.UndecryptableMessage:
		if evt.DecryptFailMode != events.DecryptFailHide {
			logf("an encrypted message could not be read")
		}
	case *events.Receipt:
		if evt.Type == wa.ReceiptTypeReadSelf {
			s.queue(s.jobs, func() {
				if id := chatOf(evt.Chat); id != 0 {
					s.readThrough(id, evt.Timestamp.UnixMilli())
				}
			})
		}
	case *events.Connected:
		s.lock.Lock()
		opened(s.safe)
		s.lock.Unlock()
		go s.checkHistory()
	case *events.Disconnected:
		s.lock.Lock()
		s.safe = reopened(s.safe)
		s.lock.Unlock()
	case *events.CATRefreshError:
		if errors.Is(evt.Error, types.ErrPleaseReloadPage) {
			logf("the page data expired")
		}
		s.askReload()
	case *events.LoggedOut:
		s.newDevice(client, secure)
	case *events.ConnectFailure:
		switch evt.Reason {
		case events.ConnectFailureNotFound, events.ConnectFailureClientUnknown:
			s.newDevice(client, secure)
		default:
			s.askReload()
		}
	}
}

// newDevice registers again after Facebook forgot this device, once per run: every try adds a
// device to the account.
func (s *session) newDevice(client *messagix.Client, secure *whatsmeow.Client) {
	s.lock.Lock()
	again := !s.registered && s.secure == secure
	s.registered = true
	if s.secure == secure {
		s.secure, s.safe = nil, reopened(s.safe)
	}
	s.lock.Unlock()
	if !again {
		logf("encrypted chats stay disconnected until the app restarts")
		return
	}
	go func() {
		secure.Disconnect()
		if err := secure.Store.Delete(s.ctx); err != nil {
			logf("the old encrypted device could not be removed")
		}
		s.connectSecure(client)
	}()
}

func chatOf(jid wa.JID) int64 {
	id, _ := strconv.ParseInt(jid.User, 10, 64)
	return id
}

func (c chat) jid() wa.JID {
	if c.Group {
		return wa.NewJID(key(c.ID), wa.GroupServer)
	}
	return wa.NewJID(key(c.ID), wa.MessengerServer)
}

// ----------------------------------------------------------------------------- receiving

func (s *session) readSecure(evt *events.FBMessage) {
	id, sender := chatOf(evt.Info.Chat), chatOf(evt.Info.Sender)
	if id == 0 || sender == 0 {
		return
	}
	ms := evt.Info.Timestamp.UnixMilli()
	s.lock.Lock()
	mine := s.sent[evt.Info.ID]
	s.lock.Unlock()
	if mine {
		return
	}
	if app, ok := evt.Message.(*waConsumerApplication.ConsumerApplication); ok {
		if revoke := app.GetPayload().GetApplicationData().GetRevoke(); revoke != nil {
			s.change(id, revoke.GetKey().GetID(), object{"kind": "revoked", "at": rfc3339(ms)})
			return
		}
		content := app.GetPayload().GetContent()
		if r := content.GetReactionMessage(); r != nil {
			s.react(id, r.GetKey().GetID(), sender, r.GetText(), ms, false)
			return
		}
		if e := content.GetEditMessage(); e != nil {
			s.change(id, e.GetKey().GetID(), object{"kind": "edited", "text": s.words(e.GetMessage()), "at": rfc3339(ms)})
			return
		}
	}
	parts := s.contents(evt)
	if parts == nil {
		return
	}
	_, known := s.chat(id)
	s.edit(id, func(c *chat) { c.Encrypted, c.Group = true, evt.Info.IsGroup })
	if !known {
		s.announce(id, "")
	}
	// Messages missed while offline arrive here too; the app counts them as new, which they are.
	s.deliver(id, evt.Info.ID, sender, ms, false, s.quoted(id, evt), parts)
}

func (s *session) quoted(id int64, evt *events.FBMessage) object {
	q := evt.FBApplication.GetMetadata().GetQuotedMessage()
	if q.GetStanzaID() == "" {
		return nil
	}
	who, _ := wa.ParseJID(q.GetParticipant())
	return object{"remote_id": q.GetStanzaID(), "sender_name": s.nameIn(id, chatOf(who)), "snippet": ""}
}

// contents returns nil for what is not a message to show.
func (s *session) contents(evt *events.FBMessage) []part {
	switch app := evt.Message.(type) {
	case *waConsumerApplication.ConsumerApplication:
		content := app.GetPayload().GetContent()
		if content == nil || content.GetReactionMessage() != nil || content.GetEditMessage() != nil {
			return nil
		}
		return s.secureParts(content)
	case *waArmadilloApplication.Armadillo:
		if content := app.GetPayload().GetContent(); content != nil {
			return galleryParts(content)
		}
	}
	return nil
}

// words replaces the ids of mentioned people with their names.
func (s *session) words(text *waCommon.MessageText) string {
	out := text.GetText()
	for _, raw := range text.GetMentionedJID() {
		if jid, err := wa.ParseJID(raw); err == nil {
			out = strings.ReplaceAll(out, "@"+raw, "@"+s.name(chatOf(jid)))
		}
	}
	return out
}

func (s *session) secureParts(content *waConsumerApplication.ConsumerApplication_Content) []part {
	switch c := content.GetContent().(type) {
	case *waConsumerApplication.ConsumerApplication_Content_MessageText:
		return joinText(s.words(c.MessageText), nil)
	case *waConsumerApplication.ConsumerApplication_Content_ExtendedTextMessage:
		return joinText(s.words(c.ExtendedTextMessage.GetText()), nil)
	case *waConsumerApplication.ConsumerApplication_Content_ImageMessage:
		return s.imagePart(c.ImageMessage)
	case *waConsumerApplication.ConsumerApplication_Content_VideoMessage:
		return s.videoPart(c.VideoMessage)
	case *waConsumerApplication.ConsumerApplication_Content_StickerMessage:
		if d, err := c.StickerMessage.Decode(); err == nil {
			return filePart("", "sticker", "", d.GetIntegral().GetTransport())
		}
	case *waConsumerApplication.ConsumerApplication_Content_AudioMessage:
		if d, err := c.AudioMessage.Decode(); err == nil {
			return filePart("", "audio", "", d.GetIntegral().GetTransport())
		}
	case *waConsumerApplication.ConsumerApplication_Content_DocumentMessage:
		if d, err := c.DocumentMessage.Decode(); err == nil {
			return filePart("", "document", c.DocumentMessage.GetFileName(), d.GetIntegral().GetTransport())
		}
	case *waConsumerApplication.ConsumerApplication_Content_ViewOnceMessage:
		if c.ViewOnceMessage.GetVideoMessage() != nil {
			return joinText(onceVideo, nil)
		}
		return joinText(oncePhoto, nil)
	case *waConsumerApplication.ConsumerApplication_Content_LocationMessage:
		at := c.LocationMessage.GetLocation()
		return joinText(withLink(at.GetName(), "", "https://maps.google.com/?q="+
			strconv.FormatFloat(at.GetDegreesLatitude(), 'f', 6, 64)+","+strconv.FormatFloat(at.GetDegreesLongitude(), 'f', 6, 64)), nil)
	}
	return joinText("", nil)
}

func (s *session) imagePart(m *waConsumerApplication.ConsumerApplication_ImageMessage) []part {
	d, err := m.Decode()
	if err != nil {
		return joinText(s.words(m.GetCaption()), nil)
	}
	return filePart(s.words(m.GetCaption()), "image", "", d.GetIntegral().GetTransport())
}

func (s *session) videoPart(m *waConsumerApplication.ConsumerApplication_VideoMessage) []part {
	d, err := m.Decode()
	if err != nil {
		return joinText(s.words(m.GetCaption()), nil)
	}
	return filePart(s.words(m.GetCaption()), "video", "", d.GetIntegral().GetTransport())
}

func filePart(text, kind, name string, t *waMediaTransport.WAMediaTransport) []part {
	raw, err := proto.Marshal(t.GetIntegral())
	if err != nil || len(raw) == 0 {
		return joinText(text, nil)
	}
	mime := t.GetAncillary().GetMimetype()
	ref := &mediaRef{Kind: kind, Filename: name, Mime: mime, Transport: raw, WAType: kind, Object: t.GetAncillary().GetObjectID()}
	if kind == "video" && strings.HasPrefix(mime, "image/") {
		ref.Kind = "image" // GIFs travel as videos
	}
	return []part{{text: text, file: ref, size: int64(t.GetAncillary().GetFileLength())}}
}

func galleryParts(content *waArmadilloApplication.Armadillo_Content) []part {
	if g := content.GetImageGalleryMessage(); g != nil {
		var parts []part
		if images, err := g.Decode(); err == nil {
			for _, img := range images {
				if p := filePart("", "image", "", img.GetIntegral().GetTransport()); p[0].file != nil {
					parts = append(parts, p[0])
				}
			}
		}
		return joinText("", parts)
	}
	if r := content.GetRavenMessage(); r != nil {
		if r.GetVideoMessage() != nil {
			return joinText(onceVideo, nil)
		}
		return joinText(oncePhoto, nil)
	}
	if x := content.GetExtendedContentMessage(); x != nil {
		address := ""
		for _, cta := range x.GetCtas() {
			address = firstOf(address, cta.GetActionURL(), cta.GetNativeURL())
		}
		return joinText(withLink(x.GetMessageText(), x.GetTitleText(), realAddress(address)), nil)
	}
	return joinText("", nil)
}

// ------------------------------------------------------------------------------- sending

func (s *session) sendSecure(c chat, req *request, text string, file *outgoing) (string, error) {
	secure, err := s.encrypted()
	if err != nil {
		return "", err
	}
	content := &waConsumerApplication.ConsumerApplication_Content{}
	words := &waCommon.MessageText{Text: proto.String(text)}
	ctx, cancel := context.WithTimeout(s.ctx, 10*time.Minute)
	defer cancel()
	if file == nil {
		content.Content = &waConsumerApplication.ConsumerApplication_Content_MessageText{MessageText: words}
	} else if err = secureFile(ctx, secure, content, file, words); err != nil {
		logf("an encrypted upload failed: %T", err)
		return "", errors.New("Messenger did not accept this file")
	}
	meta := &waMsgApplication.MessageApplication_Metadata{}
	if req.ReplyToID != "" {
		who := wa.NewJID(req.ReplyToSender, wa.MessengerServer)
		if chatOf(who) == 0 {
			who = wa.NewJID(key(s.me), wa.MessengerServer)
		}
		meta.QuotedMessage = &waMsgApplication.MessageApplication_Metadata_QuotedMessage{
			StanzaID: proto.String(messageOf(req.ReplyToID)), Participant: proto.String(who.String()),
		}
	}
	id := secureID(methods.GenerateEpochID())
	s.expect(id)
	_, err = secure.SendFBMessage(ctx, c.jid(), &waConsumerApplication.ConsumerApplication{
		Payload: &waConsumerApplication.ConsumerApplication_Payload{
			Payload: &waConsumerApplication.ConsumerApplication_Payload_Content{Content: content},
		},
	}, meta, whatsmeow.SendRequestExtra{ID: id})
	if err != nil {
		logf("an encrypted message was not sent: %T", err)
		return "", errUncertain
	}
	return id, nil
}

// secureID clears the bits that say which platform an id was made on, as the web client does.
func secureID(otid int64) string { return strconv.FormatInt(otid&^(0x1f<<17), 10) }

func secureFile(ctx context.Context, secure *whatsmeow.Client, content *waConsumerApplication.ConsumerApplication_Content, f *outgoing, words *waCommon.MessageText) error {
	kind := f.kind
	gif := f.mime == "image/gif"
	if gif {
		kind = "video"
	}
	up, err := secure.Upload(ctx, f.raw, waTypes[kind])
	if err != nil {
		return err
	}
	// Phones refuse to show a file without a thumbnail size.
	w, h := fit(f.width, f.height, 400)
	if w == 0 && kind != "document" && kind != "audio" {
		w, h = 400, 400
	}
	transport := &waMediaTransport.WAMediaTransport{
		Integral: &waMediaTransport.WAMediaTransport_Integral{
			FileSHA256: up.FileSHA256, MediaKey: up.MediaKey, FileEncSHA256: up.FileEncSHA256,
			DirectPath: &up.DirectPath, MediaKeyTimestamp: proto.Int64(time.Now().Unix()),
		},
		Ancillary: &waMediaTransport.WAMediaTransport_Ancillary{
			FileLength: proto.Uint64(uint64(len(f.raw))), Mimetype: &f.mime, ObjectID: &up.ObjectID,
			Thumbnail: &waMediaTransport.WAMediaTransport_Ancillary_Thumbnail{
				ThumbnailWidth: proto.Uint32(uint32(w)), ThumbnailHeight: proto.Uint32(uint32(h)),
			},
		},
	}
	width, height := proto.Uint32(uint32(f.width)), proto.Uint32(uint32(f.height))
	switch kind {
	case "image":
		m := &waConsumerApplication.ConsumerApplication_ImageMessage{Caption: words}
		err = m.Set(&waMediaTransport.ImageTransport{
			Integral:  &waMediaTransport.ImageTransport_Integral{Transport: transport},
			Ancillary: &waMediaTransport.ImageTransport_Ancillary{Width: width, Height: height},
		})
		content.Content = &waConsumerApplication.ConsumerApplication_Content_ImageMessage{ImageMessage: m}
	case "video":
		m := &waConsumerApplication.ConsumerApplication_VideoMessage{Caption: words}
		video := &waMediaTransport.VideoTransport_Ancillary{
			Width: width, Height: height, Caption: words, GifPlayback: &gif, IsHd: proto.Bool(false),
		}
		if !gif {
			video.Sidecar = up.StreamingSidecar
			transport.Ancillary.FileLength = nil
		}
		err = m.Set(&waMediaTransport.VideoTransport{
			Integral: &waMediaTransport.VideoTransport_Integral{Transport: transport}, Ancillary: video,
		})
		content.Content = &waConsumerApplication.ConsumerApplication_Content_VideoMessage{VideoMessage: m}
	case "audio":
		m := &waConsumerApplication.ConsumerApplication_AudioMessage{PTT: proto.Bool(false)}
		err = m.Set(&waMediaTransport.AudioTransport{
			Integral:  &waMediaTransport.AudioTransport_Integral{Transport: transport},
			Ancillary: &waMediaTransport.AudioTransport_Ancillary{Seconds: proto.Uint32(0)},
		})
		content.Content = &waConsumerApplication.ConsumerApplication_Content_AudioMessage{AudioMessage: m}
	default:
		m := &waConsumerApplication.ConsumerApplication_DocumentMessage{FileName: &f.name}
		err = m.Set(&waMediaTransport.DocumentTransport{
			Integral:  &waMediaTransport.DocumentTransport_Integral{Transport: transport},
			Ancillary: &waMediaTransport.DocumentTransport_Ancillary{},
		})
		content.Content = &waConsumerApplication.ConsumerApplication_Content_DocumentMessage{DocumentMessage: m}
	}
	return err
}

func fit(w, h, limit int) (int, int) {
	if w > limit {
		w, h = limit, h*limit/w
	}
	if h > limit {
		w, h = w*limit/h, limit
	}
	return w, h
}

func (s *session) markSecure(c chat) {
	if c.LastInID == "" {
		return
	}
	secure, err := s.encrypted()
	if err != nil {
		return
	}
	var sender wa.JID // left empty outside groups
	if c.Group {
		sender = wa.NewJID(key(c.LastInSender), wa.MessengerServer)
	}
	ctx, cancel := context.WithTimeout(s.ctx, 20*time.Second)
	defer cancel()
	if err = secure.MarkRead(ctx, []wa.MessageID{c.LastInID}, time.Now(), c.jid(), sender); err != nil {
		logf("an encrypted chat could not be marked as read")
	}
}

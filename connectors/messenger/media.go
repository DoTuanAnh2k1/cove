package main

import (
	"context"
	"encoding/base64"
	"errors"
	"fmt"
	"io"
	"mime"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waMediaTransport"
	"google.golang.org/protobuf/proto"
)

const (
	maxPicture  = 2 << 20
	pictureWait = 45 * time.Second // for a large one
	maxDownload = 512 << 20
)

var web = &http.Client{Timeout: 5 * time.Minute}

// fetch downloads from Facebook's file servers and nowhere else.
func (s *session) fetch(address string, limit int64, wait time.Duration) ([]byte, string, error) {
	u, err := url.Parse(address)
	if err != nil || !facebookHost(u) {
		return nil, "", errors.New("not a Facebook address")
	}
	ctx, cancel := context.WithTimeout(s.ctx, wait)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, address, nil)
	if err != nil {
		return nil, "", err
	}
	resp, err := web.Do(req)
	if err != nil {
		return nil, "", errors.New("the download failed")
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return nil, "", fmt.Errorf("the server answered %d", resp.StatusCode)
	}
	raw, err := io.ReadAll(io.LimitReader(resp.Body, limit+1))
	if err == nil && int64(len(raw)) > limit {
		err = errors.New("the file is too large")
	}
	kind, _, _ := mime.ParseMediaType(resp.Header.Get("Content-Type"))
	return raw, kind, err
}

func facebookHost(u *url.URL) bool {
	if u.Scheme != "https" {
		return false
	}
	host := "." + u.Hostname()
	return strings.HasSuffix(host, ".fbcdn.net") || strings.HasSuffix(host, ".facebook.com") || strings.HasSuffix(host, ".fbsbx.com")
}

// samePicture drops the signature from an address, which changes while the picture does not.
func samePicture(address string) string {
	base, _, _ := strings.Cut(address, "?")
	return base[strings.LastIndexByte(base, '/')+1:]
}

func (s *session) fetchPicture(address string) []byte {
	raw, _, err := s.fetch(address, maxPicture, 10*time.Second)
	if err != nil || len(raw) == 0 {
		return nil
	}
	return raw
}

func dataURL(raw []byte) string {
	return "data:" + http.DetectContentType(raw) + ";base64," + base64.StdEncoding.EncodeToString(raw)
}

func (s *session) folder(name string) (string, error) {
	account := strings.Map(func(r rune) rune {
		if r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '-' || r == '_' {
			return r
		}
		return '_'
	}, s.account)
	dir := filepath.Join(os.Getenv("SHUTTLE_FILES_ROOT"), account, name)
	return dir, os.MkdirAll(dir, 0o700)
}

// pictureFile keeps one picture per person for the messages of a group.
func (s *session) pictureFile(id int64) string {
	address := s.person(id).Avatar
	if address == "" {
		return ""
	}
	dir, err := s.folder("avatars")
	if err != nil {
		return ""
	}
	path := filepath.Join(dir, strconv.FormatInt(id, 10)+".jpg")
	s.lock.Lock()
	tried := s.faces[id]
	s.faces[id] = true
	s.lock.Unlock()
	if !tried {
		if raw := s.fetchPicture(address); raw != nil {
			_ = os.WriteFile(path, raw, 0o600)
		}
	}
	if _, err = os.Stat(path); err != nil {
		return ""
	}
	return path
}

func (s *session) deliverPicture(id int64, force bool) {
	c, known := s.chat(id)
	address := c.Avatar
	if !c.Group {
		address = s.person(id).Avatar
	}
	if !known || address == "" {
		return
	}
	s.lock.Lock()
	same := s.pictures[id] == samePicture(address)
	s.lock.Unlock()
	if same && !force {
		return
	}
	if raw := s.fetchPicture(address); raw != nil {
		s.lock.Lock()
		s.pictures[id] = samePicture(address)
		s.lock.Unlock()
		s.event("avatar.updated", object{"remote_id": key(id), "avatar_data": dataURL(raw)})
	}
}

var waTypes = map[string]whatsmeow.MediaType{
	"image": whatsmeow.MediaImage, "sticker": whatsmeow.MediaImage, "video": whatsmeow.MediaVideo,
	"audio": whatsmeow.MediaAudio, "document": whatsmeow.MediaDocument,
}

func (s *session) download(req *request) {
	payload := object{"conversation_id": req.chat(), "message_id": req.MessageID}
	path, ref, err := s.saveFile(req.MessageID)
	if ref != nil {
		payload["media_type"] = ref.Kind
		if ref.Filename != "" {
			payload["filename"] = ref.Filename
		}
	}
	if err != nil {
		payload["error"] = err.Error()
	} else {
		payload["media_path"] = path
	}
	s.event("media.downloaded", payload)
}

func (s *session) saveFile(messageID string) (string, *mediaRef, error) {
	ref, err := s.store.media(messageID)
	if err != nil || ref == nil {
		return "", nil, errors.New("This file is no longer available")
	}
	var raw []byte
	if len(ref.Transport) > 0 {
		var transport waMediaTransport.WAMediaTransport_Integral
		if err = proto.Unmarshal(ref.Transport, &transport); err != nil {
			return "", ref, errors.New("This file is no longer available")
		}
		secure, err := s.encrypted()
		if err != nil {
			return "", ref, err
		}
		if ref.Path != "" {
			transport.DirectPath = &ref.Path
		}
		raw, err = secure.DownloadFB(s.ctx, &transport, waTypes[ref.WAType])
		if err != nil {
			if path := s.freshPath(messageID, ref); path != "" {
				ref.Path, transport.DirectPath = path, &path
				s.store.saveMedia(messageID, ref)
				raw, err = secure.DownloadFB(s.ctx, &transport, waTypes[ref.WAType])
			}
		}
		if err != nil {
			return "", ref, errors.New("Messenger could not deliver this file")
		}
	} else {
		var served string
		if raw, served, err = s.fetch(ref.URL, maxDownload, 5*time.Minute); err != nil {
			return "", ref, errors.New("This file could not be downloaded. Its link may have expired")
		}
		if ref.Mime == "" {
			ref.Mime = served
		}
	}
	dir, err := s.folder("media")
	if err != nil {
		return "", ref, errors.New("The file could not be saved")
	}
	path := filepath.Join(dir, safeName(messageID)+extension(ref, raw))
	if os.WriteFile(path+".part", raw, 0o600) != nil || os.Rename(path+".part", path) != nil {
		return "", ref, errors.New("The file could not be saved. Check your disk space")
	}
	return path, ref, nil
}

func safeName(id string) string {
	return strings.Map(func(r rune) rune {
		if r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '-' || r == '_' {
			return r
		}
		return '_'
	}, id)
}

var extensions = map[string]string{
	"image/jpeg": ".jpg", "image/png": ".png", "image/gif": ".gif", "image/webp": ".webp",
	"video/mp4": ".mp4", "video/webm": ".webm", "video/quicktime": ".mov",
	"audio/mpeg": ".mp3", "audio/mp4": ".m4a", "audio/aac": ".aac", "audio/ogg": ".ogg", "audio/wav": ".wav",
	"application/pdf": ".pdf",
}

func extension(ref *mediaRef, raw []byte) string {
	if ext := filepath.Ext(ref.Filename); len(ext) > 1 && len(ext) < 8 && safeName(ext[1:]) == ext[1:] {
		return strings.ToLower(ext)
	}
	base, _, _ := mime.ParseMediaType(ref.Mime)
	if ext := extensions[base]; ext != "" {
		return ext
	}
	base, _, _ = mime.ParseMediaType(http.DetectContentType(raw))
	return extensions[base]
}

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

	"go.mau.fi/mautrix-meta/pkg/instameow/slidetypes"
)

const (
	maxPicture  = 2 << 20
	maxDownload = 1 << 30
	browser     = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0"
)

// fileHosts are the file servers of Instagram, and of the one that provides its GIFs. An address in
// a message can name any server; the others are not contacted.
var fileHosts = []string{".cdninstagram.com", ".fbcdn.net", ".fbsbx.com", ".giphy.com"}

func ownHost(u *url.URL) bool {
	if u.Scheme != "https" {
		return false
	}
	for _, end := range fileHosts {
		if strings.HasSuffix("."+strings.ToLower(u.Hostname()), end) {
			return true
		}
	}
	return false
}

// transport reaches the file servers; tests replace it.
var transport http.RoundTripper

// samePicture drops the signature from an address, which changes while the picture does not.
func samePicture(address string) string {
	base, _, _ := strings.Cut(address, "?")
	return base[strings.LastIndexByte(base, '/')+1:]
}

// fetch opens a file on Instagram's servers, also after a redirect, and nowhere else.
func (s *session) fetch(ctx context.Context, address string) (*http.Response, error) {
	u, err := url.Parse(address)
	if err != nil {
		return nil, errors.New("not an address")
	}
	if !ownHost(u) {
		parts := strings.Split(u.Hostname(), ".")
		logf("a file on %s was not fetched", strings.Join(parts[max(0, len(parts)-2):], "."))
		return nil, errors.New("not an Instagram address")
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, u.String(), nil)
	if err != nil {
		return nil, err
	}
	req.Header.Set("User-Agent", browser)
	req.Header.Set("Referer", "https://www.instagram.com/")
	web := &http.Client{Transport: transport, CheckRedirect: func(next *http.Request, via []*http.Request) error {
		if len(via) > 5 || !ownHost(next.URL) {
			return errors.New("redirected away from Instagram")
		}
		return nil
	}}
	resp, err := web.Do(req)
	if err != nil {
		return nil, errors.New("the download failed")
	}
	if resp.StatusCode != http.StatusOK {
		_ = resp.Body.Close()
		return nil, fmt.Errorf("the server answered %d", resp.StatusCode)
	}
	return resp, nil
}

func (s *session) fetchPicture(address string) []byte { return s.fetchUpTo(address, maxPicture) }

func (s *session) fetchUpTo(address string, limit int64) []byte {
	if address == "" {
		return nil
	}
	ctx, cancel := context.WithTimeout(s.ctx, 30*time.Second)
	defer cancel()
	resp, err := s.fetch(ctx, address)
	if err != nil {
		return nil
	}
	defer resp.Body.Close()
	raw, err := io.ReadAll(io.LimitReader(resp.Body, limit+1))
	if err != nil || len(raw) == 0 || int64(len(raw)) > limit {
		return nil
	}
	return raw
}

func dataURL(raw []byte) string {
	return "data:" + http.DetectContentType(raw) + ";base64," + base64.StdEncoding.EncodeToString(raw)
}

func safeName(id string) string {
	return strings.Map(func(r rune) rune {
		if r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '-' || r == '_' {
			return r
		}
		return '_'
	}, id)
}

func (s *session) folder(name string) (string, error) {
	dir := filepath.Join(os.Getenv("SHUTTLE_FILES_ROOT"), safeName(s.account), name)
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

func (s *session) deliverPicture(key string, force bool) {
	c, known := s.chat(key)
	address := s.picture(c)
	if !known || c.Hidden || address == "" {
		return
	}
	s.lock.Lock()
	same := s.pictures[key] == samePicture(address)
	s.lock.Unlock()
	if same && !force {
		return
	}
	if raw := s.fetchPicture(address); raw != nil {
		s.lock.Lock()
		s.pictures[key] = samePicture(address)
		s.lock.Unlock()
		s.event("avatar.updated", object{"remote_id": key, "avatar_data": dataURL(raw)})
	}
}

func (s *session) download(req *request) {
	payload := object{"conversation_id": req.chat(), "message_id": req.MessageID}
	path, ref, err := s.saveFile(req.chat(), req.MessageID)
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

func (s *session) saveFile(key, id string) (string, *mediaRef, error) {
	m := s.store.message(key, id)
	if m == nil || m.Media == nil {
		return "", nil, errors.New("This file is no longer available")
	}
	ref := m.Media
	ctx, cancel := context.WithTimeout(s.ctx, 10*time.Minute)
	defer cancel()
	resp, err := s.fetch(ctx, ref.URL)
	if err != nil {
		// Instagram's addresses only work for a while, so the message is asked for again.
		if fresh := s.renew(ctx, key, m); fresh != nil {
			ref = fresh
			resp, err = s.fetch(ctx, ref.URL)
		}
	}
	if err != nil {
		return "", ref, errors.New("This file could not be downloaded. Instagram may have removed it")
	}
	defer resp.Body.Close()
	dir, err := s.folder("media")
	if err != nil {
		return "", ref, errors.New("The file could not be saved")
	}
	part, err := os.CreateTemp(dir, "*.part")
	if err != nil {
		return "", ref, errors.New("The file could not be saved. Check your disk space")
	}
	defer os.Remove(part.Name())
	size, err := io.Copy(part, io.LimitReader(resp.Body, maxDownload+1))
	head := make([]byte, 512)
	n, _ := part.ReadAt(head, 0)
	if closing := part.Close(); err != nil || closing != nil || size == 0 {
		return "", ref, errors.New("This file could not be downloaded completely. Try again")
	}
	if size > maxDownload {
		return "", ref, errors.New("This file is larger than 1 GB. Open it in Instagram")
	}
	path := filepath.Join(dir, safeName(id)+extension(ref, resp.Header.Get("Content-Type"), ref.URL, head[:n]))
	if os.Rename(part.Name(), path) != nil {
		return "", ref, errors.New("The file could not be saved. Check your disk space")
	}
	return path, ref, nil
}

// renew reads a message once more for a new address of its file.
func (s *session) renew(ctx context.Context, key string, m *stored) *mediaRef {
	client, err := s.connected()
	if err != nil {
		return nil
	}
	var page *slidetypes.SlideMessages
	if next := s.store.after(key, m.MS); next != nil {
		page, err = s.before(ctx, client, key, next.ID)
	} else if t, problem := s.thread(ctx, client, key); problem == nil {
		page = t.SlideMessages
	}
	if err != nil || page == nil {
		return nil
	}
	for _, e := range page.Edges {
		if e.Node == nil || e.Node.ID != messageOf(m.ID) {
			continue
		}
		for i, p := range contents(e.Node) {
			if rowID(e.Node.ID, i) == m.ID && p.file != nil {
				m.Media = p.file
				s.store.saveMessage(key, *m)
				return p.file
			}
		}
	}
	return nil
}

var extensions = map[string]string{
	"image/jpeg": ".jpg", "image/png": ".png", "image/gif": ".gif", "image/webp": ".webp", "image/jxl": ".jxl",
	"video/mp4": ".mp4", "video/webm": ".webm", "video/quicktime": ".mov",
	"audio/mpeg": ".mp3", "audio/mp4": ".m4a", "audio/x-m4a": ".m4a", "audio/aac": ".aac", "audio/ogg": ".ogg",
	"audio/wav": ".wav", "audio/amr": ".amr", "application/pdf": ".pdf",
}

func extension(ref *mediaRef, served, address string, head []byte) string {
	ending := func(name string) string {
		if ext := filepath.Ext(name); len(ext) > 1 && len(ext) < 8 && safeName(ext[1:]) == ext[1:] {
			return strings.ToLower(ext)
		}
		return ""
	}
	if ext := ending(ref.Filename); ext != "" {
		return ext
	}
	for _, kind := range []string{http.DetectContentType(head), served} {
		base, _, _ := mime.ParseMediaType(kind)
		if ext := extensions[base]; ext != "" {
			return ext
		}
	}
	if u, err := url.Parse(address); err == nil {
		return ending(u.Path)
	}
	return ""
}

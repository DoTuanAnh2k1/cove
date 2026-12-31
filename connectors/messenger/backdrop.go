package main

import (
	"bytes"
	"image"
	"image/jpeg"
	"image/png"
	"os"
	"path/filepath"

	"golang.org/x/image/draw"
	_ "golang.org/x/image/webp"
)

const (
	maxBackdrop  = 24 << 20 // a drawn background of 2048 pixels takes several megabytes
	backdropSide = 1440     // more than the panel shows, and light enough to draw quickly
)

// background saves the picture behind the messages, once per theme.
func (s *session) background(name, address string) string {
	if address == "" {
		return ""
	}
	dir, err := s.folder("avatars")
	if err != nil {
		return ""
	}
	path := filepath.Join(dir, "backdrop-"+name+".jpg")
	if _, err = os.Stat(path); err == nil {
		return path
	}
	raw, _, err := s.fetch(address, maxBackdrop, pictureWait)
	if err != nil || len(raw) == 0 {
		logf("a chat background could not be fetched: %.60v", err)
		return ""
	}
	if os.WriteFile(path+".part", fitBackdrop(raw), 0o600) != nil || os.Rename(path+".part", path) != nil {
		return ""
	}
	return path
}

// fitBackdrop makes a large picture smaller. One it cannot read is kept as it came.
func fitBackdrop(raw []byte) []byte {
	head, _, err := image.DecodeConfig(bytes.NewReader(raw))
	if err != nil || head.Width > 8192 || head.Height > 8192 || max(head.Width, head.Height) <= backdropSide && len(raw) < 1<<20 {
		return raw
	}
	from, _, err := image.Decode(bytes.NewReader(raw))
	if err != nil {
		return raw
	}
	size := from.Bounds().Size()
	if side := max(size.X, size.Y); side > backdropSide {
		size = image.Pt(max(1, size.X*backdropSide/side), max(1, size.Y*backdropSide/side))
	}
	to := image.NewNRGBA(image.Rectangle{Max: size})
	draw.ApproxBiLinear.Scale(to, to.Bounds(), from, from.Bounds(), draw.Src, nil)
	var out bytes.Buffer
	if to.Opaque() {
		err = jpeg.Encode(&out, to, &jpeg.Options{Quality: 92})
	} else {
		err = png.Encode(&out, to) // the theme's colours show through
	}
	if err != nil {
		return raw
	}
	return out.Bytes()
}

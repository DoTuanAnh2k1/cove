package main

import (
	"net/url"
	"strings"

	"go.mau.fi/mautrix-meta/pkg/instameow/slidetypes"
)

// part is one row in the app, which shows one file per message.
type part struct {
	text string
	file *mediaRef
}

const unsupported = "This kind of message can only be seen in Instagram"

// contents turns a message into what the app shows. Nothing means there is nothing to show.
func contents(m *slidetypes.Message) []part {
	switch c := m.Content.Content.(type) {
	case *slidetypes.MessageContentText:
		return words(firstOf(c.TextBody, m.TextBody))
	case *slidetypes.MessageContentAdminText:
		// The other notices are about names, reactions and members.
		if m.ContentType == "IG_VIDEO_CALL_XMAT" {
			return words(firstOf(m.IGDSnippet, "Call"))
		}
		return nil
	case *slidetypes.MessageContentImage:
		return files("image", c.Attachments)
	case *slidetypes.MessageContentVideo:
		return files("video", c.Videos)
	case *slidetypes.MessageContentMultiMedia:
		return files("", c.Attachments)
	case *slidetypes.MessageContentAudio:
		var parts []part
		for _, a := range c.AudioAttachments {
			if a != nil {
				parts = append(parts, file("audio", "", a.AttachmentCDNURL))
			}
		}
		return parts
	case *slidetypes.MessageContentFile:
		if c.Attachment == nil {
			return words(unsupported)
		}
		return []part{file("document", c.FileName, c.Attachment.AttachmentCDNURL)}
	case *slidetypes.MessageContentAnimatedMedia:
		var parts []part
		for _, a := range c.AnimatedMedia {
			switch {
			case a == nil:
			case a.AttachmentWebpURL != "" && (a.IsSticker || a.AttachmentMP4URL == ""):
				parts = append(parts, file("sticker", "", a.AttachmentWebpURL))
			case a.AttachmentMP4URL != "":
				parts = append(parts, file("video", "", a.AttachmentMP4URL))
			default:
				parts = append(parts, file("image", "", a.PreviewCDNURL))
			}
		}
		return parts
	case *slidetypes.MessageContentRavenImage:
		return raven("photo", "image", c.ViewMode, c.Attachment)
	case *slidetypes.MessageContentRavenVideo:
		return raven("video", "video", c.ViewMode, c.Attachment)
	case *slidetypes.MessageContentSticker:
		return []part{file("sticker", "", c.PreviewURL)}
	case *slidetypes.MessageContentMusicSticker:
		p := file("audio", "", c.AudioTrack.Web30SPreviewDownloadURL)
		p.text = strings.Trim(c.AudioTrack.Title+" – "+c.AudioTrack.DisplayArtist, " –")
		return []part{p}
	case *slidetypes.MessageContentXMA:
		return shared(c)
	case *slidetypes.MessageContentAIRichResponse:
		return words(c.UnifiedResponse)
	case *slidetypes.MessageContentAISearchResponse:
		return words(c.MessageTextBody)
	}
	return words(firstOf(m.TextBody, unsupported))
}

func words(text string) []part {
	if text == "" {
		return nil
	}
	return []part{{text: text}}
}

// file is a row with a file, or a note where Instagram's website gives no address for it.
func file(kind, name, address string) part {
	if address == "" {
		return part{text: unsupported}
	}
	return part{file: &mediaRef{Kind: kind, Filename: name, URL: address}}
}

func files(kind string, list []*slidetypes.Attachment) (parts []part) {
	for _, a := range list {
		if a == nil {
			continue
		}
		is := kind
		if is == "" {
			is = "image"
			if strings.Contains(a.Typename, "Video") || a.DashManifest != "" || strings.HasSuffix(pathOf(a.AttachmentCDNURL), ".mp4") {
				is = "video"
			}
		}
		address := firstOf(a.AttachmentCDNURL, a.AttachmentCDNFallbackURL)
		if address == "" {
			// Without the file itself its still picture is better than nothing.
			if address = firstOf(a.PreviewCDNURL, a.PreviewCDNFallbackURL); address != "" {
				is = "image"
			}
		}
		parts = append(parts, file(is, "", address))
	}
	return
}

func pathOf(address string) string {
	if u, err := url.Parse(address); err == nil {
		return strings.ToLower(u.Path)
	}
	return ""
}

// raven is a picture from the camera of the chat. One that may be seen once or twice stays in
// Instagram: neither its address nor the file is kept here.
func raven(what, kind string, mode slidetypes.RavenViewMode, a *slidetypes.Attachment) []part {
	if mode != slidetypes.RavenViewModeKeepInChat {
		return words("A " + what + " to view once. Open it in Instagram")
	}
	if a == nil {
		return words(unsupported)
	}
	return files(kind, []*slidetypes.Attachment{a})
}

// shared is a post, reel, story, profile or link: its picture with the words under it.
func shared(c *slidetypes.MessageContentXMA) []part {
	x := c.XMA
	if x == nil || c.XMATextBody != "" && x.TargetID == "" {
		return words(firstOf(c.XMATextBody, unsupported))
	}
	var lines []string
	add := func(line string) {
		if line = strings.TrimSpace(line); line != "" && (len(lines) == 0 || lines[len(lines)-1] != line) {
			lines = append(lines, line)
		}
	}
	for _, line := range []string{x.EyebrowText, x.HeaderTitleText, x.TitleText, x.SubtitleText, x.CaptionBodyText, target(x.TargetURL), c.XMATextBody} {
		add(line)
	}
	p := part{text: strings.Join(lines, "\n")}
	for _, img := range []*slidetypes.XMAPreviewImage{x.PreviewImage, x.XMAPreviewImage} {
		if img != nil && p.file == nil {
			p.file = file("image", "", firstOf(img.URL, img.FallbackURL)).file
		}
	}
	if p.file == nil && p.text == "" {
		p.text = unsupported
	}
	return []part{p}
}

// target is the page a link leads to, without the stop at Instagram's own redirect page.
func target(address string) string {
	for range 3 {
		u, err := url.Parse(address)
		if err != nil || u.Scheme != "https" && u.Scheme != "http" {
			return ""
		}
		if h := strings.ToLower(u.Hostname()); h != "l.instagram.com" && h != "l.facebook.com" {
			return address
		}
		address = u.Query().Get("u")
	}
	return ""
}

// snippet is one line about a message that another one answers.
func snippet(m *slidetypes.Message) string {
	if m == nil {
		return ""
	}
	parts := contents(m)
	if len(parts) == 0 {
		return m.IGDSnippet
	}
	if parts[0].text == "" && parts[0].file != nil {
		return "[" + parts[0].file.Kind + "]"
	}
	return firstOf(parts[0].text, m.IGDSnippet)
}

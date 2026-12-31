package main

import (
	"encoding/json"
	"mime"
	"net/url"
	"path/filepath"
	"strings"

	"github.com/panoti/zca-go/model"
)

const unsupported = "[Open Zalo to see this message]"

// contents reduces a message to what the app shows: words and at most one file. ok is false for
// what is not a message at all.
func contents(kind string, c model.Content) (text string, file *mediaRef, size int64, ok bool) {
	if c.IsText() {
		return c.Text, nil, 0, c.Text != ""
	}
	a, _ := c.Attachment()
	var more struct {
		HD       string    `json:"hd"`
		FileSize model.Int `json:"fileSize"`
		FileExt  string    `json:"fileExt"`
	}
	_ = json.Unmarshal([]byte(a.Params), &more)
	caption := a.Title
	if caption == "" || caption == a.Href {
		caption = a.Description
	}
	if strings.HasPrefix(caption, "http") && caption == a.Href {
		caption = ""
	}
	at := func(kind, address, name string) (string, *mediaRef, int64, bool) {
		if address == "" {
			return firstOf(caption, unsupported), nil, 0, true
		}
		return caption, &mediaRef{Kind: kind, URL: address, Filename: name}, int64(more.FileSize), true
	}
	switch kind {
	case "chat.photo":
		return at("image", firstOf(more.HD, a.Href, a.Thumb), "")
	case "chat.gif":
		return at("image", firstOf(a.Href, a.Thumb), "")
	case "chat.doodle":
		return at("image", firstOf(a.Href, a.Thumb), "")
	case "chat.video.msg":
		return at("video", a.Href, "")
	case "chat.voice":
		caption = ""
		return at("audio", a.Href, "")
	case "share.file":
		name := a.Title
		if filepath.Ext(name) == "" && more.FileExt != "" {
			name += "." + more.FileExt
		}
		caption = ""
		if a.Href == "" {
			return firstOf(name, unsupported), nil, 0, true
		}
		return "", &mediaRef{Kind: kindOf(name), URL: a.Href, Filename: name}, int64(more.FileSize), true
	case "chat.sticker":
		var sticker struct {
			ID model.Int `json:"id"`
		}
		_ = json.Unmarshal(c.Object, &sticker)
		if sticker.ID == 0 {
			return unsupported, nil, 0, true
		}
		return "", &mediaRef{Kind: "sticker", Sticker: int(sticker.ID)}, 0, true
	case "chat.location.new":
		return joinLines("Location", firstOf(a.Description, a.Title), link(a.Href)), nil, 0, true
	}
	if strings.Contains(a.Action, "misscall") {
		return "Missed call", nil, 0, true
	} else if strings.Contains(a.Action, "calltime") {
		return "Call", nil, 0, true
	}
	// Links, contact cards, polls, reminders and whatever Zalo adds next: their words.
	address := link(a.Href)
	text = joinLines(a.Title, a.Description, address)
	if address != "" && strings.Contains(a.Title, address) {
		text = joinLines(a.Title, a.Description)
	}
	return firstOf(text, unsupported), nil, 0, true
}

func link(address string) string {
	if u, err := url.Parse(address); err == nil && u.Host != "" && (u.Scheme == "https" || u.Scheme == "http") {
		return address
	}
	return ""
}

// joinLines leaves out what is empty or was already said.
func joinLines(lines ...string) string {
	var kept []string
	for _, l := range lines {
		l = strings.TrimSpace(l)
		if l != "" && (len(kept) == 0 || kept[len(kept)-1] != l) {
			kept = append(kept, l)
		}
	}
	return strings.Join(kept, "\n")
}

func kindOf(name string) string {
	switch major, _, _ := strings.Cut(mime.TypeByExtension(strings.ToLower(filepath.Ext(name))), "/"); major {
	case "image", "video", "audio":
		return major
	}
	return "document"
}

// emojis are the pictures of Zalo's reactions, which it writes in codes of its own.
var emojis = map[model.ReactionIcon]string{
	model.ReactionHeart: "❤️", model.ReactionLike: "👍", model.ReactionHaha: "😆", model.ReactionWow: "😮",
	model.ReactionCry: "😭", model.ReactionAngry: "😡", model.ReactionKiss: "😘", model.ReactionTearsOfJoy: "😂",
	model.ReactionShit: "💩", model.ReactionRose: "🌹", model.ReactionBrokenHeart: "💔", model.ReactionDislike: "👎",
	model.ReactionLove: "😍", model.ReactionConfused: "😕", model.ReactionWink: "😉", model.ReactionFade: "🥀",
	model.ReactionSun: "☀️", model.ReactionBirthday: "🎂", model.ReactionBomb: "💣", model.ReactionOK: "👌",
	model.ReactionPeace: "✌️", model.ReactionThanks: "🙏", model.ReactionPunch: "👊", model.ReactionShare: "🤝",
	model.ReactionPray: "🙏", model.ReactionNo: "🙅", model.ReactionBad: "👎", model.ReactionLoveYou: "🤟",
	model.ReactionSad: "😔", model.ReactionVerySad: "😢", model.ReactionCool: "😎", model.ReactionNerd: "🤓",
	model.ReactionBigSmile: "😁", model.ReactionSunglasses: "😎", model.ReactionNeutral: "😐", model.ReactionSadFace: "😞",
	model.ReactionBye: "👋", model.ReactionSleepy: "😴", model.ReactionWipe: "😅", model.ReactionDig: "🙄",
	model.ReactionAnguish: "😧", model.ReactionHandclap: "👏", model.ReactionAngryFace: "😠", model.ReactionFChair: "🙂",
	model.ReactionLChair: "🙂", model.ReactionRChair: "🙂", model.ReactionSilent: "🤐", model.ReactionSurprise: "😲",
	model.ReactionEmbarrassed: "😳", model.ReactionAfraid: "😨", model.ReactionSad2: "🙁", model.ReactionBigLaugh: "🤣",
	model.ReactionRich: "🤑", model.ReactionBeer: "🍺",
}

// emoji is what to show for a reaction; "" takes it back.
func emoji(icon string) string {
	if icon == "" {
		return ""
	}
	return firstOf(emojis[model.ReactionIcon(icon)], "👍")
}

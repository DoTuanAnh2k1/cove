package main

import (
	"encoding/json"
	"fmt"
	"os"
	"sync"
	"time"
)

// request is one line from the app. Only the fields this connector reads are listed.
type request struct {
	Type           string          `json:"type"`
	AccountID      string          `json:"account_id"`
	RequestID      string          `json:"request_id"`
	ConversationID string          `json:"conversation_id"`
	RemoteID       string          `json:"remote_id"`
	MessageID      string          `json:"message_id"`
	Text           string          `json:"text"`
	Caption        string          `json:"caption"`
	Filename       string          `json:"filename"`
	Mime           string          `json:"mime"`
	DataBase64     string          `json:"data_base64"`
	Path           string          `json:"path"`
	ReplyToID      string          `json:"reply_to_id"`
	ReplyToSender  string          `json:"reply_to_sender"`
	SessionBlob    string          `json:"session_blob"`
	Credentials    json.RawMessage `json:"credentials"`
}

func (r *request) chat() string {
	if r.ConversationID != "" {
		return r.ConversationID
	}
	return r.RemoteID
}

type object = map[string]any

var (
	outLock sync.Mutex
	// out is where answers go; tests replace it.
	out = func(line []byte) { _, _ = os.Stdout.Write(line) }
)

func send(msg object) {
	line, err := json.Marshal(msg)
	if err != nil {
		logf("could not encode a message: %v", err)
		return
	}
	outLock.Lock()
	defer outLock.Unlock()
	out(append(line, '\n'))
}

// logf must never be given message text, names or cookies.
func logf(format string, args ...any) {
	fmt.Fprintf(os.Stderr, "[instagram] "+format+"\n", args...)
}

func rfc3339(ms int64) string {
	return time.UnixMilli(ms).UTC().Format(time.RFC3339Nano)
}

func firstOf(values ...string) string {
	for _, v := range values {
		if v != "" {
			return v
		}
	}
	return ""
}

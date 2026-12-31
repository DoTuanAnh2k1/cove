// The Messenger connector: Facebook's web protocol through mautrix-meta, both for plain chats and
// for the end-to-end encrypted ones. It talks to the app in JSON lines on stdin and stdout.
package main

import (
	"bufio"
	"encoding/json"
	"errors"
	"io"
	"os"

	"github.com/rs/zerolog"
	zlog "github.com/rs/zerolog/log"
)

func main() {
	// Lower levels of the libraries' logs contain message contents and login tokens.
	zerolog.SetGlobalLevel(zerolog.WarnLevel)
	zlog.Logger = zerolog.New(quietLog{os.Stderr})
	sessions := map[string]*session{}
	in := bufio.NewReaderSize(os.Stdin, 1<<20)
	for {
		line, err := in.ReadBytes('\n')
		if len(line) > 1 {
			var req request
			if json.Unmarshal(line, &req) != nil {
				logf("ignored a line that is not JSON")
			} else if !handle(sessions, &req) {
				break
			}
		}
		if err != nil {
			if !errors.Is(err, io.EOF) {
				logf("stdin: %v", err)
			}
			break
		}
	}
	for _, s := range sessions {
		s.shutdown()
	}
}

// handle answers one request; false ends the program.
func handle(sessions map[string]*session, req *request) bool {
	if req.AccountID == "" {
		req.AccountID = os.Getenv("SHUTTLE_ACCOUNT_ID")
	}
	s := sessions[req.AccountID]
	switch req.Type {
	case "handshake":
		send(object{
			"type": "handshake_ok", "connector_id": "messenger", "version": "2.0.0",
			"capabilities": []string{"text", "media", "read_receipts", "groups"},
		})
	case "authenticate", "connect":
		if s != nil {
			s.shutdown()
			delete(sessions, req.AccountID)
		}
		s, err := newSession(req)
		if err != nil {
			send(object{"type": "error", "message": err.Error(), "account_id": req.AccountID})
			return true
		}
		sessions[req.AccountID] = s
		s.start()
	case "disconnect":
		if s != nil {
			s.shutdown()
			delete(sessions, req.AccountID)
		}
	case "shutdown":
		return false
	default:
		if s != nil {
			s.handle(req)
		} else if req.RequestID != "" {
			send(object{"type": "error", "message": notConnected, "account_id": req.AccountID, "request_id": req.RequestID})
		}
	}
	return true
}

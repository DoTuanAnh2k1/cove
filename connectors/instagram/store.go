package main

import (
	"context"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net/url"
	"os"
	"path/filepath"

	_ "github.com/mattn/go-sqlite3"
)

// chat is what this connector must remember about a conversation between runs.
type chat struct {
	ID       string // Instagram's short id, which its events and requests use
	Long     string // its long id, which only marking as read wants
	Key      int64  // the number uploads are filed under
	Group    bool
	Other    int64 // the other person of a chat between two
	Title    string
	Avatar   string
	Nicks    map[int64]string `json:",omitempty"`
	LastMS   int64
	ReadMS   int64
	ActiveMS int64 // everything up to here was read
	OldestID string
	More     bool // there is something before OldestID
	Muted    bool
	Hidden   bool   // a message request or spam
	Look     string `json:",omitempty"` // the theme the app was told
}

type person struct {
	Name     string
	Username string
	Avatar   string
}

func (p person) shown() string { return firstOf(p.Name, p.Username) }

// mediaRef is how to fetch a picture or file when the app asks for it.
type mediaRef struct {
	Kind     string `json:"kind"`
	Filename string `json:"filename,omitempty"`
	URL      string `json:"url,omitempty"`
}

type stored struct {
	ID      string // the app's id for it
	Sender  int64
	MS      int64
	Media   *mediaRef
	Expires int64
}

// store is encrypted as a whole (SQLCipher, linked in place of plain SQLite).
type store struct{ db *sql.DB }

// openDB opens a database with its key. The key is part of the address because the driver already
// reads the file while it opens a connection, which is too early for PRAGMA key.
func openDB(path string, key []byte) *sql.DB {
	db, _ := sql.Open("sqlite3", "file:"+path+"?_txlock=immediate&_journal_mode=WAL&_busy_timeout=10000&key="+
		url.QueryEscape("x'"+hex.EncodeToString(key)+"'"))
	return db
}

func opens(path string, key []byte) bool {
	db := openDB(path, key)
	defer db.Close()
	var n int
	return db.QueryRow(`SELECT count(*) FROM sqlite_master`).Scan(&n) == nil
}

// takeOver gives a database restored from a backup of another installation the key of this one.
func takeOver(path string, previous, key []byte) error {
	db := openDB(path, previous)
	defer db.Close()
	db.SetMaxOpenConns(1)
	if _, err := db.Exec(`PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode=DELETE;`); err != nil {
		return err
	}
	if _, err := db.Exec(`PRAGMA rekey = "x'` + hex.EncodeToString(key) + `'"`); err != nil {
		return err
	}
	_ = db.Close()
	if !opens(path, key) {
		return errors.New("it does not open with the new key")
	}
	return nil
}

func openStore(path string, key, previous []byte) (*store, error) {
	if len(key) != 32 {
		return nil, errors.New("the app gave no database key")
	}
	if _, err := os.Stat(path); err == nil && len(previous) == 32 && !opens(path, key) && opens(path, previous) {
		if err := takeOver(path, previous, key); err != nil {
			return nil, fmt.Errorf("could not take over the restored copy: %w", err)
		}
	}
	db := openDB(path, key)
	_, err := db.Exec(`
		CREATE TABLE IF NOT EXISTS chats (id TEXT PRIMARY KEY, data TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS people (id INTEGER PRIMARY KEY, name TEXT NOT NULL, username TEXT NOT NULL, avatar TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS messages (
			chat TEXT NOT NULL, id TEXT NOT NULL, sender INTEGER NOT NULL, ms INTEGER NOT NULL,
			media TEXT NOT NULL, expires INTEGER NOT NULL, PRIMARY KEY (chat, id));
		CREATE INDEX IF NOT EXISTS messages_ms ON messages (chat, ms);
		CREATE INDEX IF NOT EXISTS messages_expires ON messages (expires) WHERE expires > 0;
		CREATE TABLE IF NOT EXISTS notes (name TEXT PRIMARY KEY, value TEXT NOT NULL);`)
	if err != nil {
		_ = db.Close()
		return nil, err
	}
	// The marker keeps the app from ever making a new key while this file needs the current one.
	_ = os.Chmod(path, 0o600)
	_ = os.WriteFile(filepath.Join(filepath.Dir(path), "db-encrypted"), []byte("1"), 0o600)
	return &store{db}, nil
}

func (s *store) exec(query string, args ...any) {
	if _, err := s.db.ExecContext(context.Background(), query, args...); err != nil {
		logf("store: %v", err)
	}
}

func (s *store) saveChat(c chat) {
	data, _ := json.Marshal(c)
	s.exec(`INSERT INTO chats VALUES (?, ?) ON CONFLICT (id) DO UPDATE SET data=excluded.data`, c.ID, string(data))
}

func (s *store) savePerson(id int64, p person) {
	s.exec(`INSERT INTO people VALUES (?, ?, ?, ?)
		ON CONFLICT (id) DO UPDATE SET name=excluded.name, username=excluded.username, avatar=excluded.avatar`,
		id, p.Name, p.Username, p.Avatar)
}

func (s *store) note(name string) (value string) {
	_ = s.db.QueryRow(`SELECT value FROM notes WHERE name=?`, name).Scan(&value)
	return
}

func (s *store) setNote(name, value string) {
	s.exec(`INSERT INTO notes VALUES (?, ?) ON CONFLICT (name) DO UPDATE SET value=excluded.value`, name, value)
}

func (s *store) saveMessage(chatID string, m stored) {
	media := ""
	if m.Media != nil {
		raw, _ := json.Marshal(m.Media)
		media = string(raw)
	}
	s.exec(`INSERT INTO messages VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (chat, id) DO UPDATE SET
		sender=excluded.sender, ms=excluded.ms, media=excluded.media, expires=excluded.expires`,
		chatID, m.ID, m.Sender, m.MS, media, m.Expires)
}

// addMessage leaves a message that is already known as it is: the live connection may have stored a
// fuller copy, with its file, at the same moment.
func (s *store) addMessage(chatID string, m stored) {
	s.exec(`INSERT INTO messages VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (chat, id) DO NOTHING`,
		chatID, m.ID, m.Sender, m.MS, "", m.Expires)
}

func (s *store) one(query string, args ...any) *stored {
	var m stored
	var media string
	if s.db.QueryRow(`SELECT id, sender, ms, media, expires FROM messages `+query, args...).
		Scan(&m.ID, &m.Sender, &m.MS, &media, &m.Expires) != nil {
		return nil
	}
	if media != "" {
		m.Media = &mediaRef{}
		if json.Unmarshal([]byte(media), m.Media) != nil {
			return nil
		}
	}
	return &m
}

func (s *store) message(chatID, id string) *stored {
	return s.one(`WHERE chat=? AND id=?`, chatID, id)
}

// after is the message that follows a time, for asking for the page before it.
func (s *store) after(chatID string, ms int64) *stored {
	return s.one(`WHERE chat=? AND ms>? ORDER BY ms LIMIT 1`, chatID, ms)
}

func (s *store) latestFromOthers(chatID string, me int64) *stored {
	return s.one(`WHERE chat=? AND sender<>? ORDER BY ms DESC LIMIT 1`, chatID, me)
}

// drop forgets a message and the further files it had.
func (s *store) drop(chatID, id string) {
	s.exec(`DELETE FROM messages WHERE chat=? AND (id=? OR substr(id, 1, ?)=?)`, chatID, id, len(id)+1, id+"#")
}

// expired removes the messages whose time is up and says which they were.
func (s *store) expired(now int64) (gone [][2]string) {
	_ = s.each(`SELECT chat, id FROM messages WHERE expires > 0 AND expires <= `+fmt.Sprint(now), func(r *sql.Rows) error {
		var at [2]string
		err := r.Scan(&at[0], &at[1])
		gone = append(gone, at)
		return err
	})
	for _, at := range gone {
		s.exec(`DELETE FROM messages WHERE chat=? AND id=?`, at[0], at[1])
	}
	return
}

func (s *store) each(query string, row func(*sql.Rows) error) error {
	rows, err := s.db.Query(query)
	if err != nil {
		return err
	}
	defer rows.Close()
	for rows.Next() {
		if err = row(rows); err != nil {
			return err
		}
	}
	return rows.Err()
}

func (s *store) load() (chats map[string]chat, people map[int64]person, err error) {
	chats, people = map[string]chat{}, map[int64]person{}
	err = errors.Join(
		s.each(`SELECT data FROM chats`, func(r *sql.Rows) error {
			var raw string
			if err := r.Scan(&raw); err != nil {
				return err
			}
			var c chat
			if json.Unmarshal([]byte(raw), &c) == nil && c.ID != "" {
				chats[c.ID] = c
			}
			return nil
		}),
		s.each(`SELECT id, name, username, avatar FROM people`, func(r *sql.Rows) error {
			var id int64
			var p person
			if err := r.Scan(&id, &p.Name, &p.Username, &p.Avatar); err != nil {
				return err
			}
			people[id] = p
			return nil
		}),
	)
	return
}

func (s *store) latestFrom(chatID string, sender, until int64) *stored {
	return s.one(`WHERE chat=? AND sender=? AND ms<=? ORDER BY ms DESC LIMIT 1`, chatID, sender, until)
}

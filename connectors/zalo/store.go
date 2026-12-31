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
	"github.com/panoti/zca-go/model"
)

// chat is what this connector must remember about a conversation between runs.
type chat struct {
	ID     string // see chatKey
	Title  string // of a group; a person's chat takes the person's name
	Avatar string
	LastMS int64
	ReadMS int64
	Muted  bool
}

type person struct {
	Name   string
	Alias  string // the name the owner gave them on Zalo
	Avatar string
}

func (p person) shown() string { return firstOf(p.Alias, p.Name) }

// mediaRef is how to fetch a picture or file when the app asks for it.
type mediaRef struct {
	Kind     string `json:"kind"`
	Filename string `json:"filename,omitempty"`
	URL      string `json:"url,omitempty"`
	Sticker  int    `json:"sticker,omitempty"` // its address is looked up by number
}

// stored is a message as the store keeps it: enough to reply to it, mark it as read or fetch its
// file. The words themselves are needed for a reply, which Zalo wants with a copy of them.
type stored struct {
	ID      string // the app's id for it
	Quote   model.Quote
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
		CREATE TABLE IF NOT EXISTS people (id TEXT PRIMARY KEY, name TEXT NOT NULL, alias TEXT NOT NULL, avatar TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS messages (
			chat TEXT NOT NULL, id TEXT NOT NULL, msg TEXT NOT NULL, cli TEXT NOT NULL, sender TEXT NOT NULL,
			ms INTEGER NOT NULL, quote TEXT NOT NULL, media TEXT NOT NULL, expires INTEGER NOT NULL, PRIMARY KEY (chat, id));
		CREATE INDEX IF NOT EXISTS messages_msg ON messages (msg);
		CREATE INDEX IF NOT EXISTS messages_cli ON messages (chat, cli);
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

func (s *store) savePerson(id model.ID, p person) {
	s.exec(`INSERT INTO people VALUES (?, ?, ?, ?)
		ON CONFLICT (id) DO UPDATE SET name=excluded.name, alias=excluded.alias, avatar=excluded.avatar`,
		string(id), p.Name, p.Alias, p.Avatar)
}

func (s *store) note(name string) (value string) {
	_ = s.db.QueryRow(`SELECT value FROM notes WHERE name=?`, name).Scan(&value)
	return
}

func (s *store) setNote(name, value string) {
	s.exec(`INSERT INTO notes VALUES (?, ?) ON CONFLICT (name) DO UPDATE SET value=excluded.value`, name, value)
}

func (s *store) saveMessage(chatID string, m stored) {
	quote, _ := json.Marshal(m.Quote)
	media := ""
	if m.Media != nil {
		raw, _ := json.Marshal(m.Media)
		media = string(raw)
	}
	s.exec(`INSERT INTO messages VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (chat, id) DO UPDATE SET
		cli=excluded.cli, sender=excluded.sender, ms=excluded.ms, quote=excluded.quote, media=excluded.media, expires=excluded.expires`,
		chatID, m.ID, string(m.Quote.MsgID), string(m.Quote.CliMsgID), string(m.Quote.UIDFrom), m.MS, string(quote), media, m.Expires)
}

const messageFields = `SELECT id, quote, ms, media, expires FROM messages `

func readStored(row interface{ Scan(...any) error }) (*stored, error) {
	var m stored
	var quote, media string
	if err := row.Scan(&m.ID, &quote, &m.MS, &media, &m.Expires); err != nil {
		return nil, err
	}
	if err := json.Unmarshal([]byte(quote), &m.Quote); err != nil {
		return nil, err
	}
	if media != "" {
		m.Media = &mediaRef{}
		if err := json.Unmarshal([]byte(media), m.Media); err != nil {
			return nil, err
		}
	}
	return &m, nil
}

func (s *store) message(chatID, id string) *stored {
	m, err := readStored(s.db.QueryRow(messageFields+`WHERE chat=? AND id=?`, chatID, id))
	if err != nil {
		return nil
	}
	return m
}

// find looks a message up by Zalo's ids. The phone's old messages often come without the first
// one, so the second, which the sender's device made up, is tried with the sender.
func (s *store) find(chatID string, msg, cli, sender model.ID) *stored {
	if msg != "" && msg != "0" {
		if m, err := readStored(s.db.QueryRow(messageFields+`WHERE chat=? AND msg=?`, chatID, string(msg))); err == nil {
			return m
		}
	}
	if cli != "" && cli != "0" {
		if m, err := readStored(s.db.QueryRow(messageFields+`WHERE chat=? AND cli=? AND (sender=? OR ?='')`,
			chatID, string(cli), string(sender), string(sender))); err == nil {
			return m
		}
	}
	return nil
}

// learnID adds the id Zalo gave a message that was first seen without it.
func (s *store) learnID(chatID string, m *stored, msg model.ID) {
	m.Quote.MsgID = msg
	quote, _ := json.Marshal(m.Quote)
	s.exec(`UPDATE messages SET msg=?, quote=? WHERE chat=? AND id=?`, string(msg), string(quote), chatID, m.ID)
}

// unread lists the newest messages of others after a time.
func (s *store) unread(chatID string, me model.ID, after int64, limit int) (found []*stored) {
	rows, err := s.db.Query(messageFields+`WHERE chat=? AND ms>? AND sender<>? AND msg<>'' ORDER BY ms DESC LIMIT ?`, chatID, after, string(me), limit)
	if err != nil {
		return nil
	}
	defer rows.Close()
	for rows.Next() {
		if m, err := readStored(rows); err == nil {
			found = append(found, m)
		}
	}
	return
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

func (s *store) load() (chats map[string]chat, people map[model.ID]person, err error) {
	chats, people = map[string]chat{}, map[model.ID]person{}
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
		s.each(`SELECT id, name, alias, avatar FROM people`, func(r *sql.Rows) error {
			var id string
			var p person
			if err := r.Scan(&id, &p.Name, &p.Alias, &p.Avatar); err != nil {
				return err
			}
			people[model.ID(id)] = p
			return nil
		}),
	)
	return
}

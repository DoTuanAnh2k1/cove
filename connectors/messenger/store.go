package main

import (
	"context"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/url"
	"os"
	"path/filepath"

	_ "github.com/mattn/go-sqlite3"
)

// chat is what this connector must remember about a conversation between runs.
type chat struct {
	ID        int64
	Encrypted bool
	Group     bool
	Title     string
	Avatar    string // current picture address
	// Muted on Messenger: the time it ends (negative for good), and what the app was last told.
	MutedUntil int64
	Muted      bool
	// The oldest plain message fetched so far, where the next page of history starts.
	OldestMS int64
	OldestID string
	More     bool // older messages exist on Facebook
	LastMS   int64
	ReadMS   int64
	// The newest message from someone else, which an encrypted read receipt has to name.
	LastInID     string
	LastInSender int64
	// How far back the backup of an encrypted chat was read.
	ArchiveMS   int64
	ArchiveDone bool
	// The plain thread an encrypted chat continues, and whether it holds nothing.
	OpenThread int64
	NoPlain    bool
	// The theme set on Messenger, a bubble colour of the chat's own, and what the app was last told.
	Theme int64
	Color int64
	Look  string
}

type contact struct {
	Name   string
	Avatar string
}

// mediaRef is how to fetch a picture or file again when the app asks for it.
type mediaRef struct {
	Kind     string `json:"kind"`
	Filename string `json:"filename,omitempty"`
	Mime     string `json:"mime,omitempty"`
	// Plain chats: a signed address that expires.
	URL string `json:"url,omitempty"`
	MS  int64  `json:"ms,omitempty"`
	// Encrypted chats.
	Transport []byte `json:"transport,omitempty"`
	WAType    string `json:"wa_type,omitempty"`
	Object    string `json:"object,omitempty"`
	Path      string `json:"path,omitempty"` // newer than the one in Transport
	Chat      int64  `json:"chat,omitempty"`
}

// store shares the account's database file with the encryption keys kept by whatsmeow, which is
// why the whole file is encrypted (SQLCipher, linked in place of plain SQLite).
type store struct{ db *sql.DB }

// openDB opens a database with its key. The key is part of the address because the driver already
// reads the file while it opens a connection, which is too early for PRAGMA key.
func openDB(path string, key []byte) *sql.DB {
	db, _ := sql.Open("sqlite3", "file:"+path+"?_foreign_keys=on&_txlock=immediate&_journal_mode=WAL&_busy_timeout=10000&key="+
		url.QueryEscape("x'"+hex.EncodeToString(key)+"'"))
	return db
}

func plaintext(path string) bool {
	f, err := os.Open(path)
	if err != nil {
		return false
	}
	defer f.Close()
	head := make([]byte, 16)
	_, err = io.ReadFull(f, head)
	return err == nil && string(head) == "SQLite format 3\x00"
}

// seal replaces a database with a copy encrypted under key. The old one is unencrypted (from an
// older version) or, with a previous key, came from a backup of another installation. It goes
// only once the copy was read back.
func seal(path string, previous, key []byte) error {
	fresh := path + ".sealing"
	_ = os.Remove(fresh)
	var old *sql.DB
	var err error
	if previous != nil {
		old = openDB(path, previous)
	} else if old, err = sql.Open("sqlite3", "file:"+path+"?_busy_timeout=10000"); err != nil {
		return err
	}
	old.SetMaxOpenConns(1)
	var before int
	_, err = old.Exec(`PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode=DELETE;`)
	if err == nil {
		err = old.QueryRow(`SELECT count(*) FROM sqlite_master`).Scan(&before)
	}
	if err == nil {
		_, err = old.Exec(`ATTACH DATABASE ? AS sealed KEY "x'`+hex.EncodeToString(key)+`'"`, fresh)
	}
	if err == nil {
		_, err = old.Exec(`SELECT sqlcipher_export('sealed')`)
	}
	if err == nil {
		_, err = old.Exec(`DETACH DATABASE sealed`)
	}
	_ = old.Close()
	if err != nil {
		_ = os.Remove(fresh)
		return err
	}
	copied := openDB(fresh, key)
	var after int
	var health string
	err = errors.Join(copied.QueryRow(`SELECT count(*) FROM sqlite_master`).Scan(&after), copied.QueryRow(`PRAGMA integrity_check`).Scan(&health))
	_, _ = copied.Exec(`PRAGMA wal_checkpoint(TRUNCATE)`)
	_ = copied.Close()
	if err != nil || after != before || health != "ok" || plaintext(fresh) {
		_ = os.Remove(fresh)
		return errors.Join(errors.New("the encrypted copy is not complete"), err)
	}
	if err = os.Chmod(fresh, 0o600); err != nil {
		return err
	}
	if err = os.Rename(fresh, path); err != nil {
		return err
	}
	for _, rest := range []string{path + "-wal", path + "-shm", fresh + "-wal", fresh + "-shm"} {
		_ = os.Remove(rest)
	}
	return nil
}

func opens(path string, key []byte) bool {
	db := openDB(path, key)
	defer db.Close()
	var n int
	return db.QueryRow(`SELECT count(*) FROM sqlite_master`).Scan(&n) == nil
}

func openStore(path string, key, previous []byte) (*store, error) {
	if len(key) != 32 {
		return nil, errors.New("the app gave no database key")
	}
	if plaintext(path) {
		if err := seal(path, nil, key); err != nil {
			return nil, fmt.Errorf("could not encrypt it: %w", err)
		}
	} else if len(previous) == 32 && !opens(path, key) && opens(path, previous) {
		if err := seal(path, previous, key); err != nil {
			return nil, fmt.Errorf("could not take over the restored copy: %w", err)
		}
	}
	db := openDB(path, key)
	_, err := db.Exec(`
		CREATE TABLE IF NOT EXISTS shuttle_chats (id INTEGER PRIMARY KEY, data TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS shuttle_contacts (id INTEGER PRIMARY KEY, name TEXT NOT NULL, avatar TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS shuttle_media (message_id TEXT PRIMARY KEY, data TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS shuttle_links (thread_key INTEGER PRIMARY KEY, chat INTEGER NOT NULL);
		CREATE TABLE IF NOT EXISTS shuttle_nicknames (thread_key INTEGER, person INTEGER, name TEXT NOT NULL, PRIMARY KEY (thread_key, person));
		CREATE TABLE IF NOT EXISTS shuttle_looks (theme INTEGER PRIMARY KEY, data TEXT NOT NULL);`)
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

func (s *store) saveChat(c *chat) {
	data, _ := json.Marshal(c)
	s.exec(`INSERT INTO shuttle_chats VALUES (?, ?) ON CONFLICT (id) DO UPDATE SET data=excluded.data`, c.ID, string(data))
}

func (s *store) saveContact(id int64, c contact) {
	s.exec(`INSERT INTO shuttle_contacts VALUES (?, ?, ?)
		ON CONFLICT (id) DO UPDATE SET name=excluded.name, avatar=excluded.avatar`, id, c.Name, c.Avatar)
}

func (s *store) saveLink(threadKey, chatID int64) {
	s.exec(`INSERT INTO shuttle_links VALUES (?, ?) ON CONFLICT (thread_key) DO UPDATE SET chat=excluded.chat`, threadKey, chatID)
}

func (s *store) saveNickname(at nickKey, name string) {
	if name == "" {
		s.exec(`DELETE FROM shuttle_nicknames WHERE thread_key=? AND person=?`, at.thread, at.person)
		return
	}
	s.exec(`INSERT INTO shuttle_nicknames VALUES (?, ?, ?)
		ON CONFLICT (thread_key, person) DO UPDATE SET name=excluded.name`, at.thread, at.person, name)
}

func (s *store) saveLook(theme int64, data string) {
	s.exec(`INSERT INTO shuttle_looks VALUES (?, ?) ON CONFLICT (theme) DO UPDATE SET data=excluded.data`, theme, data)
}

func (s *store) loadLooks() (nicks map[nickKey]string, looks map[int64]look, err error) {
	nicks, looks = map[nickKey]string{}, map[int64]look{}
	err = errors.Join(
		s.each(`SELECT thread_key, person, name FROM shuttle_nicknames`, func(r *sql.Rows) error {
			var at nickKey
			var name string
			if err := r.Scan(&at.thread, &at.person, &name); err != nil {
				return err
			}
			nicks[at] = name
			return nil
		}),
		s.each(`SELECT theme, data FROM shuttle_looks`, func(r *sql.Rows) error {
			var theme int64
			var raw string
			if err := r.Scan(&theme, &raw); err != nil {
				return err
			}
			var l look
			if json.Unmarshal([]byte(raw), &l) == nil {
				looks[theme] = l
			}
			return nil
		}),
	)
	return
}

func (s *store) saveMedia(messageID string, ref *mediaRef) {
	data, _ := json.Marshal(ref)
	s.exec(`INSERT INTO shuttle_media VALUES (?, ?) ON CONFLICT (message_id) DO UPDATE SET data=excluded.data`, messageID, string(data))
}

func (s *store) media(messageID string) (*mediaRef, error) {
	var raw string
	err := s.db.QueryRow(`SELECT data FROM shuttle_media WHERE message_id=?`, messageID).Scan(&raw)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	} else if err != nil {
		return nil, err
	}
	var ref mediaRef
	return &ref, json.Unmarshal([]byte(raw), &ref)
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

func (s *store) load() (chats map[int64]*chat, contacts map[int64]contact, links map[int64]int64, err error) {
	chats, contacts, links = map[int64]*chat{}, map[int64]contact{}, map[int64]int64{}
	err = errors.Join(
		s.each(`SELECT data FROM shuttle_chats`, func(r *sql.Rows) error {
			var raw string
			if err := r.Scan(&raw); err != nil {
				return err
			}
			var c chat
			if json.Unmarshal([]byte(raw), &c) == nil && c.ID != 0 {
				chats[c.ID] = &c
			}
			return nil
		}),
		s.each(`SELECT id, name, avatar FROM shuttle_contacts`, func(r *sql.Rows) error {
			var id int64
			var c contact
			if err := r.Scan(&id, &c.Name, &c.Avatar); err != nil {
				return err
			}
			contacts[id] = c
			return nil
		}),
		s.each(`SELECT thread_key, chat FROM shuttle_links`, func(r *sql.Rows) error {
			var key, id int64
			if err := r.Scan(&key, &id); err != nil {
				return err
			}
			links[key] = id
			return nil
		}),
	)
	return
}

//! `calendar/calendar.sqlite`: its own file, so a large sync never holds the lock that chat
//! operations take on `app.sqlite`. Sealed with SQLCipher, because a copied cache would name the
//! people and places in the person's week.

use super::model::*;
use crate::db::{DbError, CALENDAR_DB_PURPOSE};
use chrono::Utc;
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::Path;
use uuid::Uuid;

const SCHEMA: &str = "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;
    CREATE TABLE IF NOT EXISTS calendar_accounts (
        id TEXT PRIMARY KEY,
        provider TEXT NOT NULL,
        identity TEXT NOT NULL,
        name TEXT NOT NULL,
        group_label TEXT NOT NULL DEFAULT '',
        status TEXT NOT NULL DEFAULT 'ok',
        read_only INTEGER NOT NULL DEFAULT 0,
        last_sync_at TEXT,
        last_error TEXT,
        created_at TEXT NOT NULL,
        UNIQUE(provider, identity)
    );
    CREATE TABLE IF NOT EXISTS calendars (
        id TEXT PRIMARY KEY,
        account_id TEXT NOT NULL REFERENCES calendar_accounts(id) ON DELETE CASCADE,
        remote_id TEXT NOT NULL,
        name TEXT NOT NULL,
        remote_color TEXT,
        user_color TEXT,
        access_role TEXT NOT NULL DEFAULT '',
        is_primary INTEGER NOT NULL DEFAULT 0,
        timezone TEXT,
        visible INTEGER NOT NULL DEFAULT 1,
        sync_cursor TEXT,
        window_start TEXT,
        window_end TEXT,
        last_error TEXT,
        UNIQUE(account_id, remote_id)
    );
    CREATE TABLE IF NOT EXISTS calendar_events (
        id TEXT PRIMARY KEY,
        calendar_id TEXT NOT NULL REFERENCES calendars(id) ON DELETE CASCADE,
        remote_id TEXT NOT NULL,
        ical_uid TEXT,
        series_id TEXT,
        status TEXT NOT NULL DEFAULT '',
        title TEXT NOT NULL DEFAULT '',
        location TEXT,
        description TEXT,
        start_utc TEXT,
        end_utc TEXT,
        start_date TEXT,
        end_date TEXT,
        all_day INTEGER NOT NULL DEFAULT 0,
        tzid TEXT,
        organizer TEXT,
        attendees TEXT,
        self_response TEXT,
        join_url TEXT,
        web_url TEXT,
        busy INTEGER NOT NULL DEFAULT 1,
        UNIQUE(calendar_id, remote_id)
    );
    CREATE INDEX IF NOT EXISTS idx_cal_events_time ON calendar_events(start_utc, end_utc);
    CREATE INDEX IF NOT EXISTS idx_cal_events_date ON calendar_events(start_date, end_date);
    CREATE INDEX IF NOT EXISTS idx_cal_events_series ON calendar_events(calendar_id, series_id);";

pub type Result<T> = std::result::Result<T, rusqlite::Error>;

pub struct CalendarStore {
    conn: Mutex<Connection>,
}

/// An event with the calendar and account it sits in.
#[derive(Debug, Clone)]
pub struct StoredEvent {
    pub id: String,
    pub calendar_id: String,
    pub calendar_name: String,
    pub color: Option<String>,
    pub account_id: String,
    pub account_name: String,
    pub event: EventRecord,
}

const EVENT_SELECT: &str =
    "SELECT e.id, e.calendar_id, c.name, COALESCE(c.user_color, c.remote_color),
        a.id, a.name, e.remote_id, e.ical_uid, e.series_id, e.status, e.title, e.location,
        e.description, e.start_utc, e.end_utc, e.start_date, e.end_date, e.all_day, e.tzid,
        e.organizer, e.attendees, e.self_response, e.join_url, e.web_url, e.busy
    FROM calendar_events e
    JOIN calendars c ON c.id = e.calendar_id
    JOIN calendar_accounts a ON a.id = c.account_id";

fn map_event(row: &Row<'_>) -> Result<StoredEvent> {
    let organizer: Option<String> = row.get(19)?;
    let attendees: Option<String> = row.get(20)?;
    Ok(StoredEvent {
        id: row.get(0)?,
        calendar_id: row.get(1)?,
        calendar_name: row.get(2)?,
        color: row.get(3)?,
        account_id: row.get(4)?,
        account_name: row.get(5)?,
        event: EventRecord {
            remote_id: row.get(6)?,
            ical_uid: row.get(7)?,
            series_id: row.get(8)?,
            status: row.get(9)?,
            title: row.get(10)?,
            location: row.get(11)?,
            description: row.get(12)?,
            start_utc: row.get(13)?,
            end_utc: row.get(14)?,
            start_date: row.get(15)?,
            end_date: row.get(16)?,
            all_day: row.get::<_, i64>(17)? != 0,
            tzid: row.get(18)?,
            organizer: organizer.and_then(|s| serde_json::from_str(&s).ok()),
            attendees: attendees
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default(),
            self_response: row.get(21)?,
            join_url: row.get(22)?,
            web_url: row.get(23)?,
            busy: row.get::<_, i64>(24)? != 0,
        },
    })
}

impl CalendarStore {
    pub fn open(data_dir: &Path) -> std::result::Result<Self, DbError> {
        let dir = data_dir.join("calendar");
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let path = dir.join("calendar.sqlite");
        // The chat store normally initialises the key first; a calendar opened alone sets it too.
        crate::crypto::init(data_dir);
        #[cfg(test)]
        crate::crypto::use_test_key();
        let conn = crate::db::open_sealed(&path, CALENDAR_DB_PURPOSE)?;
        crate::db::restrict_db_files(&path);
        Self::with(conn).map_err(DbError::from)
    }

    pub fn in_memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(conn: Connection) -> Result<Self> {
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn accounts(&self) -> Result<Vec<CalendarAccount>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, provider, identity, name, group_label, status, read_only, last_sync_at,
                    last_error FROM calendar_accounts ORDER BY created_at",
        )?;
        let mut accounts = stmt
            .query_map([], |row| {
                Ok(CalendarAccount {
                    id: row.get(0)?,
                    provider: row.get(1)?,
                    identity: row.get(2)?,
                    name: row.get(3)?,
                    group_label: row.get(4)?,
                    status: row.get(5)?,
                    read_only: row.get::<_, i64>(6)? != 0,
                    last_sync_at: row.get(7)?,
                    last_error: row.get(8)?,
                    calendars: Vec::new(),
                })
            })?
            .collect::<Result<Vec<_>>>()?;
        for account in &mut accounts {
            account.calendars = calendars_of(&conn, &account.id)?;
        }
        Ok(accounts)
    }

    pub fn account(&self, id: &str) -> Result<Option<CalendarAccount>> {
        Ok(self.accounts()?.into_iter().find(|a| a.id == id))
    }

    /// Adds the account, or refreshes the one already signed in as this identity. Returns its id.
    pub fn save_account(&self, provider: &str, identity: &str, read_only: bool) -> Result<String> {
        let conn = self.conn.lock();
        let existing: Option<String> = conn
            .query_row(
                "SELECT id FROM calendar_accounts WHERE provider = ?1 AND identity = ?2",
                params![provider, identity],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            conn.execute(
                "UPDATE calendar_accounts SET status = ?2, read_only = ?3, last_error = NULL WHERE id = ?1",
                params![id, STATUS_OK, read_only],
            )?;
            return Ok(id);
        }
        let id = format!("cal-{}", Uuid::new_v4());
        conn.execute(
            "INSERT INTO calendar_accounts (id, provider, identity, name, status, read_only, created_at)
             VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6)",
            params![id, provider, identity, STATUS_OK, read_only, fmt_instant(Utc::now())],
        )?;
        Ok(id)
    }

    pub fn update_account(
        &self,
        id: &str,
        name: Option<&str>,
        group_label: Option<&str>,
    ) -> Result<()> {
        self.conn.lock().execute(
            "UPDATE calendar_accounts SET name = COALESCE(?2, name),
                    group_label = COALESCE(?3, group_label) WHERE id = ?1",
            params![id, name, group_label],
        )?;
        Ok(())
    }

    /// Records the outcome of a sync. Success stamps `last_sync_at`.
    pub fn set_sync_state(&self, id: &str, status: &str, error: Option<&str>) -> Result<()> {
        let synced = (status == STATUS_OK).then(|| fmt_instant(Utc::now()));
        self.conn.lock().execute(
            "UPDATE calendar_accounts SET status = ?2, last_error = ?3,
                    last_sync_at = COALESCE(?4, last_sync_at) WHERE id = ?1",
            params![id, status, error, synced],
        )?;
        Ok(())
    }

    pub fn delete_account(&self, id: &str) -> Result<()> {
        self.conn
            .lock()
            .execute("DELETE FROM calendar_accounts WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Mirrors the provider's calendar list; visibility and colour chosen here are kept.
    pub fn replace_calendars(&self, account_id: &str, remote: &[RemoteCalendar]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let known: Vec<String> = calendars_of(&tx, account_id)?
            .into_iter()
            .map(|c| c.remote_id)
            .collect();
        for gone in known
            .iter()
            .filter(|id| !remote.iter().any(|r| &r.remote_id == *id))
        {
            tx.execute(
                "DELETE FROM calendars WHERE account_id = ?1 AND remote_id = ?2",
                params![account_id, gone],
            )?;
        }
        for cal in remote {
            tx.execute(
                "INSERT INTO calendars (id, account_id, remote_id, name, remote_color, access_role,
                                        is_primary, timezone, visible)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(account_id, remote_id) DO UPDATE SET
                    name = excluded.name, remote_color = excluded.remote_color,
                    access_role = excluded.access_role, is_primary = excluded.is_primary,
                    timezone = excluded.timezone",
                params![
                    Uuid::new_v4().to_string(),
                    account_id,
                    cal.remote_id,
                    cal.name,
                    cal.color,
                    cal.access_role,
                    cal.is_primary,
                    cal.timezone,
                    cal.selected || cal.is_primary,
                ],
            )?;
        }
        tx.commit()
    }

    pub fn set_calendar_prefs(
        &self,
        calendar_id: &str,
        visible: Option<bool>,
        color: Option<&str>,
    ) -> Result<()> {
        self.conn.lock().execute(
            "UPDATE calendars SET visible = COALESCE(?2, visible),
                    user_color = COALESCE(?3, user_color) WHERE id = ?1",
            params![calendar_id, visible, color],
        )?;
        Ok(())
    }

    pub fn set_calendar_error(&self, calendar_id: &str, error: Option<&str>) -> Result<()> {
        self.conn.lock().execute(
            "UPDATE calendars SET last_error = ?2 WHERE id = ?1",
            params![calendar_id, error],
        )?;
        Ok(())
    }

    /// Applies one round of changes and its new cursor together. `full` replaces everything the
    /// calendar held; events outside `window` are not kept.
    pub fn apply_sync(
        &self,
        calendar_id: &str,
        changes: &[Change],
        full: bool,
        cursor: Option<&str>,
        window: Window,
    ) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        if full {
            tx.execute(
                "DELETE FROM calendar_events WHERE calendar_id = ?1",
                params![calendar_id],
            )?;
        }
        for change in changes {
            match change {
                Change::Upsert(event) if window.overlaps(event) => {
                    upsert_event(&tx, calendar_id, event)?
                }
                Change::Upsert(event) => remove_event(&tx, calendar_id, &event.remote_id)?,
                Change::Remove(id) => remove_event(&tx, calendar_id, id)?,
            }
        }
        if full {
            tx.execute(
                "UPDATE calendars SET sync_cursor = ?2, window_start = ?3, window_end = ?4,
                        last_error = NULL WHERE id = ?1",
                params![
                    calendar_id,
                    cursor,
                    fmt_instant(window.start),
                    fmt_instant(window.end)
                ],
            )?;
        } else {
            tx.execute(
                "UPDATE calendars SET sync_cursor = ?2, last_error = NULL WHERE id = ?1",
                params![calendar_id, cursor],
            )?;
        }
        tx.commit()
    }

    /// Events of visible calendars that overlap the range. Timed events compare against the
    /// instants, all-day events against the viewer's local dates (both ends exclusive).
    pub fn events_between(
        &self,
        start_utc: &str,
        end_utc: &str,
        start_date: &str,
        end_date: &str,
    ) -> Result<Vec<StoredEvent>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(&format!(
            "{EVENT_SELECT} WHERE c.visible = 1 AND (
                (e.all_day = 0 AND e.start_utc < ?2 AND e.end_utc > ?1)
                OR (e.all_day = 1 AND e.start_date < ?4 AND e.end_date > ?3))
             ORDER BY COALESCE(e.start_utc, e.start_date)"
        ))?;
        let rows = stmt.query_map(params![start_utc, end_utc, start_date, end_date], map_event)?;
        rows.collect()
    }

    /// The synced instances of one event or series.
    pub fn events_for_remote(
        &self,
        calendar_id: &str,
        remote_id: &str,
    ) -> Result<Vec<StoredEvent>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(&format!(
            "{EVENT_SELECT} WHERE e.calendar_id = ?1 AND (e.remote_id = ?2 OR e.series_id = ?2)"
        ))?;
        let rows = stmt.query_map(params![calendar_id, remote_id], map_event)?;
        rows.collect()
    }

    pub fn event(&self, id: &str) -> Result<Option<StoredEvent>> {
        self.conn
            .lock()
            .query_row(
                &format!("{EVENT_SELECT} WHERE e.id = ?1"),
                params![id],
                map_event,
            )
            .optional()
    }
}

fn calendars_of(conn: &Connection, account_id: &str) -> Result<Vec<CalendarInfo>> {
    let mut stmt = conn.prepare(
        "SELECT id, account_id, remote_id, name, COALESCE(user_color, remote_color), access_role,
                is_primary, visible, last_error, sync_cursor, window_start, window_end
         FROM calendars WHERE account_id = ?1 ORDER BY is_primary DESC, name COLLATE NOCASE",
    )?;
    let rows = stmt.query_map(params![account_id], |row| {
        Ok(CalendarInfo {
            id: row.get(0)?,
            account_id: row.get(1)?,
            remote_id: row.get(2)?,
            name: row.get(3)?,
            color: row.get(4)?,
            access_role: row.get(5)?,
            is_primary: row.get::<_, i64>(6)? != 0,
            visible: row.get::<_, i64>(7)? != 0,
            last_error: row.get(8)?,
            sync_cursor: row.get(9)?,
            window_start: row.get(10)?,
            window_end: row.get(11)?,
        })
    })?;
    rows.collect()
}

fn remove_event(conn: &Connection, calendar_id: &str, remote_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM calendar_events WHERE calendar_id = ?1 AND (remote_id = ?2 OR series_id = ?2)",
        params![calendar_id, remote_id],
    )?;
    Ok(())
}

fn upsert_event(conn: &Connection, calendar_id: &str, e: &EventRecord) -> Result<()> {
    let organizer = e
        .organizer
        .as_ref()
        .and_then(|o| serde_json::to_string(o).ok());
    let attendees = serde_json::to_string(&e.attendees).ok();
    conn.execute(
        "INSERT INTO calendar_events (id, calendar_id, remote_id, ical_uid, series_id, status,
            title, location, description, start_utc, end_utc, start_date, end_date, all_day, tzid,
            organizer, attendees, self_response, join_url, web_url, busy)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                 ?19, ?20, ?21)
         ON CONFLICT(calendar_id, remote_id) DO UPDATE SET
            ical_uid = excluded.ical_uid, series_id = excluded.series_id, status = excluded.status,
            title = excluded.title, location = excluded.location,
            description = excluded.description, start_utc = excluded.start_utc,
            end_utc = excluded.end_utc, start_date = excluded.start_date,
            end_date = excluded.end_date, all_day = excluded.all_day, tzid = excluded.tzid,
            organizer = excluded.organizer, attendees = excluded.attendees,
            self_response = excluded.self_response, join_url = excluded.join_url,
            web_url = excluded.web_url, busy = excluded.busy",
        params![
            Uuid::new_v4().to_string(),
            calendar_id,
            e.remote_id,
            e.ical_uid,
            e.series_id,
            e.status,
            e.title,
            e.location,
            e.description,
            e.start_utc,
            e.end_utc,
            e.start_date,
            e.end_date,
            e.all_day,
            e.tzid,
            organizer,
            attendees,
            e.self_response,
            e.join_url,
            e.web_url,
            e.busy,
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::model::*;
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    const TEST_KEY: [u8; 32] = [7u8; 32];

    fn sibling(path: &Path, suffix: &str) -> PathBuf {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    fn calendar_path(data_dir: &Path) -> PathBuf {
        data_dir.join("calendar").join("calendar.sqlite")
    }

    /// A plaintext database as an older build left it.
    fn seed_plaintext(data_dir: &Path) {
        let path = calendar_path(data_dir);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(
            "INSERT INTO calendar_accounts (id, provider, identity, name, created_at)
             VALUES ('a1', 'google', 'me@example.com', 'me@example.com', '2026-12-01T00:00:00.000Z');
             INSERT INTO calendars (id, account_id, remote_id, name, is_primary)
             VALUES ('c1', 'a1', 'primary', 'Primary', 1);
             INSERT INTO calendar_events (id, calendar_id, remote_id, title, start_utc, end_utc)
             VALUES ('e1', 'c1', 'r1', 'Dentist with Alice', '2026-12-06T09:00:00.000Z', '2026-12-06T09:30:00.000Z'),
                    ('e2', 'c1', 'r2', 'Lunch with Bob', '2026-12-06T12:00:00.000Z', '2026-12-06T13:00:00.000Z');",
        )
        .unwrap();
    }

    fn titles(store: &CalendarStore) -> Vec<String> {
        let mut titles: Vec<String> = store
            .events_between(
                "2000-01-01T00:00:00.000Z",
                "2100-01-01T00:00:00.000Z",
                "2000-01-01",
                "2100-01-01",
            )
            .unwrap()
            .into_iter()
            .map(|e| e.event.title)
            .collect();
        titles.sort();
        titles
    }

    fn writes_nothing_plaintext(data_dir: &Path) {
        for entry in fs::read_dir(data_dir.join("calendar")).unwrap() {
            let bytes = fs::read(entry.unwrap().path()).unwrap();
            assert_ne!(&bytes[..bytes.len().min(16)], b"SQLite format 3\0");
            assert!(!contains(&bytes, b"Dentist with Alice"));
            assert!(!contains(&bytes, b"me@example.com"));
        }
    }

    #[test]
    fn a_calendar_database_is_sealed_at_rest_and_keeps_its_rows() {
        let dir = tempfile::tempdir().unwrap();
        let store = CalendarStore::open(dir.path()).unwrap();
        let account = store
            .save_account(PROVIDER_GOOGLE, "me@example.com", false)
            .unwrap();
        store
            .replace_calendars(
                &account,
                &[RemoteCalendar {
                    remote_id: "primary".into(),
                    name: "Primary".into(),
                    access_role: "owner".into(),
                    is_primary: true,
                    ..Default::default()
                }],
            )
            .unwrap();
        let calendar = store.account(&account).unwrap().unwrap().calendars[0]
            .id
            .clone();
        let now = Utc::now();
        store
            .apply_sync(
                &calendar,
                &[Change::Upsert(Box::new(EventRecord {
                    remote_id: "r1".into(),
                    title: "Dentist with Alice".into(),
                    start_utc: Some(fmt_instant(now)),
                    end_utc: Some(fmt_instant(now + chrono::Duration::hours(1))),
                    ..Default::default()
                }))],
                true,
                Some("cursor"),
                Window::around(now),
            )
            .unwrap();
        drop(store);

        writes_nothing_plaintext(dir.path());
        let reopened = CalendarStore::open(dir.path()).unwrap();
        assert_eq!(titles(&reopened), ["Dentist with Alice"]);
    }

    #[test]
    fn a_plaintext_calendar_database_is_encrypted_once_with_every_row_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = calendar_path(dir.path());
        seed_plaintext(dir.path());
        assert_eq!(&fs::read(&path).unwrap()[..16], b"SQLite format 3\0");

        let store = CalendarStore::open(dir.path()).unwrap();
        assert_eq!(titles(&store), ["Dentist with Alice", "Lunch with Bob"]);
        drop(store);
        assert_ne!(&fs::read(&path).unwrap()[..15], b"SQLite format 3");
        assert!(!sibling(&path, ".enc-migrating").exists());
        assert!(!sibling(&path, ".plaintext-bak").exists());

        let again = CalendarStore::open(dir.path()).unwrap();
        assert_eq!(titles(&again), ["Dentist with Alice", "Lunch with Bob"]);
        assert!(
            !sibling(&path, ".plaintext-bak").exists(),
            "a sealed database is not rewritten again"
        );
    }

    #[test]
    fn an_interrupted_encryption_recovers_from_the_original_or_the_verified_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = calendar_path(dir.path());
        seed_plaintext(dir.path());
        // A crash during the export leaves a half-written copy beside the intact original.
        let tmp = sibling(&path, ".enc-migrating");
        fs::copy(&path, &tmp).unwrap();
        let mut half = fs::read(&tmp).unwrap();
        half.truncate(half.len() / 2);
        fs::write(&tmp, &half).unwrap();

        let store = CalendarStore::open(dir.path()).unwrap();
        assert_eq!(titles(&store), ["Dentist with Alice", "Lunch with Bob"]);
        drop(store);
        assert!(!tmp.exists(), "the untrusted copy is dropped");

        // A crash between the two renames leaves the verified copy and the plaintext aside.
        let dir = tempfile::tempdir().unwrap();
        let path = calendar_path(dir.path());
        seed_plaintext(dir.path());
        let sealed = dir.path().join("sealed.sqlite");
        fs::copy(&path, &sealed).unwrap();
        crate::db::rewrite_database(&sealed, CALENDAR_DB_PURPOSE, None, &TEST_KEY).unwrap();
        fs::rename(&path, sibling(&path, ".plaintext-bak")).unwrap();
        let tmp = sibling(&path, ".enc-migrating");
        fs::copy(&sealed, &tmp).unwrap();

        let store = CalendarStore::open(dir.path()).unwrap();
        assert_eq!(titles(&store), ["Dentist with Alice", "Lunch with Bob"]);
        drop(store);
        assert!(!tmp.exists() && !sibling(&path, ".plaintext-bak").exists());
    }

    #[test]
    fn a_calendar_database_from_another_install_fails_clearly_and_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = calendar_path(dir.path());
        seed_plaintext(dir.path());
        crate::db::rewrite_database(&path, CALENDAR_DB_PURPOSE, None, &[3u8; 32]).unwrap();
        let before = fs::read(&path).unwrap();

        let err = match CalendarStore::open(dir.path()) {
            Ok(_) => panic!("a foreign key must not open the calendar database"),
            Err(e) => e,
        };
        assert!(err.to_string().contains("left untouched"), "{err}");
        assert_eq!(fs::read(&path).unwrap(), before, "the file is unchanged");
    }
}

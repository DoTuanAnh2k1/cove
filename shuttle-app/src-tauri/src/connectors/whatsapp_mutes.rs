//! Which chats are muted on WhatsApp. GOWA keeps this in its session store but its API leaves it
//! out, so it is read from the file: read only, and nothing but this one table.

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMute {
    pub our_jid: String,
    pub chat_jid: String,
    /// Unix seconds. A mute without an end is far in the future.
    pub until: i64,
}

pub(super) fn read(data_dir: &Path) -> Result<Vec<StoredMute>, String> {
    let key = crate::crypto::subkey("gowa-db")?;
    let path = data_dir.join("gowa").join("storages").join("whatsapp.db");
    read_from(&path, &key).map_err(|e| e.to_string())
}

fn read_from(path: &Path, key: &[u8; 32]) -> rusqlite::Result<Vec<StoredMute>> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let mut pragma = Zeroizing::new(String::from("PRAGMA key = \"x'"));
    for byte in key {
        pragma.push_str(&format!("{byte:02x}"));
    }
    pragma.push_str("'\";");
    conn.execute_batch(&pragma)?;
    conn.busy_timeout(Duration::from_millis(300))?;
    let mut rows = conn.prepare(
        "SELECT our_jid, chat_jid, muted_until FROM whatsmeow_chat_settings WHERE muted_until <> 0",
    )?;
    let found = rows.query_map([], |r| {
        Ok(StoredMute {
            our_jid: r.get(0)?,
            chat_jid: r.get(1)?,
            until: r.get(2)?,
        })
    })?;
    found.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_muted_chats_are_read_while_the_store_is_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("whatsapp.db");
        let writer = Connection::open(&path).unwrap();
        writer
            .execute_batch(&format!(
                "PRAGMA key = \"x'{}'\"; PRAGMA journal_mode = WAL;
                 CREATE TABLE whatsmeow_chat_settings
                   (our_jid TEXT, chat_jid TEXT, muted_until BIGINT, pinned BOOLEAN, archived BOOLEAN);
                 INSERT INTO whatsmeow_chat_settings VALUES ('1:2@s.whatsapp.net', 'a@g.us', 99, 0, 0);
                 INSERT INTO whatsmeow_chat_settings VALUES ('1:2@s.whatsapp.net', 'b@g.us', 0, 1, 0);",
                "07".repeat(32)
            ))
            .unwrap();
        let mute = StoredMute {
            our_jid: "1:2@s.whatsapp.net".into(),
            chat_jid: "a@g.us".into(),
            until: 99,
        };
        assert_eq!(read_from(&path, &[7; 32]).unwrap(), vec![mute]);
        assert!(read_from(&path, &[8; 32]).is_err());
        assert!(read_from(&dir.path().join("none.db"), &[7; 32]).is_err());
        assert!(!dir.path().join("none.db").exists());
    }
}

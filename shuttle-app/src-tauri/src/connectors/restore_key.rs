//! A restore onto an install with a different data key leaves the connectors' own stores (GOWA's
//! SQLite files, each TDLib database) sealed under the backup's key: only the connector can open
//! and re-key them. The backup's key is kept here, sealed under this install's key, and handed to
//! a connector at start (as `<field>_previous`) until it reports its store opens under the
//! current key. The entry is removed once no store is waiting for it.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

const PURPOSE: &str = "restore-previous-key";
const FILE_NAME: &str = "restore-previous-key.enc";

static LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Entry {
    /// A previous install key, base64.
    key: String,
    /// Database key purposes (`gowa-db`, `telegram-db:<account>`) still sealed under it.
    pending: BTreeSet<String>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

/// Every previous key some store still waits on. A store restored from a backup that was itself
/// restored (and not yet re-keyed) is sealed under an older key than the backup's own, so one key
/// per record is not enough: each store is listed under exactly the key that seals it.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Record {
    keys: Vec<Entry>,
}

impl Record {
    fn key_for(&self, purpose: &str) -> Option<&Entry> {
        self.keys.iter().find(|entry| entry.pending.contains(purpose))
    }

    fn pending(&self) -> BTreeSet<String> {
        self.keys
            .iter()
            .flat_map(|entry| entry.pending.iter().cloned())
            .collect()
    }

    fn push(&mut self, key: String, pending: BTreeSet<String>) {
        if pending.is_empty() {
            return;
        }
        if let Some(entry) = self.keys.iter_mut().find(|entry| entry.key == key) {
            entry.pending.extend(pending);
        } else {
            self.keys.push(Entry { key, pending });
        }
    }
}

/// A record from a build that kept one key per file still reads.
fn parse_record(plain: &[u8]) -> serde_json::Result<Record> {
    match serde_json::from_slice::<Record>(plain) {
        Ok(record) => Ok(record),
        Err(_) => serde_json::from_slice::<Entry>(plain).map(|entry| Record { keys: vec![entry] }),
    }
}

pub(crate) fn entry_path(data_dir: &Path) -> PathBuf {
    data_dir.join("secrets").join(FILE_NAME)
}

/// The connector stores under `root` that a data key seals, by their key purpose.
pub(crate) fn store_purposes(root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let storages = root.join("gowa").join("storages");
    if ["whatsapp.db", "chatstorage.db"]
        .iter()
        .any(|name| storages.join(name).is_file())
    {
        out.insert("gowa-db".to_string());
    }
    if let Ok(entries) = fs::read_dir(root.join("connectors").join("telegram")) {
        for entry in entries.flatten() {
            if entry.path().join("td.bin").exists() {
                let account_id = entry.file_name().to_string_lossy().into_owned();
                out.insert(format!("telegram-db:{account_id}"));
            }
        }
    }
    for connector in ["messenger", "zalo", "instagram"] {
        if let Ok(entries) = fs::read_dir(root.join("connectors").join(connector)) {
            for entry in entries.flatten() {
                if entry.path().join("db-encrypted").exists() {
                    let account_id = entry.file_name().to_string_lossy().into_owned();
                    out.insert(format!("{connector}-db:{account_id}"));
                }
            }
        }
    }
    out
}

/// Keep `from` for the connector stores under `root`, sealed under `local`. See [`keep_restored`].
#[cfg(test)]
pub(crate) fn keep(root: &Path, from: &[u8; 32], local: &[u8; 32]) -> Result<(), String> {
    keep_restored(root, None, from, local).map(|_| ())
}

/// Record, under `staged`, the key each restored connector store is sealed with, sealed under
/// `local`.
///
/// `from` is the backup's install key. The backup's own record (sealed under `from`) names the
/// stores the source install had not re-keyed yet; those stay under the older key it holds, so a
/// backup of a restored install restores again without losing it. `live` is this install's data
/// directory: its record's entries for stores the backup does not replace stay as they are.
///
/// Returns whether a record was written. When none is, a record left in `live` names only stores
/// the backup replaces, and the caller removes it with them.
pub(crate) fn keep_restored(
    staged: &Path,
    live: Option<&Path>,
    from: &[u8; 32],
    local: &[u8; 32],
) -> Result<bool, String> {
    let _guard = LOCK.lock();
    let path = entry_path(staged);
    let stores = store_purposes(staged);
    let carried = if stores.is_empty() || !path.exists() {
        Record::default()
    } else {
        read_under(&path, from).map_err(|e| {
            format!("the backup's record of keys its connector stores still need cannot be read ({e})")
        })?
    };
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("could not replace {FILE_NAME}: {e}"))?;
    }

    let mut record = Record::default();
    let mut claimed = BTreeSet::new();
    for entry in &carried.keys {
        let pending: BTreeSet<String> = entry
            .pending
            .intersection(&stores)
            .filter(|purpose| !claimed.contains(*purpose))
            .cloned()
            .collect();
        claimed.extend(pending.iter().cloned());
        record.push(entry.key.clone(), pending);
    }
    if from[..] != local[..] {
        let rest: BTreeSet<String> = stores.difference(&claimed).cloned().collect();
        record.push(crate::crypto::encode_base64(from), rest);
    }
    if let Some(live) = live {
        if let Some(kept) = read(live)? {
            for entry in &kept.keys {
                let pending = entry.pending.difference(&stores).cloned().collect();
                record.push(entry.key.clone(), pending);
            }
        }
    }
    // A store sealed under this install's key needs no entry.
    let local_text = Zeroizing::new(crate::crypto::encode_base64(local));
    record.keys.retain(|entry| entry.key != *local_text);
    if record.keys.is_empty() {
        return Ok(false);
    }
    crate::secrets::secret_dir(staged);
    write_under(&path, &record, local)?;
    Ok(true)
}

/// Seal `record` at `path` under `key`. `seal_file` seals under the process's key; a restore in
/// tests seals under an explicit one.
fn write_under(path: &Path, record: &Record, key: &[u8; 32]) -> Result<(), String> {
    let json = Zeroizing::new(serde_json::to_vec(record).map_err(|e| e.to_string())?);
    crate::crypto::seal_file(path, PURPOSE, &json)?;
    let process_key = crate::crypto::data_key()?;
    if process_key[..] != key[..] {
        crate::crypto::reseal_file(path, PURPOSE, process_key, key)?;
    }
    Ok(())
}

/// Read a record sealed under `key`, which need not be this process's key. The file is re-sealed
/// in place under the process key to read it, so only call this on a staged copy.
fn read_under(path: &Path, key: &[u8; 32]) -> Result<Record, String> {
    let process_key = crate::crypto::data_key()?;
    if process_key[..] != key[..] {
        crate::crypto::reseal_file(path, PURPOSE, key, process_key)?;
    }
    let plain = crate::crypto::open_file(path, PURPOSE)?;
    parse_record(&plain).map_err(|e| e.to_string())
}

fn read(data_dir: &Path) -> Result<Option<Record>, String> {
    let path = entry_path(data_dir);
    if !path.exists() {
        return Ok(None);
    }
    let plain = crate::crypto::open_file(&path, PURPOSE).map_err(|e| {
        format!(
            "the key kept from the restored backup cannot be unsealed ({e}); \
             the connector store it opens stays locked until {} is replaced or removed",
            path.display()
        )
    })?;
    parse_record(&plain).map(Some).map_err(|e| {
        format!(
            "the key kept from the restored backup is damaged ({e}); \
             the connector store it opens stays locked until {} is replaced or removed",
            path.display()
        )
    })
}

/// The subkey for `purpose` under the key that seals it, while that store still waits for a
/// re-key.
///
/// The entry is left in place when it cannot be read: it may still open a store, and deleting it
/// would destroy the last copy of the only key that does.
pub(crate) fn previous_subkey(
    data_dir: &Path,
    purpose: &str,
) -> Result<Option<Zeroizing<[u8; 32]>>, String> {
    let _guard = LOCK.lock();
    let Some(record) = read(data_dir)? else {
        return Ok(None);
    };
    let Some(entry) = record.key_for(purpose) else {
        return Ok(None);
    };
    let key = crate::crypto::parse_data_key(&entry.key)
        .map_err(|e| format!("the key kept from the restored backup is unusable ({e})"))?;
    crate::crypto::subkey_with(&key, purpose)
        .map(Some)
        .map_err(|e| format!("could not derive the restored store's key ({e})"))
}

/// The store for `purpose` opens under the current key, or is gone: it no longer needs a previous
/// key. The record is removed with its last store.
pub(crate) fn settle(data_dir: &Path, purpose: &str) -> Result<(), String> {
    let _guard = LOCK.lock();
    let mut record = match read(data_dir) {
        Ok(Some(record)) => record,
        // An entry that cannot be read is left exactly as it is: it is not this store's to drop.
        Ok(None) => return Ok(()),
        Err(e) => {
            tracing::warn!("the restored backup's key was not settled: {e}");
            return Err(e);
        }
    };
    if !record.pending().contains(purpose) {
        return Ok(());
    }
    for entry in &mut record.keys {
        entry.pending.remove(purpose);
    }
    record.keys.retain(|entry| !entry.pending.is_empty());
    let path = entry_path(data_dir);
    if record.keys.is_empty() {
        return fs::remove_file(&path).map_err(|e| format!("could not remove {FILE_NAME}: {e}"));
    }
    let json = Zeroizing::new(serde_json::to_vec(&record).map_err(|e| e.to_string())?);
    crate::crypto::seal_file(&path, PURPOSE, &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed_stores(root: &Path) {
        fs::create_dir_all(root.join("gowa/storages")).unwrap();
        fs::write(root.join("gowa/storages/whatsapp.db"), b"sealed").unwrap();
        fs::create_dir_all(root.join("connectors/telegram/acc-1/td.bin")).unwrap();
        fs::create_dir_all(root.join("connectors/telegram/acc-2")).unwrap();
    }

    #[test]
    fn the_backup_key_is_offered_per_store_until_each_store_settles() {
        crate::crypto::use_test_key();
        let local = *crate::crypto::data_key().unwrap().clone();
        let dir = tempfile::tempdir().unwrap();
        seed_stores(dir.path());
        let from = [5u8; 32];

        keep(dir.path(), &from, &local).unwrap();
        let raw = fs::read(entry_path(dir.path())).unwrap();
        let encoded = crate::crypto::encode_base64(&from);
        assert!(
            !raw.windows(encoded.len()).any(|w| w == encoded.as_bytes()),
            "the backup's key is sealed, not stored in the clear"
        );

        let gowa = previous_subkey(dir.path(), "gowa-db")
            .unwrap()
            .expect("GOWA waits for a re-key");
        assert_eq!(gowa, crate::crypto::subkey_with(&from, "gowa-db").unwrap());
        assert!(previous_subkey(dir.path(), "telegram-db:acc-1")
            .unwrap()
            .is_some());
        assert!(
            previous_subkey(dir.path(), "telegram-db:acc-2")
                .unwrap()
                .is_none(),
            "an account folder without a TDLib database needs no old key"
        );

        settle(dir.path(), "gowa-db").unwrap();
        assert!(previous_subkey(dir.path(), "gowa-db").unwrap().is_none());
        assert!(entry_path(dir.path()).exists(), "Telegram still needs it");
        settle(dir.path(), "telegram-db:acc-1").unwrap();
        assert!(
            !entry_path(dir.path()).exists(),
            "the entry goes with its last store"
        );
        settle(dir.path(), "telegram-db:acc-1").unwrap();
    }

    #[test]
    fn a_backup_without_connector_stores_keeps_no_key() {
        crate::crypto::use_test_key();
        let local = *crate::crypto::data_key().unwrap().clone();
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("secrets")).unwrap();
        fs::write(entry_path(dir.path()), b"an entry the source install sealed").unwrap();

        keep(dir.path(), &[5u8; 32], &local).unwrap();
        assert!(
            !entry_path(dir.path()).exists(),
            "the source install's entry does not travel"
        );
    }

    #[test]
    fn a_backup_of_a_restored_install_keeps_the_older_key_its_stores_still_need() {
        crate::crypto::use_test_key();
        // A's backup restored onto B (this process's key); GOWA is not re-keyed yet, Telegram is.
        let a = [5u8; 32];
        let b = *crate::crypto::data_key().unwrap().clone();
        let c = [9u8; 32];
        let on_b = tempfile::tempdir().unwrap();
        seed_stores(on_b.path());
        assert!(keep_restored(on_b.path(), None, &a, &b).unwrap());
        settle(on_b.path(), "telegram-db:acc-1").unwrap();

        // B is backed up with its record, then restored onto C.
        let staged = tempfile::tempdir().unwrap();
        seed_stores(staged.path());
        fs::create_dir_all(staged.path().join("secrets")).unwrap();
        fs::copy(entry_path(on_b.path()), entry_path(staged.path())).unwrap();
        // C's own record names a store this backup does not carry.
        let on_c = tempfile::tempdir().unwrap();
        fs::create_dir_all(on_c.path().join("connectors/telegram/acc-7/td.bin")).unwrap();
        keep(on_c.path(), &[3u8; 32], &b).unwrap();
        assert!(keep_restored(staged.path(), Some(on_c.path()), &b, &c).unwrap());

        let plain = crate::crypto::open_file_with(&entry_path(staged.path()), PURPOSE, &c).unwrap();
        let record = parse_record(&plain).unwrap();
        let key_of = |purpose: &str| record.key_for(purpose).map(|e| e.key.clone());
        assert_eq!(
            key_of("gowa-db"),
            Some(crate::crypto::encode_base64(&a)),
            "GOWA is still sealed under A's key, and keeps it"
        );
        assert_eq!(
            key_of("telegram-db:acc-1"),
            Some(crate::crypto::encode_base64(&b)),
            "Telegram was re-keyed to B, so B's key opens it"
        );
        assert_eq!(
            key_of("telegram-db:acc-7"),
            Some(crate::crypto::encode_base64(&[3u8; 32])),
            "C's pending store the backup does not replace keeps its key"
        );
    }

    #[test]
    fn a_record_from_the_single_key_format_still_reads() {
        let plain = br#"{"key":"AAAA","pending":["gowa-db"]}"#;
        let record = parse_record(plain).unwrap();
        assert_eq!(record.key_for("gowa-db").unwrap().key, "AAAA");
    }

    /// An entry no key of this install opens: what a damaged file or a wrong key looks like.
    fn damage(dir: &Path) {
        let path = entry_path(dir);
        let mut raw = fs::read(&path).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0xff;
        fs::write(&path, raw).unwrap();
    }

    #[test]
    fn an_entry_that_cannot_be_unsealed_is_reported_and_left_in_place() {
        crate::crypto::use_test_key();
        let local = *crate::crypto::data_key().unwrap().clone();
        let dir = tempfile::tempdir().unwrap();
        seed_stores(dir.path());
        keep(dir.path(), &[5u8; 32], &local).unwrap();
        damage(dir.path());

        let err = previous_subkey(dir.path(), "gowa-db").unwrap_err();
        assert!(err.contains("cannot be unsealed"), "{err}");
        assert!(
            err.contains(FILE_NAME),
            "the message names the entry that needs attention: {err}"
        );
        assert!(
            !err.contains(&crate::crypto::encode_base64(&[5u8; 32])),
            "the message never carries the key: {err}"
        );

        // A settled store must not quietly drop a key this install cannot read, and the failure
        // must reach the connector start instead of reading as "nothing to do".
        let settle_err = settle(dir.path(), "gowa-db").unwrap_err();
        assert!(settle_err.contains("cannot be unsealed"), "{settle_err}");
        assert!(
            entry_path(dir.path()).exists(),
            "a damaged entry is never deleted automatically"
        );
    }
}

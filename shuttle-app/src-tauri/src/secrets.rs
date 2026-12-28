//! OS-backed credential storage. Passwords never go in SQLite or the frontend.
//!
//! Windows Credential Manager holds at most 2560 bytes per entry (about 1280 characters, stored
//! as UTF-16), less than some OAuth refresh tokens. Longer values are split over several entries
//! and the account's own entry then only names them. The same layout is used on every system.

use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const SERVICE: &str = "com.shuttle.app";

/// Longest value kept in one keyring entry, in UTF-16 code units.
const ENTRY_LIMIT: usize = 1200;
const CHUNKS_KEY: &str = "__shuttle_chunks";

#[cfg(unix)]
fn restrict_file(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

/// On Windows the file inherits the access list of the person's own profile folder.
#[cfg(not(unix))]
fn restrict_file(_path: &Path) {}

/// The folder holding every private fallback file, created `0700`.
pub(crate) fn secret_dir(data_dir: &Path) -> PathBuf {
    let dir = data_dir.join("secrets");
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let _ = fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir);
        // The builder's mode only applies to directories it creates; fix one that predates this.
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = fs::create_dir_all(&dir);
    dir
}

fn fallback_path(data_dir: &Path, account_id: &str) -> PathBuf {
    secret_dir(data_dir).join(format!("{account_id}.json"))
}

/// Create with `0600` from the start, so the plaintext is never briefly readable by others.
pub(crate) fn write_secret_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?
    };
    #[cfg(not(unix))]
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    restrict_file(path);
    Ok(())
}

/// Replace `path` so a crash or power loss leaves the old file or the new one, never a short one:
/// the bytes reach the disk before the rename, and the rename reaches it before this returns.
pub(crate) fn replace_secret_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("the path names no file"))?
        .to_string_lossy()
        .into_owned();
    let tmp = path.with_file_name(format!("{name}.tmp"));
    write_secret_file(&tmp, bytes)?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    sync_parent(path);
    Ok(())
}

/// Windows cannot open a folder as a file; NTFS journals the rename itself.
#[cfg(unix)]
fn sync_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
}

#[cfg(not(unix))]
fn sync_parent(_path: &Path) {}

/// Warn once per process per account: a repeated save would otherwise repeat the warning on
/// every credential refresh.
fn warn_plaintext_once(account_id: &str, reason: &str) {
    static WARNED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let warned = WARNED.get_or_init(Default::default);
    let first = warned
        .lock()
        .map(|mut set| set.insert(account_id.to_string()))
        .unwrap_or(true);
    if first {
        tracing::warn!(
            account = account_id,
            "OS keyring unavailable ({reason}); this account's secrets are stored unencrypted"
        );
    }
}

fn persistable(credentials: &Value) -> Value {
    let mut out = serde_json::Map::new();
    if let Some(obj) = credentials.as_object() {
        for (k, v) in obj {
            if matches!(
                k.as_str(),
                "code" | "verification_code" | "captcha" | "two_factor_code"
            ) {
                continue;
            }
            if v.is_null() {
                continue;
            }
            if v.as_str().is_some_and(|s| s.is_empty()) {
                continue;
            }
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

fn merge(base: Value, overlay: &Value) -> Value {
    let mut map = base.as_object().cloned().unwrap_or_default();
    if let Some(obj) = overlay.as_object() {
        for (k, v) in obj {
            if v.is_null() || v.as_str().is_some_and(str::is_empty) {
                continue;
            }
            map.insert(k.clone(), v.clone());
        }
    }
    Value::Object(map)
}

/// Only `Unavailable` may fall back to the plaintext file; every other failure is returned to the
/// caller, so a locked or momentarily failing store never downgrades storage on its own.
pub(crate) enum VaultError {
    Unavailable(String),
    Failed(String),
}

/// The Linux backend reports a missing session bus or Secret Service provider as a platform
/// failure. These are the connection and name errors D-Bus raises when no provider exists; a
/// timeout or a refused operation is something else and must not downgrade storage.
fn linux_store_missing(text: &str) -> bool {
    [
        "No DBus session or Secret Service provider found",
        "Unable to autolaunch a dbus-daemon",
        "Failed to connect to socket",
        "Could not connect",
        "was not provided by any .service files",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

/// True only when the platform has no credential store to write to at all, rather than a store
/// that exists but refused this write.
fn keyring_unavailable(err: &keyring::Error) -> bool {
    match err {
        // The Linux backend also reports a locked collection or a dismissed unlock prompt as no
        // access, but that store exists; it is a failure to report, not permission to write the
        // secrets in the clear.
        keyring::Error::NoStorageAccess(source) => {
            let text = source.to_string();
            !(text.contains("object locked") || text.contains("unlock prompt"))
        }
        keyring::Error::PlatformFailure(source) => {
            cfg!(target_os = "linux") && linux_store_missing(&source.to_string())
        }
        _ => false,
    }
}

fn vault_error(err: keyring::Error) -> VaultError {
    if keyring_unavailable(&err) {
        VaultError::Unavailable(err.to_string())
    } else {
        VaultError::Failed(err.to_string())
    }
}

/// The platform's own words for a failure, without the enum wrapper.
fn vault_reason(err: &VaultError) -> &str {
    match err {
        VaultError::Unavailable(reason) | VaultError::Failed(reason) => reason,
    }
}

/// Named entries of the OS keyring.
pub(crate) trait Vault {
    /// `Ok(None)` only when the store answered that the entry does not exist. Any other failure,
    /// including a store that is not reachable yet, is an error: a caller that read it as "no
    /// entry" could replace a value it never saw.
    fn get(&self, name: &str) -> Result<Option<String>, VaultError>;
    fn set(&self, name: &str, value: &str) -> Result<(), VaultError>;
    /// `Ok(())` when the entry is gone, including when it was never there. Any other failure is
    /// returned: a caller that read it as "gone" would tell someone their login was wiped while
    /// it still sits in the store.
    fn remove(&self, name: &str) -> Result<(), VaultError>;
}

pub(crate) struct Keyring;

impl Vault for Keyring {
    fn get(&self, name: &str) -> Result<Option<String>, VaultError> {
        match keyring::Entry::new(SERVICE, name).and_then(|entry| entry.get_password()) {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(vault_error(err)),
        }
    }

    fn set(&self, name: &str, value: &str) -> Result<(), VaultError> {
        keyring::Entry::new(SERVICE, name)
            .and_then(|entry| entry.set_password(value))
            .map_err(vault_error)
    }

    fn remove(&self, name: &str) -> Result<(), VaultError> {
        // NoEntry means the entry is already gone, which is the state the caller wants.
        keyring::Entry::new(SERVICE, name)
            .and_then(|entry| entry.delete_credential())
            .or_else(|err| match err {
                keyring::Error::NoEntry => Ok(()),
                other => Err(other),
            })
            .map_err(vault_error)
    }
}

/// `(generation, count)` when an account's entry points at chunk entries.
fn chunk_marker(raw: &str) -> Option<(String, u64)> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let marker = value.get(CHUNKS_KEY)?;
    Some((
        marker.get("gen")?.as_str()?.to_string(),
        marker.get("n")?.as_u64()?,
    ))
}

fn chunk_name(account_id: &str, generation: &str, index: u64) -> String {
    format!("{account_id}#{generation}#{index}")
}

fn remove_chunks(
    vault: &dyn Vault,
    account_id: &str,
    marker: Option<(String, u64)>,
) -> Vec<VaultError> {
    let mut failures = Vec::new();
    if let Some((generation, count)) = marker {
        for i in 0..count {
            if let Err(err) = vault.remove(&chunk_name(account_id, &generation, i)) {
                failures.push(err);
            }
        }
    }
    failures
}

fn split_for_entries(raw: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut units = 0;
    for c in raw.chars() {
        if units + c.len_utf16() > ENTRY_LIMIT {
            parts.push(String::new());
            units = 0;
        }
        units += c.len_utf16();
        parts.last_mut().expect("never empty").push(c);
    }
    parts
}

fn vault_read(vault: &dyn Vault, account_id: &str) -> Result<Option<Value>, VaultError> {
    let Some(raw) = vault.get(account_id)? else {
        return Ok(None);
    };
    let raw = match chunk_marker(&raw) {
        Some((generation, count)) => {
            let mut joined = String::new();
            for i in 0..count {
                match vault.get(&chunk_name(account_id, &generation, i))? {
                    Some(part) => joined.push_str(&part),
                    None => return Ok(None),
                }
            }
            joined
        }
        None => raw,
    };
    Ok(serde_json::from_str(&raw).ok())
}

/// Chunks are written under a new generation before the account's entry is switched to them, so
/// an interrupted write leaves the previous value readable.
fn vault_write(vault: &dyn Vault, account_id: &str, raw: &str) -> Result<(), VaultError> {
    // An unreadable entry only means its old chunks are left behind, never that the write fails.
    let previous = vault.get(account_id).ok().flatten().as_deref().and_then(chunk_marker);
    let parts = split_for_entries(raw);
    if parts.len() == 1 {
        vault.set(account_id, raw)?;
    } else {
        let generation = uuid::Uuid::new_v4().simple().to_string();
        let marker = (generation.clone(), parts.len() as u64);
        for (i, part) in parts.iter().enumerate() {
            if let Err(e) = vault.set(&chunk_name(account_id, &generation, i as u64), part) {
                remove_chunks(vault, account_id, Some(marker));
                return Err(e);
            }
        }
        let head = serde_json::json!({ CHUNKS_KEY: { "gen": generation, "n": parts.len() } });
        if let Err(e) = vault.set(account_id, &head.to_string()) {
            remove_chunks(vault, account_id, Some(marker));
            return Err(e);
        }
    }
    // An old chunk entry that will not go is harmless: the account's own entry already names the
    // new generation, so nothing reads the leftovers. It must not fail the save.
    remove_chunks(vault, account_id, previous);
    Ok(())
}

fn vault_delete(vault: &dyn Vault, account_id: &str) -> Vec<String> {
    let marker = vault.get(account_id).ok().flatten().as_deref().and_then(chunk_marker);
    let mut failures = Vec::new();
    if let Err(err) = vault.remove(account_id) {
        failures.push(format!(
            "the login for this account is still in the OS keyring and could not be removed ({})",
            vault_reason(&err)
        ));
    }
    for err in remove_chunks(vault, account_id, marker) {
        failures.push(format!(
            "part of the login is still in the OS keyring and could not be removed ({})",
            vault_reason(&err)
        ));
    }
    failures
}

/// A fallback file exists only when the last save could not reach the keyring (a successful
/// save removes it), so it is newer than anything the keyring still holds. A keyring that does
/// not exist at all reads as empty; one that exists but failed the read is an error.
fn load_from(vault: &dyn Vault, data_dir: &Path, account_id: &str) -> Result<Value, String> {
    if let Some(value) = fs::read_to_string(fallback_path(data_dir, account_id))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
    {
        return Ok(value);
    }
    match vault_read(vault, account_id) {
        Ok(value) => Ok(value.unwrap_or(Value::Object(Default::default()))),
        Err(VaultError::Unavailable(_)) => Ok(Value::Object(Default::default())),
        Err(VaultError::Failed(err)) => Err(err),
    }
}

/// A save merges over what is stored, so a store that could not be read must stop it: merging
/// over an empty read would drop every field the caller did not resend.
fn save_to(
    vault: &dyn Vault,
    data_dir: &Path,
    account_id: &str,
    credentials: &Value,
) -> Result<(), String> {
    let merged = persistable(&merge(load_from(vault, data_dir, account_id)?, credentials));
    write_to(vault, data_dir, account_id, &merged)
}

fn write_to(
    vault: &dyn Vault,
    data_dir: &Path,
    account_id: &str,
    merged: &Value,
) -> Result<(), String> {
    let raw = serde_json::to_string(merged).map_err(|e| e.to_string())?;
    match vault_write(vault, account_id, &raw) {
        Ok(()) => {
            let _ = fs::remove_file(fallback_path(data_dir, account_id));
            Ok(())
        }
        Err(VaultError::Unavailable(reason)) => {
            let path = fallback_path(data_dir, account_id);
            replace_secret_file(&path, raw.as_bytes()).map_err(|e| e.to_string())?;
            warn_plaintext_once(account_id, &reason);
            // Best effort: the plaintext file is now the readable copy, so a keyring entry that
            // will not go is stale rather than lost data.
            let _ = vault_delete(vault, account_id);
            Ok(())
        }
        Err(VaultError::Failed(err)) => Err(err),
    }
}

pub fn load(data_dir: &Path, account_id: &str) -> Value {
    load_from(&Keyring, data_dir, account_id).unwrap_or_else(|err| {
        tracing::warn!(account = account_id, "could not read the stored credentials: {err}");
        Value::Object(Default::default())
    })
}

pub fn save(data_dir: &Path, account_id: &str, credentials: &Value) -> Result<(), String> {
    save_to(&Keyring, data_dir, account_id, credentials)
}

/// Like [`save`] but without merging, so an empty value removes that entry.
pub fn replace(data_dir: &Path, account_id: &str, credentials: &Value) -> Result<(), String> {
    write_to(&Keyring, data_dir, account_id, &persistable(credentials))
}

/// Remove every stored secret for an account. Returns what could not be removed, so a caller
/// reporting a wiped login can say the secret may still be in the OS keyring.
pub fn delete(data_dir: &Path, account_id: &str) -> Vec<String> {
    // Unit tests have no OS keyring to reach: asking for one there blocks on a locked
    // collection. The vault path itself is covered by `vault_delete`'s own tests.
    #[cfg(not(test))]
    let mut failures = vault_delete(&Keyring, account_id);
    #[cfg(test)]
    let mut failures: Vec<String> = Vec::new();
    let fallback = fallback_path(data_dir, account_id);
    if let Err(e) = fs::remove_file(&fallback) {
        if e.kind() != std::io::ErrorKind::NotFound {
            failures.push(format!(
                "the saved login file {} could not be removed ({e})",
                fallback.display()
            ));
        }
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use serde_json::json;
    use std::collections::HashMap;

    /// Behaves like Windows Credential Manager: 2560 bytes of UTF-16 per entry.
    #[derive(Default)]
    struct SmallVault {
        entries: Mutex<HashMap<String, String>>,
        locked: std::sync::atomic::AtomicBool,
        unavailable: std::sync::atomic::AtomicBool,
        read_fails: std::sync::atomic::AtomicBool,
        remove_fails: std::sync::atomic::AtomicBool,
    }

    impl Vault for SmallVault {
        fn get(&self, name: &str) -> Result<Option<String>, VaultError> {
            if self.read_fails.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(VaultError::Failed("Timeout was reached".into()));
            }
            Ok(self.entries.lock().get(name).cloned())
        }
        fn set(&self, name: &str, value: &str) -> Result<(), VaultError> {
            if self.unavailable.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(VaultError::Unavailable("no secret service".into()));
            }
            if self.locked.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(VaultError::Failed("locked".into()));
            }
            if value.encode_utf16().count() * 2 > 2560 {
                return Err(VaultError::Failed("too long".into()));
            }
            self.entries.lock().insert(name.into(), value.into());
            Ok(())
        }
        fn remove(&self, name: &str) -> Result<(), VaultError> {
            if self.remove_fails.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(VaultError::Failed("the store is locked".into()));
            }
            self.entries.lock().remove(name);
            Ok(())
        }
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_a_missing_linux_store_counts_as_unavailable() {
        let platform = |message: &str| {
            keyring::Error::PlatformFailure(Box::new(std::io::Error::other(message)))
        };
        assert!(keyring_unavailable(&platform(
            "DBus error: Unable to autolaunch a dbus-daemon without a $DISPLAY for X11"
        )));
        assert!(keyring_unavailable(&platform(
            "DBus error: The name org.freedesktop.secrets was not provided by any .service files"
        )));
        assert!(
            !keyring_unavailable(&platform("DBus error: Timeout was reached")),
            "a transient D-Bus failure must not downgrade to plaintext"
        );
        assert!(keyring_unavailable(&keyring::Error::NoStorageAccess(
            Box::new(std::io::Error::other("no logon session"))
        )));
        assert!(
            !keyring_unavailable(&keyring::Error::NoStorageAccess(Box::new(
                std::io::Error::other("Secret Service: object locked")
            ))),
            "a locked store exists, so the write failure is reported"
        );
    }

    #[test]
    fn long_values_are_split_replaced_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let vault = SmallVault::default();
        let long = "t😀".repeat(2000);
        save_to(
            &vault,
            dir.path(),
            "cal-1",
            &json!({ "refresh_token": long }),
        )
        .unwrap();
        assert_eq!(
            load_from(&vault, dir.path(), "cal-1").unwrap()["refresh_token"],
            long
        );
        assert!(!fallback_path(dir.path(), "cal-1").exists());
        let first = vault.entries.lock().len();
        assert!(first > 1);

        let next = "n".repeat(6000);
        save_to(
            &vault,
            dir.path(),
            "cal-1",
            &json!({ "refresh_token": next }),
        )
        .unwrap();
        assert_eq!(
            load_from(&vault, dir.path(), "cal-1").unwrap()["refresh_token"],
            next
        );
        let raw = json!({ "refresh_token": next }).to_string();
        assert_eq!(
            vault.entries.lock().len(),
            split_for_entries(&raw).len() + 1,
            "old chunks are removed"
        );

        save_to(
            &vault,
            dir.path(),
            "cal-1",
            &json!({ "refresh_token": "short" }),
        )
        .unwrap();
        assert_eq!(vault.entries.lock().len(), 1);
        assert!(vault_delete(&vault, "cal-1").is_empty());
        assert!(vault.entries.lock().is_empty());
    }

    #[test]
    fn an_entry_the_keyring_will_not_remove_is_reported_not_swallowed() {
        let dir = tempfile::tempdir().unwrap();
        let vault = SmallVault::default();
        let long = "t".repeat(3000);
        save_to(&vault, dir.path(), "cal-1", &json!({ "token": long })).unwrap();
        assert!(vault.entries.lock().len() > 1, "the value is chunked");

        vault
            .remove_fails
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let failures = vault_delete(&vault, "cal-1");
        vault
            .remove_fails
            .store(false, std::sync::atomic::Ordering::SeqCst);

        assert_eq!(
            failures.len(),
            1 + split_for_entries(&json!({ "token": long }).to_string()).len(),
            "the account entry and every chunk it names are each reported: {failures:?}"
        );
        assert!(
            failures.iter().any(|f| f.contains("OS keyring") && f.contains("locked")),
            "the message says where the secret still is and why: {failures:?}"
        );
        assert!(
            !vault.entries.lock().is_empty(),
            "a failed removal must not pretend the entries are gone"
        );
    }

    #[test]
    fn a_failed_chunk_removal_does_not_fail_the_save_that_replaces_it() {
        let dir = tempfile::tempdir().unwrap();
        let vault = SmallVault::default();
        let long = "t".repeat(3000);
        save_to(&vault, dir.path(), "cal-1", &json!({ "token": long })).unwrap();
        vault
            .remove_fails
            .store(true, std::sync::atomic::Ordering::SeqCst);
        save_to(&vault, dir.path(), "cal-1", &json!({ "token": "short" })).unwrap();
        vault
            .remove_fails
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            load_from(&vault, dir.path(), "cal-1").unwrap()["token"],
            "short",
            "the new value is what the account's entry names"
        );
    }

    #[test]
    fn a_locked_keyring_reports_the_error_and_writes_no_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        let vault = SmallVault::default();
        save_to(
            &vault,
            dir.path(),
            "a",
            &json!({ "token": "old", "user": "u" }),
        )
        .unwrap();
        vault
            .locked
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let err = save_to(&vault, dir.path(), "a", &json!({ "token": "new" })).unwrap_err();
        assert!(err.contains("locked"), "{err}");
        assert!(
            !fallback_path(dir.path(), "a").exists(),
            "a locked keyring must not downgrade to a plaintext file"
        );
        assert_eq!(load_from(&vault, dir.path(), "a").unwrap()["token"], "old");

        vault
            .locked
            .store(false, std::sync::atomic::Ordering::SeqCst);
        save_to(&vault, dir.path(), "a", &json!({ "token": "newer" })).unwrap();
        assert!(!fallback_path(dir.path(), "a").exists());
        assert_eq!(load_from(&vault, dir.path(), "a").unwrap()["token"], "newer");
    }

    #[test]
    fn a_missing_keyring_falls_back_to_a_private_file_and_reads_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let vault = SmallVault::default();
        vault
            .unavailable
            .store(true, std::sync::atomic::Ordering::SeqCst);
        save_to(&vault, dir.path(), "a", &json!({ "token": "one" })).unwrap();
        let fallback = fallback_path(dir.path(), "a");
        assert!(fallback.exists());
        #[cfg(unix)]
        {
            assert_eq!(mode(&fallback), 0o600);
            assert_eq!(mode(dir.path().join("secrets").as_path()), 0o700);
        }
        assert_eq!(load_from(&vault, dir.path(), "a").unwrap()["token"], "one");

        save_to(&vault, dir.path(), "a", &json!({ "user": "u" })).unwrap();
        let loaded = load_from(&vault, dir.path(), "a").unwrap();
        assert_eq!(loaded["token"], "one");
        assert_eq!(loaded["user"], "u");

        vault
            .unavailable
            .store(false, std::sync::atomic::Ordering::SeqCst);
        save_to(&vault, dir.path(), "a", &json!({ "token": "two" })).unwrap();
        assert!(
            !fallback.exists(),
            "a reachable keyring retires the plaintext file"
        );
        assert_eq!(load_from(&vault, dir.path(), "a").unwrap()["token"], "two");
    }
    #[test]
    fn an_unreadable_keyring_stops_a_save_from_dropping_stored_fields() {
        let dir = tempfile::tempdir().unwrap();
        let vault = SmallVault::default();
        save_to(&vault, dir.path(), "a", &json!({ "token": "t", "user": "u" })).unwrap();
        vault
            .read_fails
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(save_to(&vault, dir.path(), "a", &json!({ "token": "t2" })).is_err());
        vault
            .read_fails
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let stored = load_from(&vault, dir.path(), "a").unwrap();
        assert_eq!(stored["user"], "u");
        assert_eq!(stored["token"], "t");
    }
}

//! Sealing for data a copy must not reveal: connector sessions, and keys handed to sidecars.
//!
//! One random 256-bit install key lives in the OS keyring, or in a private file when there is no
//! keyring (the same fallback rule as [`crate::secrets`]). Each purpose derives its own subkey
//! with HKDF, and the purpose is also the AEAD's associated data, so a sealed blob opens only
//! under the name it was sealed for: a session copied into another account's folder is useless.

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use zeroize::Zeroizing;

use crate::secrets::{self, Keyring, Vault, VaultError};

pub(crate) const KEY_LEN: usize = 32;
const MAGIC: &[u8; 7] = b"SHSEAL1";
const NONCE_LEN: usize = 24;
/// XChaCha20-Poly1305 writes the tag after the ciphertext.
const TAG_LEN: usize = 16;
const KEY_ENTRY: &str = "data-key";

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
static DATA_KEY: OnceLock<Zeroizing<[u8; KEY_LEN]>> = OnceLock::new();
static KEY_LOCK: Mutex<()> = Mutex::new(());

/// Tell this module where the app's data lives, so the key can fall back to a private file.
pub(crate) fn init(data_dir: &Path) {
    let _ = DATA_DIR.set(data_dir.to_path_buf());
}

fn key_file(data_dir: &Path) -> PathBuf {
    secrets::secret_dir(data_dir).join("data-key")
}

fn parse_key(raw: &str) -> Option<Zeroizing<[u8; KEY_LEN]>> {
    let bytes = Zeroizing::new(STANDARD.decode(raw.trim()).ok()?);
    if bytes.len() != KEY_LEN {
        return None;
    }
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    key.copy_from_slice(&bytes);
    Some(key)
}

/// The fallback file, or `None` when there is none. A file that exists but does not hold a key is
/// an error: treating it as missing would mint a key over the one it was meant to hold.
fn read_key_file(path: &Path) -> Result<Option<Zeroizing<[u8; KEY_LEN]>>, String> {
    match fs::read_to_string(path) {
        Ok(raw) => parse_key(&Zeroizing::new(raw)).map(Some).ok_or_else(|| {
            format!(
                "the data key file {} is damaged; Fedchat left it untouched and made no new key",
                path.display()
            )
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!(
            "could not read the data key file {}: {err}",
            path.display()
        )),
    }
}

fn read_vault_key(vault: &dyn Vault) -> Result<Option<Zeroizing<[u8; KEY_LEN]>>, VaultError> {
    match vault.get(KEY_ENTRY)? {
        None => Ok(None),
        Some(raw) => parse_key(&Zeroizing::new(raw)).map(Some).ok_or_else(|| {
            VaultError::Failed("the data key in the OS keyring is damaged".to_string())
        }),
    }
}

fn vault_reason(err: &VaultError) -> &str {
    match err {
        VaultError::Unavailable(reason) | VaultError::Failed(reason) => reason,
    }
}

/// Something on disk that only the install key opens.
enum Sealed {
    Database(PathBuf, String),
    Blob(PathBuf, String),
    /// Sealed by a sidecar in a way this module cannot test: GOWA's stores, TDLib's database.
    Opaque(PathBuf),
}

impl Sealed {
    fn path(&self) -> &Path {
        match self {
            Sealed::Database(path, _) | Sealed::Blob(path, _) | Sealed::Opaque(path) => path,
        }
    }
}

/// A non-empty database file that does not start with SQLite's plaintext header.
fn sealed_database(path: &Path) -> bool {
    use std::io::Read as _;
    let mut head = [0u8; 16];
    match fs::File::open(path).and_then(|mut file| file.read_exact(&mut head)) {
        Ok(()) => &head != b"SQLite format 3\0",
        Err(_) => fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false),
    }
}

fn subdirs(dir: &Path) -> Vec<(String, PathBuf)> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect()
}

fn sealed_on_disk(data_dir: &Path) -> Vec<Sealed> {
    let mut out: Vec<Sealed> = crate::db::core_db_files(data_dir)
        .into_iter()
        .filter(|(path, _)| sealed_database(path))
        .map(|(path, purpose)| Sealed::Database(path, purpose))
        .collect();
    for (network, network_dir) in subdirs(&data_dir.join("connectors")) {
        for (account, account_dir) in subdirs(&network_dir) {
            let session = account_dir.join("session.enc");
            if session.is_file() {
                out.push(Sealed::Blob(session, format!("session:{network}:{account}")));
            }
            let journal = account_dir.join("send-journal.enc");
            if journal.is_file() {
                out.push(Sealed::Blob(journal, format!("send-journal:{network}:{account}")));
            }
            let marker = account_dir.join("db-encrypted");
            if marker.exists() {
                out.push(Sealed::Opaque(marker));
            }
        }
    }
    let drafts = data_dir.join("compose-drafts.enc");
    if drafts.is_file() {
        out.push(Sealed::Blob(drafts, "compose-drafts".into()));
    }
    for store in ["whatsapp.db", "chatstorage.db"] {
        let path = data_dir.join("gowa").join("storages").join(store);
        if path.is_file() && sealed_database(&path) {
            out.push(Sealed::Opaque(path));
        }
    }
    out
}

/// The same raw-key form `db::cipher` gives every connection.
fn database_opens(path: &Path, key: &[u8; KEY_LEN]) -> bool {
    use rusqlite::{Connection, OpenFlags};
    let Ok(conn) = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return false;
    };
    let mut pragma = Zeroizing::new(String::from("PRAGMA key = \"x'"));
    for byte in key {
        pragma.push_str(&format!("{byte:02x}"));
    }
    pragma.push_str("'\";");
    conn.execute_batch(&pragma).is_ok()
        && conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
            .is_ok()
}

/// Whether `key` opens this item, or `None` when the item cannot be tested here.
fn opens(item: &Sealed, key: &[u8; KEY_LEN]) -> Option<bool> {
    match item {
        Sealed::Database(path, purpose) => {
            Some(subkey_of(key, purpose).is_ok_and(|sub| database_opens(path, &sub)))
        }
        Sealed::Blob(path, purpose) => Some(
            fs::read(path).is_ok_and(|blob| {
                subkey_of(key, purpose).is_ok_and(|sub| open_with(&sub, purpose, &blob).is_ok())
            }),
        ),
        Sealed::Opaque(_) => None,
    }
}

/// `(opened, testable)` over everything sealed on disk.
fn proof(key: &[u8; KEY_LEN], sealed: &[Sealed]) -> (usize, usize) {
    sealed
        .iter()
        .filter_map(|item| opens(item, key))
        .fold((0, 0), |(opened, testable), ok| (opened + usize::from(ok), testable + 1))
}

fn proves_all(key: &[u8; KEY_LEN], sealed: &[Sealed]) -> bool {
    matches!(proof(key, sealed), (opened, testable) if testable > 0 && opened == testable)
}

fn opens_none(key: &[u8; KEY_LEN], sealed: &[Sealed]) -> bool {
    proof(key, sealed).0 == 0
}

/// Where a key that lost a conflict is kept, named by its fingerprint so a repeat is a no-op.
fn set_aside_path(data_dir: &Path, key: &[u8; KEY_LEN]) -> PathBuf {
    use sha2::Digest as _;
    let digest = Sha256::digest(key);
    let tag: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
    secrets::secret_dir(data_dir).join(format!("data-key.unused-{tag}"))
}

/// Keep `key` where it is stored, the keyring first; a private file only when there is none.
fn store_key(vault: &dyn Vault, path: &Path, key: &[u8; KEY_LEN]) -> Result<(), String> {
    let encoded = Zeroizing::new(STANDARD.encode(&key[..]));
    match vault.set(KEY_ENTRY, &encoded) {
        Ok(()) => Ok(()),
        Err(VaultError::Unavailable(reason)) => {
            secrets::replace_secret_file(path, encoded.as_bytes())
                .map_err(|e| format!("could not keep the data key: {e}"))?;
            warn_key_file_once(&reason);
            Ok(())
        }
        Err(VaultError::Failed(err)) => Err(err),
    }
}

/// Two different keys: keep the one that opens everything testable while the other opens nothing,
/// and keep the other in a file. Anything less certain is reported and nothing is changed.
fn settle_conflict(
    vault: &dyn Vault,
    data_dir: &Path,
    file: Zeroizing<[u8; KEY_LEN]>,
    kept: Zeroizing<[u8; KEY_LEN]>,
) -> Result<Zeroizing<[u8; KEY_LEN]>, String> {
    let path = key_file(data_dir);
    let sealed = sealed_on_disk(data_dir);
    let keyring_wins =
        sealed.is_empty() || (proves_all(&kept, &sealed) && opens_none(&file, &sealed));
    if keyring_wins {
        fs::rename(&path, set_aside_path(data_dir, &file))
            .map_err(|e| format!("could not set the unused data key file aside: {e}"))?;
        tracing::warn!("the data key file did not match the OS keyring's key; it was kept aside");
        return Ok(kept);
    }
    if proves_all(&file, &sealed) && opens_none(&kept, &sealed) {
        let encoded = Zeroizing::new(STANDARD.encode(&kept[..]));
        secrets::replace_secret_file(&set_aside_path(data_dir, &kept), encoded.as_bytes())
            .map_err(|e| format!("could not keep the keyring's unused data key: {e}"))?;
        if vault.set(KEY_ENTRY, &STANDARD.encode(&file[..])).is_ok() {
            let _ = fs::remove_file(&path);
        }
        tracing::warn!("the OS keyring held a data key that opens nothing; it was kept aside");
        return Ok(file);
    }
    Err(format!(
        "Fedchat found two different data keys, one in the OS keyring and one in {}, and could \
         not tell which one seals this install's data. Both were kept and nothing was changed",
        path.display()
    ))
}

/// Mint a key only for an install with nothing sealed: with sealed data a new key would never
/// open it, and storing one could push the real key out.
fn mint(vault: &dyn Vault, data_dir: &Path) -> Result<Zeroizing<[u8; KEY_LEN]>, String> {
    if let Some(item) = sealed_on_disk(data_dir).first() {
        return Err(format!(
            "Fedchat's data key is missing, but {} is sealed with it. No new key was made, so \
             nothing is lost: unlock or restore the OS keyring entry (or secrets/data-key) and \
             start Fedchat again",
            item.path().display()
        ));
    }
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    getrandom::fill(&mut key[..]).map_err(|e| format!("no random source for the data key: {e}"))?;
    store_key(vault, &key_file(data_dir), &key)?;
    Ok(key)
}

/// A fallback file is written only when the keyring was unavailable, so with an empty keyring
/// it moves in; a key that differs from the keyring's goes through [`settle_conflict`].
fn load_or_create(vault: &dyn Vault, data_dir: &Path) -> Result<Zeroizing<[u8; KEY_LEN]>, String> {
    let path = key_file(data_dir);
    let file = read_key_file(&path)?;
    match (file, read_vault_key(vault)) {
        (None, Ok(Some(kept))) => Ok(kept),
        (Some(file), Ok(Some(kept))) if file[..] == kept[..] => {
            let _ = fs::remove_file(&path);
            Ok(kept)
        }
        (Some(file), Ok(Some(kept))) => settle_conflict(vault, data_dir, file, kept),
        (Some(file), Ok(None)) => {
            if vault.set(KEY_ENTRY, &STANDARD.encode(&file[..])).is_ok() {
                let _ = fs::remove_file(&path);
            }
            Ok(file)
        }
        // The keyring may hold a different key that it cannot show right now, so the file is
        // only trusted when it does not fail the sealed data.
        (Some(file), Err(err)) => {
            let sealed = sealed_on_disk(data_dir);
            if proof(&file, &sealed).1 > 0 && opens_none(&file, &sealed) {
                return Err(format!(
                    "the OS keyring could not be read ({}) and the data key file does not open \
                     this install's data; nothing was changed",
                    vault_reason(&err)
                ));
            }
            if let VaultError::Unavailable(reason) = &err {
                warn_key_file_once(reason);
            }
            Ok(file)
        }
        (None, Ok(None)) | (None, Err(VaultError::Unavailable(_))) => mint(vault, data_dir),
        (None, Err(VaultError::Failed(err))) => Err(format!(
            "could not read Fedchat's data key from the OS keyring: {err}"
        )),
    }
}

fn warn_key_file_once(reason: &str) {
    static WARNED: OnceLock<()> = OnceLock::new();
    if WARNED.set(()).is_ok() {
        tracing::warn!(
            "OS keyring unavailable ({reason}); Fedchat's data key is kept in a private file"
        );
    }
}

/// The install's data key, created on first use and cached for the life of the process.
pub(crate) fn data_key() -> Result<&'static Zeroizing<[u8; KEY_LEN]>, String> {
    if let Some(key) = DATA_KEY.get() {
        return Ok(key);
    }
    let _guard = KEY_LOCK
        .lock()
        .map_err(|_| "the data key lock was poisoned".to_string())?;
    if let Some(key) = DATA_KEY.get() {
        return Ok(key);
    }
    let dir = DATA_DIR
        .get()
        .ok_or_else(|| "the app's data directory is not set".to_string())?;
    let key = load_or_create(&Keyring, dir)?;
    Ok(DATA_KEY.get_or_init(|| key))
}

fn subkey_of(key: &[u8; KEY_LEN], purpose: &str) -> Result<Zeroizing<[u8; KEY_LEN]>, String> {
    let mut out = Zeroizing::new([0u8; KEY_LEN]);
    Hkdf::<Sha256>::new(None, key)
        .expand(purpose.as_bytes(), &mut out[..])
        .map_err(|_| "could not derive a subkey".to_string())?;
    Ok(out)
}

/// A purpose-specific key: `session:<network>:<account>`, `telegram-db:<account>`, …
pub(crate) fn subkey(purpose: &str) -> Result<Zeroizing<[u8; KEY_LEN]>, String> {
    subkey_of(data_key()?, purpose)
}

/// The same subkey derivation for a key that was handed in (a restored install's key).
pub(crate) fn subkey_with(
    key: &[u8; KEY_LEN],
    purpose: &str,
) -> Result<Zeroizing<[u8; KEY_LEN]>, String> {
    subkey_of(key, purpose)
}

/// The install key, encoded for the backup bundle. The caller must never log or print it.
pub(crate) fn data_key_base64() -> Result<String, String> {
    Ok(STANDARD.encode(&data_key()?[..]))
}

/// A key read back from a backup bundle.
pub(crate) fn parse_data_key(text: &str) -> Result<Zeroizing<[u8; KEY_LEN]>, String> {
    parse_key(text).ok_or_else(|| "the backup's data key is not a 256-bit key".to_string())
}

/// Anything short of both stores answering "no key" counts as a key, so a restore never adopts a
/// backup's key over one it could not read.
fn key_is_stored(vault: &dyn Vault, data_dir: &Path) -> bool {
    !matches!(
        (read_key_file(&key_file(data_dir)), read_vault_key(vault)),
        (Ok(None), Ok(None))
    )
}

/// Whether this install already holds a key. Never creates one.
pub(crate) fn has_data_key() -> bool {
    if DATA_KEY.get().is_some() {
        return true;
    }
    match DATA_DIR.get() {
        Some(dir) => key_is_stored(&Keyring, dir),
        None => false,
    }
}

fn adopt_into(vault: &dyn Vault, data_dir: &Path, key: &[u8; KEY_LEN]) -> Result<(), String> {
    let path = key_file(data_dir);
    let file = read_key_file(&path)?;
    let kept = read_vault_key(vault).map_err(|e| {
        format!(
            "could not read the OS keyring ({}); the backup's key was not adopted",
            vault_reason(&e)
        )
    })?;
    let existing: Vec<_> = file.into_iter().chain(kept).collect();
    if existing.is_empty() {
        return store_key(vault, &path, key);
    }
    if existing.iter().all(|held| held[..] == key[..]) {
        return Ok(());
    }
    Err("this install already has a different data key; the backup's key was not adopted".into())
}

/// Keep a key from a backup bundle as this install's key. Only called when no key exists yet;
/// the cached key (if any) is left alone, and the app restarts after a restore.
pub(crate) fn adopt_data_key(key: &[u8; KEY_LEN]) -> Result<(), String> {
    let dir = DATA_DIR
        .get()
        .ok_or_else(|| "the app's data directory is not set".to_string())?;
    adopt_into(&Keyring, dir, key)
}

/// Re-seal a file that another install sealed, so it opens under `to`.
pub(crate) fn reseal_file(
    path: &Path,
    purpose: &str,
    from: &[u8; KEY_LEN],
    to: &[u8; KEY_LEN],
) -> Result<(), String> {
    let blob = fs::read(path).map_err(|e| format!("could not read the file: {e}"))?;
    let from_key = subkey_of(from, purpose)?;
    let plain = open_with(&from_key, purpose, &blob)?;
    seal_file_with(path, purpose, to, &plain)
}

/// Read a sealed file under an explicit install key, for restore translation's tests.
#[cfg(test)]
pub(crate) fn open_file_with(
    path: &Path,
    purpose: &str,
    key: &[u8; KEY_LEN],
) -> Result<Zeroizing<Vec<u8>>, String> {
    let blob = fs::read(path).map_err(|e| format!("could not read the file: {e}"))?;
    let sub = subkey_of(key, purpose)?;
    open_with(&sub, purpose, &blob)
}

fn seal_with(key: &[u8; KEY_LEN], purpose: &str, plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| "unusable data key".to_string())?;
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|e| format!("no random source for the nonce: {e}"))?;
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad: purpose.as_bytes(),
            },
        )
        .map_err(|_| "sealing failed".to_string())?;
    let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

fn open_with(
    key: &[u8; KEY_LEN],
    purpose: &str,
    blob: &[u8],
) -> Result<Zeroizing<Vec<u8>>, String> {
    if blob.len() < MAGIC.len() + NONCE_LEN + TAG_LEN {
        return Err("the sealed data is truncated".to_string());
    }
    if &blob[..MAGIC.len()] != MAGIC {
        return Err("the sealed data has an unknown format".to_string());
    }
    let nonce = &blob[MAGIC.len()..MAGIC.len() + NONCE_LEN];
    let ciphertext = &blob[MAGIC.len() + NONCE_LEN..];
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| "unusable data key".to_string())?;
    let plaintext = cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad: purpose.as_bytes(),
            },
        )
        .map_err(|_| "the sealed data is damaged or was sealed for something else".to_string())?;
    Ok(Zeroizing::new(plaintext))
}

pub(crate) fn seal(purpose: &str, plaintext: &[u8]) -> Result<Vec<u8>, String> {
    seal_with(&*subkey(purpose)?, purpose, plaintext)
}

pub(crate) fn open(purpose: &str, blob: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    open_with(&*subkey(purpose)?, purpose, blob)
}

/// Write a sealed file atomically, so a crash leaves either the old file or the new one.
pub(crate) fn seal_file(path: &Path, purpose: &str, plaintext: &[u8]) -> Result<(), String> {
    let blob = seal(purpose, plaintext)?;
    write_atomic(path, &blob)
}

fn seal_file_with(
    path: &Path,
    purpose: &str,
    key: &[u8; KEY_LEN],
    plaintext: &[u8],
) -> Result<(), String> {
    let sub = subkey_of(key, purpose)?;
    let blob = seal_with(&sub, purpose, plaintext)?;
    write_atomic(path, &blob)
}

fn write_atomic(path: &Path, blob: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("could not create the folder: {e}"))?;
    }
    secrets::replace_secret_file(path, blob).map_err(|e| format!("could not write the file: {e}"))
}

pub(crate) fn open_file(path: &Path, purpose: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    let blob = fs::read(path).map_err(|e| format!("could not read the file: {e}"))?;
    open(purpose, &blob)
}

pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

pub(crate) fn decode_base64(text: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    STANDARD
        .decode(text)
        .map(Zeroizing::new)
        .map_err(|e| format!("not valid base64: {e}"))
}

/// Unit tests exercise seal/open without touching the real keyring.
#[cfg(test)]
pub(crate) fn use_test_key() {
    let _ = DATA_KEY.set(Zeroizing::new([7u8; KEY_LEN]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Default)]
    struct FakeVault {
        entries: Mutex<HashMap<String, String>>,
        unavailable: AtomicBool,
        locked: AtomicBool,
        read_unavailable: AtomicBool,
        read_fails: AtomicBool,
    }

    impl Vault for FakeVault {
        fn get(&self, name: &str) -> Result<Option<String>, VaultError> {
            if self.read_unavailable.load(Ordering::SeqCst) {
                return Err(VaultError::Unavailable("Failed to connect to socket".into()));
            }
            if self.read_fails.load(Ordering::SeqCst) {
                return Err(VaultError::Failed("Timeout was reached".into()));
            }
            Ok(self.entries.lock().unwrap().get(name).cloned())
        }
        fn set(&self, name: &str, value: &str) -> Result<(), VaultError> {
            if self.unavailable.load(Ordering::SeqCst) {
                return Err(VaultError::Unavailable("no secret service".into()));
            }
            if self.locked.load(Ordering::SeqCst) {
                return Err(VaultError::Failed("locked".into()));
            }
            self.entries.lock().unwrap().insert(name.into(), value.into());
            Ok(())
        }
        fn remove(&self, name: &str) -> Result<(), VaultError> {
            self.entries.lock().unwrap().remove(name);
            Ok(())
        }
    }

    fn fixed_key() -> [u8; KEY_LEN] {
        [7u8; KEY_LEN]
    }

    fn plaintext_found(blob: &[u8], needle: &[u8]) -> bool {
        blob.windows(needle.len()).any(|w| w == needle)
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_blob_round_trips_and_does_not_carry_its_plaintext() {
        let key = fixed_key();
        let plaintext = br#"{"cookies":"a real session token"}"#;
        let blob = seal_with(&key, "session:instagram:1", plaintext).unwrap();
        assert!(blob.starts_with(MAGIC));
        assert!(!plaintext_found(&blob, b"a real session token"));
        assert_eq!(
            &open_with(&key, "session:instagram:1", &blob).unwrap()[..],
            plaintext
        );
    }

    #[test]
    fn a_blob_only_opens_under_the_purpose_it_was_sealed_for() {
        let key = fixed_key();
        let blob = seal_with(&key, "session:instagram:1", b"x").unwrap();
        assert!(open_with(&key, "session:instagram:2", &blob).is_err());
        assert!(open_with(&key, "session:messenger:1", &blob).is_err());
    }

    #[test]
    fn tampered_and_truncated_blobs_are_rejected() {
        let key = fixed_key();
        let blob = seal_with(&key, "sqlcipher:mail", b"hello").unwrap();
        let mut tampered = blob.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(open_with(&key, "sqlcipher:mail", &tampered).is_err());

        for short in [
            &blob[..blob.len() - 1],
            &blob[..MAGIC.len() + NONCE_LEN],
            &blob[..3],
        ] {
            assert!(open_with(&key, "sqlcipher:mail", short).is_err());
        }
    }

    #[test]
    fn the_key_is_created_once_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let vault = FakeVault::default();
        let first = load_or_create(&vault, dir.path()).unwrap();
        let second = load_or_create(&vault, dir.path()).unwrap();
        assert_eq!(&first[..], &second[..]);
        assert_eq!(vault.entries.lock().unwrap().len(), 1);
        assert!(!key_file(dir.path()).exists());
    }

    #[test]
    fn without_a_keyring_the_key_is_a_private_file_that_moves_into_the_keyring_later() {
        let dir = tempfile::tempdir().unwrap();
        let vault = FakeVault::default();
        vault.unavailable.store(true, Ordering::SeqCst);
        let key = load_or_create(&vault, dir.path()).unwrap();
        let path = key_file(dir.path());
        assert!(path.exists());
        #[cfg(unix)]
        {
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(dir.path().join("secrets").as_path()), 0o700);
        }
        assert_eq!(&load_or_create(&vault, dir.path()).unwrap()[..], &key[..]);

        vault.unavailable.store(false, Ordering::SeqCst);
        assert_eq!(&load_or_create(&vault, dir.path()).unwrap()[..], &key[..]);
        assert!(vault.entries.lock().unwrap().contains_key(KEY_ENTRY));
        assert!(!path.exists(), "a reachable keyring takes the key over");
    }

    #[test]
    fn a_locked_keyring_reports_the_error_and_keeps_no_key_file() {
        let dir = tempfile::tempdir().unwrap();
        let vault = FakeVault::default();
        vault.locked.store(true, Ordering::SeqCst);
        let err = load_or_create(&vault, dir.path()).unwrap_err();
        assert!(err.contains("locked"), "{err}");
        assert!(!key_file(dir.path()).exists());
    }
    fn holding(key: &[u8; KEY_LEN]) -> FakeVault {
        let vault = FakeVault::default();
        vault
            .entries
            .lock()
            .unwrap()
            .insert(KEY_ENTRY.into(), STANDARD.encode(key));
        vault
    }

    fn kept_key(vault: &FakeVault) -> Option<String> {
        vault.entries.lock().unwrap().get(KEY_ENTRY).cloned()
    }

    const KEY_A: [u8; KEY_LEN] = [0xA1; KEY_LEN];
    const KEY_B: [u8; KEY_LEN] = [0xB2; KEY_LEN];

    /// The catalog sealed under `key` by the real SQLCipher path.
    fn seal_app_db(dir: &Path, key: &[u8; KEY_LEN]) {
        let path = dir.join("app.sqlite");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE accounts (id TEXT); INSERT INTO accounts VALUES ('a');")
                .unwrap();
        }
        crate::db::rewrite_database(&path, "sqlcipher:app", None, key).unwrap();
        assert_ne!(&fs::read(&path).unwrap()[..15], b"SQLite format 3");
    }

    fn seal_session(dir: &Path, key: &[u8; KEY_LEN]) {
        let path = dir.join("connectors/instagram/acc-1/session.enc");
        seal_file_with(&path, "session:instagram:acc-1", key, b"{\"cookie\":\"c\"}").unwrap();
    }

    fn write_key_file(dir: &Path, key: &[u8; KEY_LEN]) {
        secrets::write_secret_file(&key_file(dir), STANDARD.encode(key).as_bytes()).unwrap();
    }

    #[test]
    fn a_keyring_that_cannot_be_read_yet_neither_mints_nor_replaces_the_key() {
        let dir = tempfile::tempdir().unwrap();
        seal_app_db(dir.path(), &KEY_A);
        let vault = holding(&KEY_A);
        // Autostart before the Secret Service is up: reads and writes both report no store.
        vault.read_unavailable.store(true, Ordering::SeqCst);
        vault.unavailable.store(true, Ordering::SeqCst);
        assert!(load_or_create(&vault, dir.path()).is_err());
        assert!(!key_file(dir.path()).exists(), "no replacement key file");

        vault.read_unavailable.store(false, Ordering::SeqCst);
        vault.unavailable.store(false, Ordering::SeqCst);
        vault.read_fails.store(true, Ordering::SeqCst);
        assert!(load_or_create(&vault, dir.path()).is_err());
        assert!(!key_file(dir.path()).exists());

        vault.read_fails.store(false, Ordering::SeqCst);
        assert_eq!(&load_or_create(&vault, dir.path()).unwrap()[..], &KEY_A[..]);
        assert_eq!(kept_key(&vault), Some(STANDARD.encode(KEY_A)));
    }

    #[test]
    fn a_fresh_install_without_a_reachable_keyring_still_gets_a_key_file() {
        let dir = tempfile::tempdir().unwrap();
        let vault = FakeVault::default();
        vault.read_unavailable.store(true, Ordering::SeqCst);
        vault.unavailable.store(true, Ordering::SeqCst);
        let key = load_or_create(&vault, dir.path()).unwrap();
        assert_eq!(read_key_file(&key_file(dir.path())).unwrap().as_deref(), Some(&*key));
    }

    #[test]
    fn sealed_data_without_its_key_refuses_a_fresh_key() {
        type Stage = (&'static str, fn(&Path));
        let stage: [Stage; 4] = [
            ("sealed catalog", |d| seal_app_db(d, &KEY_A)),
            ("sealed session", |d| seal_session(d, &KEY_A)),
            ("telegram marker", |d| {
                fs::create_dir_all(d.join("connectors/telegram/t-1")).unwrap();
                fs::write(d.join("connectors/telegram/t-1/db-encrypted"), b"").unwrap();
            }),
            ("gowa store", |d| {
                fs::create_dir_all(d.join("gowa/storages")).unwrap();
                fs::write(d.join("gowa/storages/whatsapp.db"), [0x5au8; 4096]).unwrap();
            }),
        ];
        for (name, make) in stage {
            let dir = tempfile::tempdir().unwrap();
            make(dir.path());
            for unavailable in [false, true] {
                let vault = FakeVault::default();
                vault.read_unavailable.store(unavailable, Ordering::SeqCst);
                vault.unavailable.store(unavailable, Ordering::SeqCst);
                let err = load_or_create(&vault, dir.path()).unwrap_err();
                assert!(err.contains("missing"), "{name}: {err}");
                assert_eq!(kept_key(&vault), None, "{name}: no key minted");
                assert!(!key_file(dir.path()).exists(), "{name}: no key file");
            }
        }

        let dir = tempfile::tempdir().unwrap();
        rusqlite::Connection::open(dir.path().join("app.sqlite"))
            .unwrap()
            .execute_batch("CREATE TABLE t (x);")
            .unwrap();
        let vault = FakeVault::default();
        load_or_create(&vault, dir.path()).expect("a plaintext catalog is not sealed data");
        assert!(kept_key(&vault).is_some());
    }

    #[test]
    fn differing_keys_that_each_open_some_data_are_a_conflict_that_destroys_nothing() {
        let dir = tempfile::tempdir().unwrap();
        seal_app_db(dir.path(), &KEY_A);
        seal_session(dir.path(), &KEY_B);
        let vault = holding(&KEY_A);
        write_key_file(dir.path(), &KEY_B);
        let err = load_or_create(&vault, dir.path()).unwrap_err();
        assert!(err.contains("two different data keys"), "{err}");
        assert_eq!(kept_key(&vault), Some(STANDARD.encode(KEY_A)));
        assert_eq!(
            read_key_file(&key_file(dir.path())).unwrap().as_deref(),
            Some(&KEY_B)
        );
    }

    #[test]
    fn the_key_that_opens_the_data_wins_and_the_other_is_kept_aside() {
        for (sealed_under, other) in [(KEY_A, KEY_B), (KEY_B, KEY_A)] {
            let dir = tempfile::tempdir().unwrap();
            seal_app_db(dir.path(), &sealed_under);
            seal_session(dir.path(), &sealed_under);
            let vault = holding(&KEY_A);
            write_key_file(dir.path(), &KEY_B);
            let key = load_or_create(&vault, dir.path()).unwrap();
            assert_eq!(&key[..], &sealed_under[..]);
            assert_eq!(kept_key(&vault), Some(STANDARD.encode(sealed_under)));
            assert!(!key_file(dir.path()).exists());
            let kept_aside: Vec<_> = fs::read_dir(secrets::secret_dir(dir.path()))
                .unwrap()
                .flatten()
                .filter_map(|e| read_key_file(&e.path()).ok().flatten())
                .collect();
            assert!(
                kept_aside.iter().any(|k| k[..] == other[..]),
                "the losing key is kept in a file"
            );
            assert_eq!(&load_or_create(&vault, dir.path()).unwrap()[..], &sealed_under[..]);
        }
    }

    #[test]
    fn a_damaged_key_is_refused_and_never_replaced() {
        for raw in [&b""[..], b"not a key", b"c2hvcnQ="] {
            let dir = tempfile::tempdir().unwrap();
            fs::write(key_file(dir.path()), raw).unwrap();
            let vault = FakeVault::default();
            assert!(load_or_create(&vault, dir.path()).is_err(), "{raw:?}");
            assert_eq!(fs::read(key_file(dir.path())).unwrap(), raw);
            assert_eq!(kept_key(&vault), None);
        }
        let dir = tempfile::tempdir().unwrap();
        let vault = FakeVault::default();
        vault
            .entries
            .lock()
            .unwrap()
            .insert(KEY_ENTRY.into(), "garbage".into());
        assert!(load_or_create(&vault, dir.path()).is_err());
        assert_eq!(kept_key(&vault).as_deref(), Some("garbage"));
        assert!(!key_file(dir.path()).exists());
    }

    #[test]
    fn a_restore_only_adopts_the_backup_key_when_no_key_exists() {
        let dir = tempfile::tempdir().unwrap();
        let unreadable = holding(&KEY_A);
        unreadable.read_fails.store(true, Ordering::SeqCst);
        assert!(key_is_stored(&unreadable, dir.path()), "an unreadable store may hold a key");
        assert!(adopt_into(&unreadable, dir.path(), &KEY_B).is_err());

        let vault = holding(&KEY_A);
        assert!(key_is_stored(&vault, dir.path()));
        assert!(adopt_into(&vault, dir.path(), &KEY_B).is_err());
        assert_eq!(kept_key(&vault), Some(STANDARD.encode(KEY_A)));

        let empty = FakeVault::default();
        assert!(!key_is_stored(&empty, dir.path()));
        adopt_into(&empty, dir.path(), &KEY_B).unwrap();
        assert_eq!(kept_key(&empty), Some(STANDARD.encode(KEY_B)));
    }
}

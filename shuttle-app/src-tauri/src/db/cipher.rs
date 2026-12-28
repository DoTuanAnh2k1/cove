//! SQLCipher keys for the core databases, and the one-time rewrite of a plaintext file.
//!
//! Every connection gets its raw hex key before any other statement, so there is no PBKDF2 cost
//! at open. A file is only ever replaced after an export that verifies (integrity check plus every
//! table's row count), and the replacement keeps a `.plaintext-bak` marker long enough that an
//! interrupted run is finished on the next open instead of losing data.

use rusqlite::{Connection, OpenFlags};
use std::fs;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

use super::DbError;

pub(crate) type Key = Zeroizing<[u8; 32]>;

/// Written while the encrypted copy is being built; never trusted without a verify.
const MIGRATING: &str = ".enc-migrating";
/// The plaintext file, moved aside for the rename and shredded right after it.
const PLAINTEXT_BAK: &str = ".plaintext-bak";

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn key_hex(key: &Key) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(66));
    out.push_str("x'");
    for byte in key.iter() {
        out.push_str(&format!("{byte:02x}"));
    }
    out.push('\'');
    out
}

/// The key must be the first statement on a connection.
fn apply_key(conn: &Connection, key: &Key) -> rusqlite::Result<()> {
    let sql = Zeroizing::new(format!("PRAGMA key = \"{}\";", &key_hex(key)[..]));
    conn.execute_batch(&sql)
}

fn keyed_conn(path: &Path, key: &Key) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    apply_key(&conn, key)?;
    Ok(conn)
}

/// Whether `path` opens under `key`. Reading `sqlite_master` is what actually checks it.
fn opens_with(path: &Path, key: &Key) -> bool {
    match keyed_conn(path, key) {
        Ok(conn) => conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
            .is_ok(),
        Err(_) => false,
    }
}

fn opens_plaintext(path: &Path) -> bool {
    match Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(conn) => conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
            .is_ok(),
        Err(_) => false,
    }
}

/// Whether a database opens under the subkey derived from an explicit install key.
pub(crate) fn opens_with_data_key(path: &Path, purpose: &str, key: &[u8; 32]) -> bool {
    match crate::crypto::subkey_with(key, purpose) {
        Ok(sub) => opens_with(path, &sub),
        Err(_) => false,
    }
}

/// Remove a file an export abandoned, with the companions SQLite may have made for it.
fn discard(path: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let companion = sibling(path, suffix);
        if companion.exists() {
            let _ = fs::remove_file(&companion);
        }
    }
}

fn is_real_file(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false)
}

/// A plaintext SQLite file names itself in its first 16 bytes. Checking that first keeps the
/// usual migration from probing with a key it does not have (SQLCipher logs a failed HMAC).
fn has_sqlite_header(path: &Path) -> bool {
    use std::io::Read as _;
    let mut head = [0u8; 16];
    fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut head))
        .map(|_| &head == b"SQLite format 3\0")
        .unwrap_or(false)
}

fn restrict(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Flush a file's contents to disk before anything depends on it being there.
fn sync_file(path: &Path) -> std::io::Result<()> {
    fs::OpenOptions::new().read(true).write(true).open(path)?.sync_all()
}

/// Flush a directory entry (a rename or a removal) to disk. Windows has no directory handle to
/// sync; its renames are already write-through.
fn sync_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Overwrite then remove: a leftover plaintext copy must not stay readable in free space.
pub(crate) fn shred(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        if meta.is_file() {
            let zeros = vec![0u8; meta.len().min(1 << 20) as usize];
            if let Ok(mut file) = fs::OpenOptions::new().write(true).open(path) {
                use std::io::Write as _;
                let mut left = meta.len();
                while left > 0 && !zeros.is_empty() {
                    let chunk = zeros.len().min(left as usize);
                    if file.write_all(&zeros[..chunk]).is_err() {
                        break;
                    }
                    left -= chunk as u64;
                }
                let _ = file.sync_all();
            }
        }
    }
    let _ = fs::remove_file(path);
}

fn table_names(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

fn row_counts(conn: &Connection) -> rusqlite::Result<Vec<(String, i64)>> {
    let mut out = Vec::new();
    for name in table_names(conn)? {
        let sql = format!("SELECT COUNT(*) FROM \"{}\"", name.replace('"', "\"\""));
        let count = conn.query_row(&sql, [], |r| r.get::<_, i64>(0))?;
        out.push((name, count));
    }
    Ok(out)
}

fn verify_copy(source: &Connection, copy_path: &Path, key: &Key) -> Result<(), DbError> {
    let copy = keyed_conn(copy_path, key)
        .map_err(|e| DbError::InvalidInput(format!("the encrypted copy does not open: {e}")))?;
    let check: String = copy
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|e| DbError::InvalidInput(format!("the encrypted copy did not verify: {e}")))?;
    if check != "ok" {
        return Err(DbError::InvalidInput(format!(
            "the encrypted copy failed its integrity check: {check}"
        )));
    }
    let before = row_counts(source)
        .map_err(|e| DbError::InvalidInput(format!("could not count rows: {e}")))?;
    let after = row_counts(&copy)
        .map_err(|e| DbError::InvalidInput(format!("could not count the encrypted rows: {e}")))?;
    if before != after {
        return Err(DbError::InvalidInput(
            "the encrypted copy lost rows; the original is unchanged".to_string(),
        ));
    }
    Ok(())
}

/// Export `path` (plaintext, or sealed under `from`) into a new file sealed under `to`.
fn rewrite_with_keys(
    path: &Path,
    from: Option<&Key>,
    to: &Key,
) -> Result<(), DbError> {
    let tmp = sibling(path, MIGRATING);
    let bak = sibling(path, PLAINTEXT_BAK);
    discard(&tmp);

    // CREATE: the ATTACH below makes the encrypted copy, and the parent's flags govern it.
    let source = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| DbError::InvalidInput(format!("could not open the database to encrypt: {e}")))?;
    let effective_from = match from {
        Some(key) if opens_with(path, key) => Some(key),
        Some(_) => None,
        None => None,
    };
    if let Some(key) = effective_from {
        apply_key(&source, key)
            .map_err(|e| DbError::InvalidInput(format!("the database key was refused: {e}")))?;
    }
    source
        .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
        .map_err(|_| {
            DbError::InvalidInput(
                "the database is neither plaintext nor readable with this install's key"
                    .to_string(),
            )
        })?;

    let tmp_sql = tmp.to_string_lossy().replace('\'', "''");
    // The key text lives only in these two statements; zeroize them after use.
    let attach = Zeroizing::new(format!(
        "ATTACH DATABASE '{tmp_sql}' AS enc KEY \"{}\";",
        &key_hex(to)[..]
    ));
    if let Err(e) = source.execute_batch(&attach) {
        discard(&tmp);
        return Err(DbError::InvalidInput(format!(
            "could not create the encrypted copy: {e}"
        )));
    }
    if let Err(e) = source.execute_batch("SELECT sqlcipher_export('enc'); DETACH DATABASE enc;") {
        discard(&tmp);
        return Err(DbError::InvalidInput(format!(
            "could not write the encrypted copy: {e}"
        )));
    }
    drop(source);
    restrict(&tmp);

    if let Err(e) = verify_copy_path(path, effective_from, &tmp, to) {
        discard(&tmp);
        return Err(e);
    }

    // The sealed replacement is durable before the plaintext source is touched. The source, its
    // `-wal`, `-shm` and `-journal` are one migration unit: nothing of it is destroyed until the
    // replacement is on disk under the final name and its directory entry is flushed.
    sync_file(&tmp)
        .map_err(|e| DbError::InvalidInput(format!("could not flush the encrypted copy: {e}")))?;
    // Crash-safe order: the plaintext file moves aside first, so a crash leaves either the
    // original or a `.plaintext-bak` that the next open resolves. Its companions belong to the
    // plaintext file and go before the sealed file takes the name.
    fs::rename(path, &bak)
        .map_err(|e| DbError::InvalidInput(format!("could not set the database aside: {e}")))?;
    remove_plaintext_wal(path);
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::rename(&bak, path);
        discard(&tmp);
        return Err(DbError::InvalidInput(format!(
            "could not put the encrypted database in place: {e}"
        )));
    }
    sync_dir(path);
    shred(&bak);
    sync_dir(path);
    restrict(path);
    Ok(())
}

fn verify_copy_path(
    source_path: &Path,
    from: Option<&Key>,
    copy_path: &Path,
    to: &Key,
) -> Result<(), DbError> {
    let source = match from {
        Some(key) => keyed_conn(source_path, key),
        None => Connection::open(source_path),
    }
    .map_err(|e| DbError::InvalidInput(format!("could not reopen the database: {e}")))?;
    verify_copy(&source, copy_path, to)
}

/// Finish or undo whatever an interrupted rewrite left behind.
fn recover(path: &Path, key: &Key) -> Result<(), DbError> {
    let tmp = sibling(path, MIGRATING);
    let bak = sibling(path, PLAINTEXT_BAK);
    if bak.exists() {
        if !path.exists() && tmp.exists() && opens_with(&tmp, key) {
            fs::rename(&tmp, path)
                .map_err(|e| DbError::InvalidInput(format!("could not finish the rewrite: {e}")))?;
            remove_plaintext_wal(path);
        }
        if path.exists() && opens_with(path, key) {
            shred(&bak);
            discard(&tmp);
            return Ok(());
        }
        return Err(DbError::InvalidInput(format!(
            "an interrupted encryption of {} left no readable file; it was not touched",
            path.display()
        )));
    }
    // Without the marker the original is still in place, so a stray copy is just removed.
    discard(&tmp);
    Ok(())
}

/// Overwrite and remove every companion SQLite keeps for `path`: the write-ahead log, its index
/// and the rollback journal (which can hold plaintext pages of a database in journal mode).
fn remove_plaintext_wal(path: &Path) {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let companion = PathBuf::from(name);
        if companion.exists() {
            shred(&companion);
        }
    }
}

/// Remove a database's write-ahead log and its index after their pages have been checkpointed
/// into the database file.
pub(crate) fn remove_write_ahead_log(path: &Path) {
    remove_plaintext_wal(path);
}

/// Fold a database's `-wal` into its main file and clear its companions, so the file can be
/// renamed alone. The file may still be plaintext (an older build) or already sealed under
/// `purpose`'s key. Opening it also rolls back a hot `-journal`. Errors when a log still holds
/// frames afterwards, so the caller knows the companions must travel with the file.
pub(crate) fn fold_companions(path: &Path, purpose: &str) -> Result<(), DbError> {
    let wal = sibling(path, "-wal");
    let journal = sibling(path, "-journal");
    if !wal.exists() && !journal.exists() {
        return Ok(());
    }
    let key = crate::crypto::subkey(purpose)
        .map_err(|e| DbError::InvalidInput(format!("no database key: {e}")))?;
    let conn = if opens_with(path, &key) {
        keyed_conn(path, &key)?
    } else if has_sqlite_header(path) {
        Connection::open(path)?
    } else {
        return Err(DbError::InvalidInput(format!(
            "{} is neither plaintext nor readable with this install's key",
            path.display()
        )));
    };
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))?;
    let (busy, logged, copied): (i64, i64, i64) =
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    drop(conn);
    if busy != 0 || (logged > 0 && copied < logged) {
        return Err(DbError::InvalidInput(
            "the write-ahead log could not be folded into the database".to_string(),
        ));
    }
    if fs::metadata(&wal).map(|m| m.len() > 0).unwrap_or(false) || journal.exists() {
        return Err(DbError::InvalidInput(
            "the database still has a log beside it".to_string(),
        ));
    }
    remove_plaintext_wal(path);
    sync_file(path).map_err(DbError::from)?;
    sync_dir(path);
    Ok(())
}

/// Make sure an existing database is sealed under `path`'s purpose key. A fresh or missing file
/// needs no work; it is created sealed on its first write.
pub(crate) fn prepare(path: &Path, purpose: &str) -> Result<(), DbError> {
    let key = crate::crypto::subkey(purpose)
        .map_err(|e| DbError::InvalidInput(format!("no database key: {e}")))?;
    recover(path, &key)?;
    if !is_real_file(path) || opens_with(path, &key) {
        return Ok(());
    }
    if !has_sqlite_header(path) && !opens_plaintext(path) {
        return Err(DbError::InvalidInput(format!(
            "{} is encrypted with a key this install does not have, or is damaged; it was left untouched",
            path.display()
        )));
    }
    rewrite_with_keys(path, None, &key)?;
    tracing::info!("encrypted a plaintext database at {}", path.display());
    Ok(())
}

/// Open a database that [`prepare`] has already sealed.
pub(crate) fn open(path: &Path, purpose: &str) -> Result<Connection, DbError> {
    let key = crate::crypto::subkey(purpose)
        .map_err(|e| DbError::InvalidInput(format!("no database key: {e}")))?;
    keyed_conn(path, &key).map_err(DbError::from)
}

/// Re-seal a restored database: plaintext or sealed under `from` becomes sealed under `to`.
pub(crate) fn rewrite(
    path: &Path,
    purpose: &str,
    from: Option<&[u8; 32]>,
    to: &[u8; 32],
) -> Result<(), DbError> {
    let to_key = crate::crypto::subkey_with(to, purpose)
        .map_err(|e| DbError::InvalidInput(format!("no database key: {e}")))?;
    let from_key = from
        .map(|key| {
            crate::crypto::subkey_with(key, purpose)
                .map_err(|e| DbError::InvalidInput(format!("no database key: {e}")))
        })
        .transpose()?;
    recover(path, &to_key)?;
    if opens_with(path, &to_key) {
        return Ok(());
    }
    if !has_sqlite_header(path)
        && !opens_plaintext(path)
        && from_key
            .as_ref()
            .is_none_or(|k| !opens_with(path, k))
    {
        return Err(DbError::InvalidInput(format!(
            "{} is encrypted with a key this install does not have, or is damaged; it was left untouched",
            path.display()
        )));
    }
    rewrite_with_keys(path, from_key.as_ref(), &to_key)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_plaintext(path: &Path) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE t (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
             INSERT INTO t (body) VALUES ('first'), ('second'), ('third');",
        )
        .unwrap();
    }

    fn counts(path: &Path, key: &Key) -> Vec<(String, i64)> {
        row_counts(&keyed_conn(path, key).unwrap()).unwrap()
    }

    #[test]
    fn a_sealed_file_is_not_plaintext_and_only_its_key_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        create_plaintext(&path);
        let to = Zeroizing::new([7u8; 32]);
        rewrite_with_keys(&path, None, &to).unwrap();

        let bytes = fs::read(&path).unwrap();
        assert_ne!(&bytes[..15], b"SQLite format 3");
        assert!(!bytes.windows(7).any(|w| w == b"second"));
        assert_eq!(
            counts(&path, &to),
            vec![("t".to_string(), 3)],
            "every row survives"
        );

        let wrong = Zeroizing::new([9u8; 32]);
        assert!(!opens_with(&path, &wrong));
    }

    #[test]
    fn a_copy_interrupted_after_its_export_is_redone_from_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        create_plaintext(&path);
        let to = Zeroizing::new([7u8; 32]);
        let tmp = sibling(&path, MIGRATING);
        fs::copy(&path, &tmp).unwrap();
        // The crash leaves a half-written encrypted copy next to an intact original.
        let mut half = fs::read(&tmp).unwrap();
        half.truncate(half.len() / 2);
        fs::write(&tmp, &half).unwrap();

        recover(&path, &to).unwrap();
        assert!(!tmp.exists(), "the untrusted copy is dropped");
        assert!(opens_plaintext(&path), "the original still opens plaintext");

        rewrite_with_keys(&path, None, &to).unwrap();
        assert_eq!(counts(&path, &to), vec![("t".to_string(), 3)]);
    }

    #[test]
    fn a_crash_between_the_two_renames_finishes_on_the_verified_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        let encrypted = dir.path().join("source.sqlite");
        create_plaintext(&encrypted);
        let to = Zeroizing::new([7u8; 32]);
        rewrite_with_keys(&encrypted, None, &to).unwrap();

        let tmp = sibling(&path, MIGRATING);
        let bak = sibling(&path, PLAINTEXT_BAK);
        fs::copy(&encrypted, &tmp).unwrap();
        fs::copy(&encrypted, &bak).unwrap();

        recover(&path, &to).unwrap();
        assert!(path.exists() && !tmp.exists() && !bak.exists());
        assert_eq!(counts(&path, &to), vec![("t".to_string(), 3)]);
    }

    #[test]
    fn a_foreign_key_is_reported_and_the_file_is_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sqlite");
        create_plaintext(&path);
        let other = Zeroizing::new([3u8; 32]);
        rewrite_with_keys(&path, None, &other).unwrap();
        let before = fs::read(&path).unwrap();

        let wrong = Zeroizing::new([7u8; 32]);
        let err = rewrite_with_keys(&path, Some(&wrong), &wrong).unwrap_err();
        assert!(
            err.to_string().contains("neither plaintext nor readable"),
            "{err}"
        );
        assert_eq!(fs::read(&path).unwrap(), before, "the file is unchanged");
    }
}

// Licensed under the Apache License, Version 2.0.
//! Encrypted-only opening for Ode's private crypto store. No plaintext conversion is performed.
use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::time::Duration;

use matrix_sdk_crypto::store::CryptoStore;
use matrix_sdk_store_encryption::StoreCipher;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use zeroize::Zeroizing;

use crate::SqliteCryptoStore;

const DATABASE: &str = "matrix-sdk-crypto.sqlite3";
const LOCK: &str = ".ode-encrypted-store.lock";
// The pool can finish closing before detached SQLite connection destruction completes.
const METADATA_BUSY_TIMEOUT: Duration = Duration::from_secs(2);
type Result<T> = std::result::Result<T, String>;

fn error() -> String {
    "Could not safely open this account's encryption store; existing keys were preserved.".into()
}
fn unlock_error() -> String {
    "Could not unlock this account's encryption store with the saved vault key.".into()
}

enum Metadata {
    Empty,
    Plaintext,
    Encrypted(Vec<u8>),
}

/// Only metadata is read. Unknown databases are never interpreted as permission to create a key.
fn metadata(directory: &Path) -> Result<Metadata> {
    let database = directory.join(DATABASE);
    match fs::symlink_metadata(&database) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Metadata::Empty),
        Ok(metadata) if metadata.is_file() => {},
        _ => return Err(error()),
    }
    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| error())?;
    connection.busy_timeout(METADATA_BUSY_TIMEOUT).map_err(|_| error())?;
    let count: i64 = connection
        .query_row("SELECT count(*) FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'", [], |row| {
            row.get(0)
        })
        .map_err(|_| error())?;
    if count == 0 {
        return Ok(Metadata::Empty);
    }
    let cipher: Option<Vec<u8>> = connection
        .query_row("SELECT value FROM kv WHERE key='cipher'", [], |row| row.get(0))
        .optional()
        .map_err(|_| error())?;
    if let Some(cipher) = cipher {
        // Even invalid ciphertext must protect against generating a replacement vault key.
        return Ok(Metadata::Encrypted(cipher));
    }
    let version: Vec<u8> = connection
        .query_row("SELECT value FROM kv WHERE key='version'", [], |row| row.get(0))
        .map_err(|_| error())?;
    if version != [19] {
        return Err(error());
    }
    Ok(Metadata::Plaintext)
}

fn private_file(file: &Path, new: bool) -> Result<File> {
    if fs::symlink_metadata(file).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(error());
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(!new).create_new(new);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(file).map_err(|_| error())
}

fn prepare(directory: &Path, key: &[u8; 32]) -> Result<File> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(directory).map_err(|_| error())?;
    let lock = private_file(&directory.join(LOCK), false)?;
    lock.try_lock()
        .map_err(|_| "This account's encryption store is already being opened.".to_owned())?;
    match metadata(directory)? {
        Metadata::Empty => {
            // Establish restrictive permissions before SQLite creates its tables or cipher.
            if !directory.join(DATABASE).exists() {
                drop(private_file(&directory.join(DATABASE), true)?);
            }
        },
        Metadata::Plaintext => {
            // Upstream open_with_key would otherwise add a cipher without converting old records.
            return Err("This account's existing encryption store is not encrypted. It was left unchanged; this build does not migrate plaintext stores.".into());
        },
        Metadata::Encrypted(cipher) => {
            StoreCipher::import_with_key(key, &cipher).map_err(|_| unlock_error())?;
        },
    }
    Ok(lock)
}

impl SqliteCryptoStore {
    /// Read-only cipher probe for the missing-vault guard. Missing/empty databases return false;
    /// malformed or unknown databases fail closed. No store or vault key is created by this call.
    pub fn has_encrypted_store(directory: impl AsRef<Path>) -> Result<bool> {
        Ok(matches!(metadata(directory.as_ref())?, Metadata::Encrypted(_)))
    }

    /// Open a fresh or already encrypted crypto store with the caller's durably saved vault key.
    /// Existing plaintext databases are rejected unchanged. The caller must hold its account guard.
    pub async fn open_encrypted(
        directory: impl AsRef<Path>,
        key: &[u8; 32],
        expected_user: &ruma::UserId,
    ) -> Result<Self> {
        let directory = directory.as_ref().to_owned();
        let saved_key = Zeroizing::new(*key);
        let _lock = tokio::task::spawn_blocking({
            let directory = directory.clone();
            move || prepare(&directory, &saved_key)
        })
        .await
        .map_err(|_| error())??;
        let store = Self::open_with_key(&directory, Some(key))
            .await
            .map_err(|_| unlock_error())?;
        let account = match store.load_account().await {
            Ok(account) => account,
            Err(_) => {
                let _ = store.close().await;
                return Err(unlock_error());
            },
        };
        if account.is_some_and(|account| account.user_id.as_str() != expected_user.as_str()) {
            let _ = store.close().await;
            return Err("This encryption store belongs to another Matrix account.".into());
        }
        Ok(store)
    }
}

#[cfg(test)]
mod tests {
    use ruma::user_id;

    use super::*;

    #[tokio::test]
    async fn nonempty_plaintext_is_rejected_without_adding_a_cipher() {
        let directory = tempfile::tempdir().unwrap();
        let plain = SqliteCryptoStore::open(directory.path(), None).await.unwrap();
        plain
            .set_custom_value("preserved", b"plaintext fixture".to_vec())
            .await
            .unwrap();
        plain.close().await.unwrap();
        drop(plain);
        let database = directory.path().join(DATABASE);
        let before = fs::read(&database).unwrap();
        assert!(
            SqliteCryptoStore::open_encrypted(
                directory.path(),
                &[7; 32],
                user_id!("@test:example.org")
            )
            .await
            .is_err()
        );
        assert!(!SqliteCryptoStore::has_encrypted_store(directory.path()).unwrap());
        assert_eq!(fs::read(database).unwrap(), before);
        let plain = SqliteCryptoStore::open(directory.path(), None).await.unwrap();
        assert_eq!(
            plain.get_custom_value("preserved").await.unwrap().as_deref(),
            Some(b"plaintext fixture".as_slice())
        );
        plain.close().await.unwrap();
    }

    #[tokio::test]
    async fn an_open_in_progress_is_refused_without_initializing_a_database() {
        let directory = tempfile::tempdir().unwrap();
        let _lock = prepare(directory.path(), &[7; 32]).unwrap();
        assert!(
            SqliteCryptoStore::open_encrypted(
                directory.path(),
                &[7; 32],
                user_id!("@test:example.org")
            )
            .await
            .is_err()
        );
        assert!(!SqliteCryptoStore::has_encrypted_store(directory.path()).unwrap());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinked_database_is_never_opened_or_replaced() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("untouched");
        fs::write(&target, b"untouched fixture").unwrap();
        symlink(&target, directory.path().join(DATABASE)).unwrap();
        assert!(SqliteCryptoStore::has_encrypted_store(directory.path()).is_err());
        assert!(
            SqliteCryptoStore::open_encrypted(
                directory.path(),
                &[7; 32],
                user_id!("@test:example.org")
            )
            .await
            .is_err()
        );
        assert_eq!(fs::read(target).unwrap(), b"untouched fixture");
    }
}

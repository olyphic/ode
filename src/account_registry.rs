//! Application-owned public account metadata. Secrets and SDK stores remain separately owned.
//!
//! Read-only discovery never creates a database. Mutations use immediate transactions;
//! account aliases and storage identities are distinct from stable registry IDs.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::config::ApplicationSettings;

const SCHEMA: i64 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredAccount {
    /// Stable application identity. This is never substituted into existing vault bindings.
    pub id: String,
    /// Stable account alias accepted by the existing account-selection CLI.
    pub name: String,
    pub nickname: String,
    pub user_id: String,
    pub homeserver: String,
    pub storage_name: String,
    pub data_root: PathBuf,
    pub cache_root: PathBuf,
    pub downloads_root: Option<PathBuf>,
    pub removed: bool,
}

impl StoredAccount {
    pub fn from_settings(name: &str, settings: &ApplicationSettings) -> Self {
        Self {
            id: String::new(),
            name: name.into(),
            nickname: name.into(),
            user_id: settings.user_id.to_string(),
            homeserver: settings.profile.url.as_ref().map(ToString::to_string).unwrap_or_default(),
            storage_name: settings.profile_name.clone(),
            data_root: settings.dirs.data.clone(),
            cache_root: settings.dirs.cache.clone(),
            downloads_root: settings.dirs.downloads.clone(),
            removed: false,
        }
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if !crate::config::validate_profile_name(&self.name) ||
            !crate::config::validate_profile_name(&self.storage_name)
        {
            return Err("Account registry contains an invalid account or storage name.".into());
        }
        matrix_sdk::ruma::UserId::parse(&self.user_id)
            .map_err(|_| "Account registry contains an invalid Matrix user ID.".to_owned())?;
        if !self.homeserver.is_empty() {
            let url = url::Url::parse(&self.homeserver)
                .map_err(|_| "Account registry contains an invalid homeserver.".to_owned())?;
            if !matches!(url.scheme(), "http" | "https") ||
                url.host_str().is_none() ||
                !url.username().is_empty() ||
                url.password().is_some() ||
                url.query().is_some() ||
                url.fragment().is_some()
            {
                return Err("Account registry contains an invalid homeserver.".into());
            }
        }
        for root in [&self.data_root, &self.cache_root] {
            if !root.is_absolute() {
                return Err("Account registry storage roots must be absolute paths.".into());
            }
        }
        if self.downloads_root.as_ref().is_some_and(|path| !path.is_absolute()) {
            return Err("Account registry download roots must be absolute paths.".into());
        }
        Ok(())
    }

    fn same_identity(&self, other: &Self) -> bool {
        self.user_id == other.user_id && self.homeserver == other.homeserver
    }

    fn same_storage(&self, other: &Self) -> bool {
        self.storage_name == other.storage_name &&
            self.data_root == other.data_root &&
            self.cache_root == other.cache_root
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Snapshot {
    pub accounts: Vec<StoredAccount>,
    pub last_used: Option<String>,
    pub selected_profile: Option<String>,
    pub local_state: BTreeMap<String, BTreeMap<String, String>>,
}

pub(crate) struct AccountRegistry {
    connection: Connection,
}

impl AccountRegistry {
    /// Missing registry is an empty read-only discovery result, never an implicit migration.
    pub fn read(path: &Path) -> Result<Snapshot, String> {
        match fs::metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Snapshot::default());
            },
            Err(_) => return Err("Could not inspect the account registry.".into()),
            Ok(metadata) if !metadata.is_file() => {
                return Err("The account registry path is not a file.".into());
            },
            Ok(_) => {},
        }
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| "Could not open the account registry for reading.".to_owned())?;
        check_schema(&connection)?;
        Self { connection }.snapshot()
    }

    pub fn open(path: &Path) -> Result<Self, String> {
        let parent = path.parent().ok_or("The account registry path has no parent.")?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(parent)
            .map_err(|_| "Could not create the account data directory.")?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(path) {
            Ok(_) => {},
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {},
            Err(_) => return Err("Could not create the account registry.".into()),
        };
        let mut connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|_| "Could not open the account registry.".to_owned())?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(|_| "Could not configure the account registry.".to_owned())?;
        {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| "Could not initialize the account registry.".to_owned())?;
            let version: i64 = transaction
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .map_err(|_| "Could not read the account registry schema.".to_owned())?;
            if version == 0 {
                let tables: i64 = transaction
                    .query_row(
                        "SELECT COUNT(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(|_| "Could not inspect the account registry schema.".to_owned())?;
                if tables != 0 {
                    return Err("The account registry schema is unsupported.".into());
                }
                transaction.execute_batch(
                "CREATE TABLE accounts (
                    id TEXT PRIMARY KEY NOT NULL,
                    name TEXT UNIQUE NOT NULL,
                    nickname TEXT NOT NULL,
                    user_id TEXT NOT NULL,
                    homeserver TEXT NOT NULL,
                    storage_name TEXT UNIQUE NOT NULL,
                    data_root TEXT NOT NULL,
                    cache_root TEXT NOT NULL,
                    downloads_root TEXT,
                    removed INTEGER NOT NULL DEFAULT 0 CHECK (removed IN (0, 1)),
                    position INTEGER NOT NULL
                );
                CREATE TABLE app_state (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);
                CREATE TABLE account_state (
                    account_id TEXT NOT NULL REFERENCES accounts(id),
                    key TEXT NOT NULL,
                    value TEXT NOT NULL,
                    PRIMARY KEY (account_id, key)
                );
                CREATE TABLE local_state (namespace TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(namespace,key));
                PRAGMA user_version = 1;",
            )
            .map_err(|_| "Could not initialize the account registry.".to_owned())?;
            } else if version != SCHEMA {
                return Err("The account registry schema is unsupported; restore a compatible application or registry.".into());
            }
            transaction
                .commit()
                .map_err(|_| "Could not commit the account registry initialization.".to_owned())?;
        }
        check_schema(&connection)?;
        connection
            .execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(|_| "Could not configure the account registry.".to_owned())?;
        Ok(Self { connection })
    }

    pub fn snapshot(&self) -> Result<Snapshot, String> {
        let _read_transaction = self
            .connection
            .unchecked_transaction()
            .map_err(|_| "Could not begin a consistent account registry read.".to_owned())?;
        let mut statement = self.connection.prepare(
            "SELECT id,name,nickname,user_id,homeserver,storage_name,data_root,cache_root,downloads_root,removed
             FROM accounts ORDER BY position,name",
        ).map_err(|_| "Could not read account metadata.".to_owned())?;
        let accounts = statement
            .query_map([], read_account)
            .map_err(|_| "Could not read account metadata.".to_owned())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "Could not decode account metadata.".to_owned())?;
        for account in &accounts {
            account.validate()?;
        }
        let mut local_state: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        let mut statement = self
            .connection
            .prepare("SELECT namespace,key,value FROM local_state ORDER BY namespace,key")
            .map_err(|_| "Could not read local application state.".to_owned())?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            })
            .map_err(|_| "Could not read local application state.".to_owned())?;
        for row in rows {
            let (namespace, key, value) =
                row.map_err(|_| "Could not decode local application state.".to_owned())?;
            local_state.entry(namespace).or_default().insert(key, value);
        }
        Ok(Snapshot {
            accounts,
            local_state,
            last_used: state(&self.connection, "last_used")?,
            selected_profile: state(&self.connection, "selected_profile")?,
        })
    }

    /// Insert a new identity, or restore exactly the same identity and storage on retry.
    pub fn save(&mut self, mut account: StoredAccount) -> Result<StoredAccount, String> {
        account.validate()?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "Could not begin the account metadata update.".to_owned())?;
        save_in(&transaction, &mut account)?;
        put_state(&transaction, "last_used", Some(&account.name))?;
        transaction
            .commit()
            .map_err(|_| "Could not save account metadata.".to_owned())?;
        Ok(account)
    }

    /// Import is all-or-nothing and never overwrites remembered choices on an idempotent retry.
    #[cfg(test)]
    pub fn import(
        &mut self,
        accounts: &[StoredAccount],
        last_used: Option<&str>,
        removed: &BTreeSet<String>,
    ) -> Result<(), String> {
        self.import_with_state(accounts, last_used, removed, &BTreeMap::new(), "")
            .map(|_| ())
    }

    pub fn import_with_state(
        &mut self,
        accounts: &[StoredAccount],
        last_used: Option<&str>,
        removed: &BTreeSet<String>,
        local_state: &BTreeMap<String, BTreeMap<String, String>>,
        migration_id: &str,
    ) -> Result<bool, String> {
        for account in accounts {
            account.validate()?;
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "Could not begin the account import.".to_owned())?;
        let marker = format!("migration:{migration_id}");
        if !migration_id.is_empty() &&
            transaction
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM local_state WHERE namespace='global' AND key=?1)",
                    [&marker],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(|_| "Could not read the account import marker.".to_owned())?
        {
            return Ok(false);
        }
        for account in accounts {
            let mut account = account.clone();
            account.removed |= removed.contains(&account.name) ||
                self::account(&transaction, &account.name)?
                    .is_some_and(|existing| existing.removed);
            save_in(&transaction, &mut account)?;
        }
        if state(&transaction, "last_used")?.is_none() &&
            let Some(name) = last_used &&
            !removed.contains(name)
        {
            let active: bool = transaction
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM accounts WHERE name=?1 AND removed=0)",
                    [name],
                    |row| row.get(0),
                )
                .map_err(|_| "Could not verify the imported account selection.".to_owned())?;
            if active {
                put_state(&transaction, "last_used", Some(name))?;
            }
        }
        for (namespace, values) in local_state {
            for (key, value) in values {
                transaction
                    .execute(
                        "INSERT OR IGNORE INTO local_state(namespace,key,value) VALUES(?1,?2,?3)",
                        params![namespace, key, value],
                    )
                    .map_err(|_| "Could not import local application state.".to_owned())?;
            }
        }
        if !migration_id.is_empty() {
            transaction
                .execute(
                    "INSERT INTO local_state(namespace,key,value) VALUES('global',?1,'complete')",
                    [&marker],
                )
                .map_err(|_| "Could not save the account import marker.".to_owned())?;
        }
        transaction
            .commit()
            .map_err(|_| "Could not commit the account import.".to_owned())?;
        Ok(true)
    }

    /// Remove only the identity the caller actually revoked. Rows retain their storage reservation.
    pub fn remove(&mut self, name: &str, user_id: &str, homeserver: &str) -> Result<(), String> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "Could not begin account removal.".to_owned())?;
        let current = account(&transaction, name)?.ok_or(
            "This account changed while removal was in progress. Reopen accounts and try again.",
        )?;
        if current.user_id != user_id || current.homeserver != homeserver {
            return Err("This account changed while removal was in progress. Reopen accounts and try again.".into());
        }
        transaction
            .execute("UPDATE accounts SET removed=1 WHERE id=?1", [&current.id])
            .map_err(|_| "Could not remove account metadata.".to_owned())?;
        if state(&transaction, "last_used")?.as_deref() == Some(name) {
            put_state(&transaction, "last_used", None)?;
        }
        transaction
            .commit()
            .map_err(|_| "Could not commit account removal.".into())
    }

    pub fn select_profile(&mut self, profile: Option<&str>) -> Result<(), String> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "Could not begin preference profile selection.".to_owned())?;
        put_state(&transaction, "selected_profile", profile)?;
        transaction
            .commit()
            .map_err(|_| "Could not remember the preference profile.".into())
    }

    #[cfg(test)]
    pub fn rename(&mut self, name: &str, nickname: &str) -> Result<(), String> {
        let nickname = nickname.trim();
        if nickname.is_empty() || nickname.len() > 256 {
            return Err("Account nicknames must contain 1–256 bytes.".into());
        }
        let changed = self
            .connection
            .execute("UPDATE accounts SET nickname=?1 WHERE name=?2 AND removed=0", params![
                nickname, name
            ])
            .map_err(|_| "Could not rename the account.".to_owned())?;
        if changed != 1 {
            return Err("The account is no longer available.".into());
        }
        Ok(())
    }

    pub fn get_local(&self, namespace: &str, key: &str) -> Result<Option<String>, String> {
        self.connection
            .query_row(
                "SELECT value FROM local_state WHERE namespace=?1 AND key=?2",
                params![namespace, key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| "Could not read local application state.".into())
    }

    pub fn set_local(
        &mut self,
        namespace: &str,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        if let Some(value) = value {
            self.connection.execute("INSERT INTO local_state(namespace,key,value) VALUES(?1,?2,?3) ON CONFLICT(namespace,key) DO UPDATE SET value=excluded.value",params![namespace,key,value])
                .map_err(|_| "Could not save local application state.".to_owned())?;
        } else {
            self.connection
                .execute("DELETE FROM local_state WHERE namespace=?1 AND key=?2", params![
                    namespace, key
                ])
                .map_err(|_| "Could not clear local application state.".to_owned())?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn account_value(&self, name: &str, key: &str) -> Result<Option<String>, String> {
        self.connection.query_row(
            "SELECT s.value FROM account_state s JOIN accounts a ON a.id=s.account_id WHERE a.name=?1 AND s.key=?2",
            params![name, key], |row| row.get(0),
        ).optional().map_err(|_| "Could not read remembered account state.".into())
    }

    #[cfg(test)]
    pub fn set_account_value(
        &mut self,
        name: &str,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "Could not begin remembered account state update.".to_owned())?;
        let account = account(&transaction, name)?.ok_or("The account is no longer available.")?;
        if let Some(value) = value {
            transaction
                .execute(
                    "INSERT INTO account_state(account_id,key,value) VALUES(?1,?2,?3)
                 ON CONFLICT(account_id,key) DO UPDATE SET value=excluded.value",
                    params![account.id, key, value],
                )
                .map_err(|_| "Could not save remembered account state.".to_owned())?;
        } else {
            transaction
                .execute("DELETE FROM account_state WHERE account_id=?1 AND key=?2", params![
                    account.id, key
                ])
                .map_err(|_| "Could not clear remembered account state.".to_owned())?;
        }
        transaction
            .commit()
            .map_err(|_| "Could not commit remembered account state.".into())
    }
}

fn check_schema(connection: &Connection) -> Result<(), String> {
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|_| "Could not read the account registry schema.".to_owned())?;
    if version != SCHEMA {
        return Err("The account registry schema is unsupported; restore a compatible application or registry.".into());
    }
    Ok(())
}

fn read_account(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredAccount> {
    Ok(StoredAccount {
        id: row.get(0)?,
        name: row.get(1)?,
        nickname: row.get(2)?,
        user_id: row.get(3)?,
        homeserver: row.get(4)?,
        storage_name: row.get(5)?,
        data_root: PathBuf::from(row.get::<_, String>(6)?),
        cache_root: PathBuf::from(row.get::<_, String>(7)?),
        downloads_root: row.get::<_, Option<String>>(8)?.map(PathBuf::from),
        removed: row.get(9)?,
    })
}

fn account(connection: &Connection, name: &str) -> Result<Option<StoredAccount>, String> {
    connection.query_row(
        "SELECT id,name,nickname,user_id,homeserver,storage_name,data_root,cache_root,downloads_root,removed FROM accounts WHERE name=?1",
        [name], read_account,
    ).optional().map_err(|_| "Could not read account metadata.".into())
}

fn save_in(connection: &Connection, candidate: &mut StoredAccount) -> Result<(), String> {
    if let Some(existing) = account(connection, &candidate.name)? {
        if !existing.same_identity(candidate) || !existing.same_storage(candidate) {
            return Err(
                "The account identity or storage changed. Choose a new account name.".into()
            );
        }
        candidate.id = existing.id;
        candidate.nickname = existing.nickname;
        connection
            .execute("UPDATE accounts SET removed=?1 WHERE id=?2", params![
                candidate.removed,
                candidate.id
            ])
            .map_err(|_| "Could not restore account metadata.".to_owned())?;
    } else {
        if candidate.id.is_empty() {
            let mut random = [0_u8; 16];
            getrandom::fill(&mut random)
                .map_err(|_| "Could not allocate a stable account ID.".to_owned())?;
            candidate.id = random.iter().map(|byte| format!("{byte:02x}")).collect();
        }
        connection.execute(
            "INSERT INTO accounts(id,name,nickname,user_id,homeserver,storage_name,data_root,cache_root,downloads_root,removed,position)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,(SELECT COALESCE(MAX(position),-1)+1 FROM accounts))",
            params![candidate.id,candidate.name,candidate.nickname,candidate.user_id,candidate.homeserver,
                candidate.storage_name,path_text(&candidate.data_root)?,path_text(&candidate.cache_root)?,
                candidate.downloads_root.as_deref().map(path_text).transpose()?,candidate.removed],
        ).map_err(|_| "Could not insert account metadata; account or storage identity may already exist.".to_owned())?;
    }
    Ok(())
}

fn path_text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| "Account registry paths must be valid UTF-8.".into())
}

fn state(connection: &Connection, key: &str) -> Result<Option<String>, String> {
    connection
        .query_row("SELECT value FROM app_state WHERE key=?1", [key], |row| row.get(0))
        .optional()
        .map_err(|_| "Could not read application state.".into())
}

fn put_state(connection: &Connection, key: &str, value: Option<&str>) -> Result<(), String> {
    if let Some(value) = value {
        connection.execute(
            "INSERT INTO app_state(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key,value],
        ).map_err(|_| "Could not save application state.".to_owned())?;
    } else {
        connection
            .execute("DELETE FROM app_state WHERE key=?1", [key])
            .map_err(|_| "Could not clear application state.".to_owned())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(root: &Path, name: &str) -> StoredAccount {
        StoredAccount {
            id: String::new(),
            name: name.into(),
            nickname: name.into(),
            user_id: format!("@{name}:example.org"),
            homeserver: "https://example.org/".into(),
            storage_name: name.into(),
            data_root: root.join("data"),
            cache_root: root.join("cache"),
            downloads_root: None,
            removed: false,
        }
    }

    #[test]
    fn missing_discovery_creates_nothing_and_unsupported_registry_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("missing/application.sqlite3");
        assert_eq!(AccountRegistry::read(&path).unwrap(), Snapshot::default());
        assert!(!path.parent().unwrap().exists());
        let mut registry = AccountRegistry::open(&path).unwrap();
        registry.save(stored(root.path(), "alice")).unwrap();
        drop(registry);
        let connection = Connection::open(&path).unwrap();
        connection.pragma_update(None, "user_version", 99).unwrap();
        drop(connection);
        let before = fs::read(&path).unwrap();
        assert!(AccountRegistry::read(&path).is_err());
        assert!(AccountRegistry::open(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn stable_identity_paths_and_nickname_survive_remove_restore_and_restart() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("application.sqlite3");
        let mut registry = AccountRegistry::open(&path).unwrap();
        let original = registry.save(stored(root.path(), "alice")).unwrap();
        assert_eq!(original.id.len(), 32);
        registry.rename("alice", "Work").unwrap();
        registry.remove("alice", &original.user_id, &original.homeserver).unwrap();
        let removed = registry.snapshot().unwrap();
        assert!(removed.accounts[0].removed);
        assert!(removed.last_used.is_none());
        let restored = registry.save(stored(root.path(), "alice")).unwrap();
        assert_eq!(restored.id, original.id);
        assert_eq!(restored.nickname, "Work");
        assert_eq!(restored.storage_name, original.storage_name);
        assert_eq!(restored.data_root, original.data_root);
        drop(registry);
        let snapshot = AccountRegistry::read(&path).unwrap();
        assert_eq!(snapshot.accounts, vec![restored]);
        assert_eq!(snapshot.last_used.as_deref(), Some("alice"));
    }

    #[test]
    fn foreign_identity_and_silent_relocation_are_rejected_without_mutating_registry() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("application.sqlite3");
        let mut registry = AccountRegistry::open(&path).unwrap();
        let account = registry.save(stored(root.path(), "alice")).unwrap();
        let before = registry.snapshot().unwrap();
        for candidate in [
            StoredAccount {
                user_id: "@someone:example.org".into(),
                ..account.clone()
            },
            StoredAccount {
                homeserver: "https://elsewhere.example.org/".into(),
                ..account.clone()
            },
            StoredAccount {
                data_root: root.path().join("elsewhere"),
                ..account.clone()
            },
            StoredAccount {
                storage_name: "different".into(),
                ..account.clone()
            },
        ] {
            assert!(registry.save(candidate).is_err());
        }
        assert!(
            registry
                .remove("alice", "@someone:example.org", &account.homeserver)
                .is_err()
        );
        assert_eq!(registry.snapshot().unwrap(), before);
    }

    #[test]
    fn import_is_atomic_idempotent_and_preserves_removals_and_remembered_values() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("application.sqlite3");
        let mut registry = AccountRegistry::open(&path).unwrap();
        let alice = stored(root.path(), "alice");
        let bob = stored(root.path(), "bob");
        let removed = BTreeSet::from(["bob".into()]);
        let values = BTreeMap::from([(
            "global".into(),
            BTreeMap::from([("appearance".into(), "dark".into())]),
        )]);
        registry
            .import_with_state(&[alice.clone(), bob.clone()], Some("alice"), &removed, &values, "")
            .unwrap();
        let snapshot = registry.snapshot().unwrap();
        registry
            .import_with_state(&[alice.clone(), bob.clone()], Some("alice"), &removed, &values, "")
            .unwrap();
        assert_eq!(registry.snapshot().unwrap(), snapshot);
        let foreign = StoredAccount {
            user_id: "@foreign:example.org".into(),
            ..alice.clone()
        };
        assert!(
            registry
                .import(&[stored(root.path(), "new"), foreign], None, &BTreeSet::new())
                .is_err()
        );
        assert_eq!(registry.snapshot().unwrap(), snapshot);
        registry.remove("alice", &alice.user_id, &alice.homeserver).unwrap();
        registry.import(&[alice, bob], Some("alice"), &BTreeSet::new()).unwrap();
        assert!(registry.snapshot().unwrap().accounts.iter().all(|account| account.removed));
        assert!(registry.snapshot().unwrap().last_used.is_none());
        assert_eq!(registry.get_local("global", "appearance").unwrap().as_deref(), Some("dark"));
    }

    #[test]
    fn separate_connections_preserve_concurrent_removals_and_profile_choice() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("application.sqlite3");
        let mut first = AccountRegistry::open(&path).unwrap();
        let alice = first.save(stored(root.path(), "alice")).unwrap();
        let bob = first.save(stored(root.path(), "bob")).unwrap();
        let mut second = AccountRegistry::open(&path).unwrap();
        first.select_profile(Some("quiet")).unwrap();
        second.remove("bob", &bob.user_id, &bob.homeserver).unwrap();
        first.remove("alice", &alice.user_id, &alice.homeserver).unwrap();
        let snapshot = second.snapshot().unwrap();
        assert!(snapshot.accounts.iter().all(|account| account.removed));
        assert_eq!(snapshot.selected_profile.as_deref(), Some("quiet"));
        assert!(snapshot.last_used.is_none());
    }

    #[test]
    fn account_local_state_survives_removal_without_becoming_configuration() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("application.sqlite3");
        let mut registry = AccountRegistry::open(&path).unwrap();
        let account = registry.save(stored(root.path(), "alice")).unwrap();
        registry
            .set_account_value("alice", "last_room", Some("!room:example.org"))
            .unwrap();
        registry
            .set_local(
                "account:alice",
                "users",
                Some("{\"@alex:example.org\":{\"name\":\"Alex\"}}"),
            )
            .unwrap();
        registry.remove("alice", &account.user_id, &account.homeserver).unwrap();
        assert_eq!(
            registry.account_value("alice", "last_room").unwrap().as_deref(),
            Some("!room:example.org")
        );
        registry.save(account).unwrap();
        assert_eq!(
            registry.account_value("alice", "last_room").unwrap().as_deref(),
            Some("!room:example.org")
        );
    }

    #[cfg(unix)]
    #[test]
    fn new_registry_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private/application.sqlite3");
        AccountRegistry::open(&path).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(
            fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
}

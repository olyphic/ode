// Licensed under the Apache License, Version 2.0.
//! Ode's pinned-schema, offline conversion seam. No SDK constructor touches the source.
mod events_media;
mod state;

use std::fs::{self, OpenOptions};
use std::path::Path;

use matrix_sdk_store_encryption::StoreCipher;
use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params_from_iter};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheStoreKind {
    State,
    Events,
    Media,
}
impl CacheStoreKind {
    pub fn file_name(self) -> &'static str {
        match self {
            Self::State => "matrix-sdk-state.sqlite3",
            Self::Events => "matrix-sdk-event-cache.sqlite3",
            Self::Media => "matrix-sdk-media.sqlite3",
        }
    }
    fn plan(self) -> &'static StorePlan {
        match self {
            Self::State => state::plan(),
            Self::Events => events_media::event_plan(),
            Self::Media => events_media::media_plan(),
        }
    }
}
#[derive(Clone, Copy)]
pub(super) enum Column {
    Keep,
    Hash(&'static str),
    NullableHash(&'static str),
    Encrypt,
    NullableEncrypt,
}
pub(super) struct Table {
    pub name: &'static str,
    pub create_sql: &'static str,
    pub columns: &'static [(&'static str, Column)],
    pub rowid: bool,
}
pub(super) struct StorePlan {
    pub version: u8,
    pub tables: &'static [Table],
    pub indices: &'static [&'static str],
    pub allowed_kv: &'static [&'static str],
}
type Result<T> = std::result::Result<T, String>;
const FORMAT: &str = "ode_cache_format";
const MAX_RECORD: usize = 512 * 1024 * 1024;
fn failure() -> String {
    "Could not safely convert or unlock this account's local caches; existing data was preserved."
        .into()
}
fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
fn regular(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path).map_err(|_| failure())?;
    if !m.is_file() || m.file_type().is_symlink() {
        return Err(failure());
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let side = path.with_file_name(format!(
            "{}{}",
            path.file_name().ok_or_else(failure)?.to_string_lossy(),
            suffix
        ));
        match fs::symlink_metadata(side) {
            Ok(m) if !m.is_file() || m.file_type().is_symlink() => return Err(failure()),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failure()),
            _ => {},
        }
    }
    Ok(())
}
fn read(path: &Path) -> Result<Connection> {
    regular(path)?;
    let c = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| failure())?;
    c.busy_timeout(std::time::Duration::from_secs(2)).map_err(|_| failure())?;
    Ok(c)
}
fn blob(c: &Connection, key: &str) -> Result<Option<Vec<u8>>> {
    c.query_row("SELECT value FROM kv WHERE key=?", [key], |r| r.get(0))
        .optional()
        .map_err(|_| failure())
}
fn table_signature(
    c: &Connection,
    name: &str,
) -> Result<Vec<(String, String, bool, Option<String>, i64, i64)>> {
    c.prepare(&format!("PRAGMA table_xinfo({})", quote(name)))
        .map_err(|_| failure())?
        .query_map([], |r| {
            Ok((
                r.get(1)?,
                r.get::<_, String>(2)?.to_uppercase(),
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .map_err(|_| failure())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| failure())
}
fn index_signature(
    c: &Connection,
    name: &str,
) -> Result<Vec<(String, bool, String, bool, Vec<Option<String>>)>> {
    let list = c
        .prepare(&format!("PRAGMA index_list({})", quote(name)))
        .map_err(|_| failure())?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })
        .map_err(|_| failure())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| failure())?;
    let mut out = Vec::new();
    for (n, u, o, p) in list {
        let cols = c
            .prepare(&format!("PRAGMA index_info({})", quote(&n)))
            .map_err(|_| failure())?
            .query_map([], |r| r.get::<_, Option<String>>(2))
            .map_err(|_| failure())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| failure())?;
        out.push((n, u, o, p, cols));
    }
    out.sort();
    Ok(out)
}
fn foreign_keys(
    c: &Connection,
    name: &str,
) -> Result<Vec<(i64, i64, String, String, String, String, String, String)>> {
    c.prepare(&format!("PRAGMA foreign_key_list({})", quote(name)))
        .map_err(|_| failure())?
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })
        .map_err(|_| failure())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| failure())
}
fn integrity(c: &Connection) -> Result<()> {
    let check: String = c
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(|_| failure())?;
    if check != "ok" {
        return Err(failure());
    }
    if c.prepare("PRAGMA foreign_key_check")
        .map_err(|_| failure())?
        .query([])
        .map_err(|_| failure())?
        .next()
        .map_err(|_| failure())?
        .is_some()
    {
        return Err(failure());
    }
    Ok(())
}
fn schema(c: &Connection, plan: &StorePlan) -> Result<()> {
    let canonical = Connection::open_in_memory().map_err(|_| failure())?;
    for t in plan.tables {
        canonical.execute_batch(t.create_sql).map_err(|_| failure())?;
    }
    for sql in plan.indices {
        canonical.execute_batch(sql).map_err(|_| failure())?;
    }
    for t in plan.tables {
        if table_signature(c, t.name)? != table_signature(&canonical, t.name)? ||
            index_signature(c, t.name)? != index_signature(&canonical, t.name)? ||
            foreign_keys(c, t.name)? != foreign_keys(&canonical, t.name)?
        {
            return Err(failure());
        }
    }
    let mut tables = c
        .prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT GLOB 'sqlite_*'")
        .map_err(|_| failure())?
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|_| failure())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| failure())?;
    tables.sort();
    let mut expected: Vec<_> = plan.tables.iter().map(|t| t.name.to_owned()).collect();
    expected.sort();
    if tables != expected {
        return Err(failure());
    }
    let triggers: i64 = c
        .query_row("SELECT count(*) FROM sqlite_schema WHERE type IN ('trigger','view')", [], |r| {
            r.get(0)
        })
        .map_err(|_| failure())?;
    if triggers != 0 {
        return Err(failure());
    }
    for table in plan.tables {
        let mut cols = c
            .prepare(&format!("PRAGMA table_xinfo({})", quote(table.name)))
            .map_err(|_| failure())?
            .query_map([], |r| r.get::<_, String>(1))
            .map_err(|_| failure())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| failure())?;
        cols.sort();
        let mut expected: Vec<_> = table.columns.iter().map(|(n, _)| n.to_string()).collect();
        expected.sort();
        if cols != expected {
            return Err(failure());
        }
        let without: bool = c
            .query_row(
                "SELECT wr FROM pragma_table_list WHERE schema='main' AND name=?",
                [table.name],
                |r| r.get(0),
            )
            .map_err(|_| failure())?;
        if without == table.rowid {
            return Err(failure());
        }
    }
    if blob(c, "version")?.as_deref() != Some(&[plan.version]) {
        return Err(failure());
    }
    Ok(())
}
fn transform(v: Value, action: Column, cipher: &StoreCipher) -> Result<Value> {
    use Column::*;
    if matches!(action, Keep) {
        return Ok(v);
    }
    if matches!(v, Value::Null) {
        return if matches!(action, NullableHash(_) | NullableEncrypt) {
            Ok(v)
        } else {
            Err(failure())
        };
    }
    let bytes = match v {
        Value::Blob(v) => v,
        Value::Text(v) => v.into_bytes(),
        _ => return Err(failure()),
    };
    if bytes.len() > MAX_RECORD {
        return Err(failure());
    }
    Ok(Value::Blob(match action {
        Hash(scope) | NullableHash(scope) => cipher.hash_key(scope, &bytes).to_vec(),
        Encrypt | NullableEncrypt => {
            rmp_serde::to_vec_named(&cipher.encrypt_value_data(bytes).map_err(|_| failure())?)
                .map_err(|_| failure())?
        },
        Keep => unreachable!(),
    }))
}
/// Read-only validation before any SDK constructor or schema migration. Unknown formats fail closed.
pub fn validate_encrypted_cache(kind: CacheStoreKind, path: &Path, key: &[u8; 32]) -> Result<()> {
    let c = read(path)?;
    schema(&c, kind.plan())?;
    integrity(&c)?;
    if blob(&c, FORMAT)?.as_deref() != Some(&[1]) {
        return Err(failure());
    }
    let metadata = c
        .prepare("SELECT key FROM kv")
        .map_err(|_| failure())?
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|_| failure())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| failure())?;
    if metadata
        .iter()
        .any(|n| n != "cipher" && n != FORMAT && !kind.plan().allowed_kv.contains(&n.as_str()))
    {
        return Err(failure());
    }
    let cipher = StoreCipher::import_with_key(key, &blob(&c, "cipher")?.ok_or_else(failure)?)
        .map_err(|_| failure())?;
    // Authenticate encoded records before SDK constructors can write. One row at a time; no cache-size allocation.
    for table in kind.plan().tables {
        for (name, action) in table.columns {
            if matches!(action, Column::Encrypt | Column::NullableEncrypt) {
                let mut q = c
                    .prepare(&format!("SELECT {} FROM {}", quote(name), quote(table.name)))
                    .map_err(|_| failure())?;
                let mut rows = q.query([]).map_err(|_| failure())?;
                while let Some(row) = rows.next().map_err(|_| failure())? {
                    let v: Option<Vec<u8>> = row.get(0).map_err(|_| failure())?;
                    if let Some(v) = v {
                        if v.len() > MAX_RECORD + 1024 {
                            return Err(failure());
                        }
                        let encoded = rmp_serde::from_slice(&v).map_err(|_| failure())?;
                        let _plain = zeroize::Zeroizing::new(
                            cipher.decrypt_value_data(encoded).map_err(|_| failure())?,
                        );
                    } else if !matches!(action, Column::NullableEncrypt) {
                        return Err(failure());
                    }
                }
            }
        }
    }
    Ok(())
}
/// Create a fresh encrypted pinned-schema destination, optionally converting a closed plaintext store.
/// The source is read-only, including WAL-visible records. Caller owns the profile lock/publication.
pub fn create_encrypted_cache(
    kind: CacheStoreKind,
    source: Option<&Path>,
    destination: &Path,
    key: &[u8; 32],
) -> Result<()> {
    let plan = kind.plan();
    let source = source.map(read).transpose()?;
    if let Some(c) = &source {
        c.execute_batch("BEGIN").map_err(|_| failure())?;
        schema(c, plan)?;
        if blob(c, "cipher")?.is_some() || blob(c, FORMAT)?.is_some() {
            return Err(failure());
        }
        let names = c
            .prepare("SELECT key FROM kv")
            .map_err(|_| failure())?
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|_| failure())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| failure())?;
        if names.iter().any(|s| !plan.allowed_kv.contains(&s.as_str())) {
            return Err(failure());
        }
        integrity(c)?;
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let reserved = opts.open(destination).map_err(|_| failure())?;
    reserved.sync_all().map_err(|_| failure())?;
    let mut dest = Connection::open_with_flags(
        destination,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| failure())?;
    // The new database and its journals receive ciphertext only, never copied plaintext pages.
    dest.execute_batch(
        "PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;",
    )
    .map_err(|_| failure())?;
    let cipher = StoreCipher::new().map_err(|_| failure())?;
    let tx = dest.transaction().map_err(|_| failure())?;
    for table in plan.tables {
        tx.execute_batch(table.create_sql).map_err(|_| failure())?;
    }
    if let Some(src) = &source {
        for table in plan.tables {
            let mut names: Vec<String> = table.columns.iter().map(|(n, _)| quote(n)).collect();
            if table.rowid {
                names.insert(0, "rowid".into());
            }
            let cols = names.join(",");
            let marks = vec!["?"; names.len()].join(",");
            let select = format!(
                "SELECT {cols} FROM {}{}",
                quote(table.name),
                if table.rowid { " ORDER BY rowid" } else { "" }
            );
            let insert = format!("INSERT INTO {} ({cols}) VALUES ({marks})", quote(table.name));
            let mut query = src.prepare(&select).map_err(|_| failure())?;
            let mut rows = query.query([]).map_err(|_| failure())?;
            let mut write = tx.prepare(&insert).map_err(|_| failure())?;
            while let Some(row) = rows.next().map_err(|_| failure())? {
                let mut values = Vec::with_capacity(names.len());
                if table.rowid {
                    values.push(row.get::<_, Value>(0).map_err(|_| failure())?);
                }
                for (i, (_, action)) in table.columns.iter().enumerate() {
                    values.push(transform(
                        row.get(i + usize::from(table.rowid)).map_err(|_| failure())?,
                        *action,
                        &cipher,
                    )?);
                }
                write.execute(params_from_iter(values)).map_err(|_| failure())?;
            }
        }
    } else {
        tx.execute("INSERT INTO kv (key,value) VALUES ('version',?)", [vec![plan.version]])
            .map_err(|_| failure())?;
    }
    for sql in plan.indices {
        tx.execute_batch(sql).map_err(|_| failure())?;
    }
    tx.execute("INSERT INTO kv (key,value) VALUES ('cipher',?)", [cipher
        .export_with_key(key)
        .map_err(|_| failure())?])
        .map_err(|_| failure())?;
    tx.execute("INSERT INTO kv (key,value) VALUES (?,?)", (FORMAT, vec![1u8]))
        .map_err(|_| failure())?;
    tx.commit().map_err(|_| failure())?;
    integrity(&dest)?;
    dest.close().map_err(|_| failure())?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(destination)
        .and_then(|f| f.sync_all())
        .map_err(|_| failure())?;
    validate_encrypted_cache(kind, destination, key)
}

#[cfg(test)]
mod tests;

/// Missing-key probing never initializes a cache or interprets malformed cipher bytes as absence.
pub fn has_encrypted_cache(_kind: CacheStoreKind, path: &Path) -> Result<bool> {
    let c = read(path)?;
    Ok(blob(&c, "cipher")?.is_some() || blob(&c, FORMAT)?.is_some())
}

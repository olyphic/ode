//! A single authenticated publication point for state and media roots on different filesystems.
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use matrix_sdk_sqlite::{CacheStoreKind, create_encrypted_cache, validate_encrypted_cache};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::StorePaths;
const MANIFEST: &str = "ode-cache-manifest.json";
const STAGING: &str = "ode-cache-preparation.json";
const LIMIT: u64 = 64 * 1024;
const KINDS: [CacheStoreKind; 3] = [
    CacheStoreKind::State,
    CacheStoreKind::Events,
    CacheStoreKind::Media,
];
type Result<T> = std::result::Result<T, String>;
fn failure() -> String {
    "Could not safely prepare this account's encrypted caches. Existing history and queued work were preserved.".into()
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut n = [0; N];
    getrandom::fill(&mut n).map_err(|_| failure())?;
    Ok(n)
}
fn derive(key: &[u8; 32], label: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0; 32]);
    Hkdf::<Sha256>::new(Some(b"ode/cache-records/v1"), key)
        .expand(label, out.as_mut())
        .expect("fixed key size");
    out
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    generation: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    legacy: Vec<Legacy>,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Legacy {
    kind: u8,
    suffix: String,
    size: u64,
    digest: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u8,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}
pub(super) struct Prepared {
    pub data: PathBuf,
    pub cache: PathBuf,
    pub state_key: Zeroizing<[u8; 32]>,
    pub event_key: Zeroizing<[u8; 32]>,
    pub media_key: Zeroizing<[u8; 32]>,
    _locks: Vec<File>,
}
fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && !m.file_type().is_symlink() => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err(failure()),
    }
}
fn directory(path: &Path) -> Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(m) if !m.is_dir() || m.file_type().is_symlink() => return Err(failure()),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failure()),
        _ => {},
    }
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(path).map_err(|_| failure())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|_| failure())?;
    }
    path.canonicalize().map_err(|_| failure())
}
fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(path).and_then(|f| f.sync_all()).map_err(|_| failure())?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}
fn read(path: &Path) -> Result<Vec<u8>> {
    if !exists(path)? {
        return Err(failure());
    }
    let f = File::open(path).map_err(|_| failure())?;
    if f.metadata().map_err(|_| failure())?.len() > LIMIT {
        return Err(failure());
    }
    let mut v = Vec::new();
    f.take(LIMIT + 1).read_to_end(&mut v).map_err(|_| failure())?;
    if v.len() as u64 > LIMIT {
        return Err(failure());
    }
    Ok(v)
}
fn aad(settings: &StorePaths) -> Result<Vec<u8>> {
    serde_json::to_vec(&("ode-cache-generation-v1", settings.user_id.as_str()))
        .map_err(|_| failure())
}
fn encode(value: &Manifest, key: &[u8; 32], aad: &[u8]) -> Result<Vec<u8>> {
    let plain = Zeroizing::new(serde_json::to_vec(value).map_err(|_| failure())?);
    let nonce = random::<24>()?;
    let n = XNonce::try_from(nonce.as_slice()).map_err(|_| failure())?;
    let sealed = XChaCha20Poly1305::new(key.into())
        .encrypt(&n, Payload { msg: plain.as_slice(), aad })
        .map_err(|_| failure())?;
    serde_json::to_vec(&Envelope {
        version: 1,
        nonce: nonce.to_vec(),
        ciphertext: sealed,
    })
    .map_err(|_| failure())
}
fn decode(path: &Path, key: &[u8; 32], aad: &[u8]) -> Result<Manifest> {
    let e: Envelope = serde_json::from_slice(&read(path)?).map_err(|_| failure())?;
    if e.version != 1 || e.nonce.len() != 24 {
        return Err(failure());
    }
    let n = XNonce::try_from(e.nonce.as_slice()).map_err(|_| failure())?;
    let plain = Zeroizing::new(
        XChaCha20Poly1305::new(key.into())
            .decrypt(&n, Payload { msg: &e.ciphertext, aad })
            .map_err(|_| failure())?,
    );
    let m: Manifest = serde_json::from_slice(plain.as_slice()).map_err(|_| failure())?;
    if m.version != 1 ||
        m.generation.len() != 45 ||
        !m.generation.starts_with("ode-cache-v1-") ||
        !m.generation[13..].bytes().all(|b| b.is_ascii_hexdigit()) ||
        m.legacy.len() > 12
    {
        return Err(failure());
    }
    for l in &m.legacy {
        if l.kind > 2 ||
            !["", "-wal", "-shm", "-journal"].contains(&l.suffix.as_str()) ||
            l.digest.len() != 64
        {
            return Err(failure());
        }
    }
    Ok(m)
}
fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or_else(failure)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|_| failure())?;
    temp.write_all(bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|_| failure())?;
    temp.persist_noclobber(path).map_err(|_| failure())?;
    sync_dir(parent)
}
fn fingerprint(path: &Path) -> Result<(u64, String)> {
    if !exists(path)? {
        return Err(failure());
    }
    let mut f = File::open(path).map_err(|_| failure())?;
    let mut digest = Sha256::new();
    let mut count = 0u64;
    let mut buf = Zeroizing::new([0u8; 65536]);
    loop {
        let n = f.read(buf.as_mut()).map_err(|_| failure())?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
        count += n as u64;
    }
    Ok((count, hex(&digest.finalize())))
}
fn original(data: &Path, cache: &Path, kind: CacheStoreKind, suffix: &str) -> PathBuf {
    if kind == CacheStoreKind::State {
        data
    } else {
        cache
    }
    .join(format!("{}{}", kind.file_name(), suffix))
}
fn snapshot(data: &Path, cache: &Path, require_main: bool) -> Result<Vec<Legacy>> {
    let mut out = Vec::new();
    for (i, kind) in KINDS.iter().enumerate() {
        let main = exists(&original(data, cache, *kind, ""))?;
        for suffix in ["", "-wal", "-journal"] {
            let path = original(data, cache, *kind, suffix);
            if exists(&path)? {
                if !main && require_main {
                    return Err(failure());
                }
                let (size, digest) = fingerprint(&path)?;
                out.push(Legacy { kind: i as u8, suffix: suffix.into(), size, digest });
            }
        }
    }
    Ok(out)
}
fn cleanup(m: &Manifest, data: &Path, cache: &Path, settings: &StorePaths) -> Result<()> {
    // Validate the entire legacy set before deleting any file. Missing means prior cleanup succeeded.
    let actual = snapshot(data, cache, false)?;
    if actual.iter().any(|a| !m.legacy.iter().any(|l| a == l)) {
        return Err(failure());
    }
    for l in &m.legacy {
        let path = original(data, cache, KINDS[l.kind as usize], &l.suffix);
        if exists(&path)? && fingerprint(&path)? != (l.size, l.digest.clone()) {
            return Err(failure());
        }
    }
    let mut deletion: Vec<_> = m.legacy.iter().collect();
    deletion.sort_by_key(|l| l.suffix.is_empty());
    for l in deletion {
        let p = original(data, cache, KINDS[l.kind as usize], &l.suffix);
        if exists(&p)? {
            fs::remove_file(p).map_err(|_| failure())?;
            checkpoint(settings, "after_cleanup_file")?;
        }
    }
    // SHM contains SQLite reader marks, not durable content. Never fingerprint it as converted data.
    for kind in KINDS {
        let shm = original(data, cache, kind, "-shm");
        if exists(&shm)? {
            if !m.legacy.iter().any(|l| KINDS[l.kind as usize] == kind) {
                return Err(failure());
            }
            fs::remove_file(shm).map_err(|_| failure())?;
        }
    }
    sync_dir(data)?;
    sync_dir(cache)
}
fn remove_preparation(m: &Manifest, data: &Path, cache: &Path) -> Result<()> {
    // Only authenticated preparation directories, strict known filenames and no recursive removal.
    for root in if data == cache {
        vec![data]
    } else {
        vec![data, cache]
    } {
        let dir = root.join(&m.generation);
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(v) if v.is_dir() && !v.file_type().is_symlink() => {},
            _ => return Err(failure()),
        }
        let allowed: Vec<String> = KINDS
            .iter()
            .flat_map(|k| {
                ["", "-wal", "-shm", "-journal"]
                    .into_iter()
                    .map(move |s| format!("{}{}", k.file_name(), s))
            })
            .collect();
        let entries = fs::read_dir(&dir)
            .map_err(|_| failure())?
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|_| failure())?;
        if entries.len() > 12 {
            return Err(failure());
        }
        for e in &entries {
            if !allowed.contains(&e.file_name().to_string_lossy().into_owned()) ||
                !e.file_type().map_err(|_| failure())?.is_file()
            {
                return Err(failure());
            }
        }
        for e in entries {
            fs::remove_file(e.path()).map_err(|_| failure())?;
        }
        fs::remove_dir(dir).map_err(|_| failure())?;
    }
    Ok(())
}
fn source_changed() -> String {
    "Local cache files changed during secure conversion; existing data was preserved. Try again after account requests finish.".into()
}
pub(super) fn prepare(settings: &StorePaths, key: &[u8; 32]) -> Result<Prepared> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match prepare_once(settings, key) {
            Err(e) if e == source_changed() && std::time::Instant::now() < until => {
                std::thread::sleep(std::time::Duration::from_millis(25))
            },
            result => return result,
        }
    }
}
fn prepare_once(settings: &StorePaths, key: &[u8; 32]) -> Result<Prepared> {
    let data = directory(&settings.sqlite_dir)?;
    let cache = directory(&settings.sqlite_cache_dir)?;
    let mut roots = vec![data.clone(), cache.clone()];
    roots.sort();
    roots.dedup();
    let mut locks = Vec::new();
    for root in roots {
        let lock_path = root.join(".ode-cache-conversion.lock");
        let mut opt = OpenOptions::new();
        opt.read(true).write(true).create(true).truncate(false);
        if fs::symlink_metadata(&lock_path)
            .is_ok_and(|m| !m.is_file() || m.file_type().is_symlink())
        {
            return Err(failure());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opt.mode(0o600);
        }
        let lock = opt.open(lock_path).map_err(|_| failure())?;
        lock.try_lock()
            .map_err(|_| "This account's caches are already being opened.".to_owned())?;
        locks.push(lock);
    }
    let state_key = derive(key, b"state");
    let event_key = derive(key, b"events");
    let media_key = derive(key, b"media");
    let manifest_key = derive(key, b"manifest");
    let binding = aad(settings)?;
    let path = data.join(MANIFEST);
    let staging = data.join(STAGING);
    let mut m = if exists(&path)? {
        let m = decode(&path, &manifest_key, &binding)?;
        check_generations(&data, &cache, Some(&m.generation))?;
        m
    } else {
        if exists(&staging)? {
            let pending = decode(&staging, &manifest_key, &binding)?;
            check_generations(&data, &cache, Some(&pending.generation))?;
            remove_preparation(&pending, &data, &cache)?;
            fs::remove_file(&staging).map_err(|_| failure())?;
            sync_dir(&data)?;
        }
        check_generations(&data, &cache, None)?;
        let before = snapshot(&data, &cache, true)?;
        checkpoint(settings, "before_conversion")?;
        let generation = format!("ode-cache-v1-{}", hex(&random::<16>()?));
        let mut m = Manifest { version: 1, generation, legacy: Vec::new() };
        atomic(&staging, &encode(&m, &manifest_key, &binding)?)?;
        let dest_data = directory(&data.join(&m.generation))?;
        let dest_cache = directory(&cache.join(&m.generation))?;
        for (kind, derived) in [
            (CacheStoreKind::State, &state_key),
            (CacheStoreKind::Events, &event_key),
            (CacheStoreKind::Media, &media_key),
        ] {
            let source = original(&data, &cache, kind, "");
            let source = exists(&source)?.then_some(source);
            let destination = if kind == CacheStoreKind::State {
                &dest_data
            } else {
                &dest_cache
            }
            .join(kind.file_name());
            create_encrypted_cache(kind, source.as_deref(), &destination, derived)?;
        }
        sync_dir(&dest_data)?;
        sync_dir(&dest_cache)?;
        sync_dir(&data)?;
        sync_dir(&cache)?;
        staging_open(&dest_data, &dest_cache, &state_key, &event_key, &media_key)?;
        checkpoint(settings, "before_publication")?;
        if snapshot(&data, &cache, true)? != before {
            return Err(source_changed());
        }
        sync_generation(&dest_data)?;
        sync_generation(&dest_cache)?;
        m.legacy = before;
        atomic(&path, &encode(&m, &manifest_key, &binding)?)?;
        m
    };
    let dest_data = data.join(&m.generation);
    let dest_cache = cache.join(&m.generation);
    for (kind, derived) in [
        (CacheStoreKind::State, &state_key),
        (CacheStoreKind::Events, &event_key),
        (CacheStoreKind::Media, &media_key),
    ] {
        let root = if kind == CacheStoreKind::State {
            &dest_data
        } else {
            &dest_cache
        };
        let meta = fs::symlink_metadata(root).map_err(|_| failure())?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(failure());
        }
        validate_encrypted_cache(kind, &root.join(kind.file_name()), derived)?;
    }
    checkpoint(settings, "after_publication")?;
    cleanup(&m, &data, &cache, settings)?;
    if !m.legacy.is_empty() {
        m.legacy.clear();
        let bytes = encode(&m, &manifest_key, &binding)?;
        let mut temp = tempfile::NamedTempFile::new_in(&data).map_err(|_| failure())?;
        temp.write_all(&bytes)
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|_| failure())?;
        temp.persist(&path).map_err(|_| failure())?;
        sync_dir(&data)?;
    }
    if exists(&staging)? {
        if decode(&staging, &manifest_key, &binding)?.generation != m.generation {
            return Err(failure());
        }
        fs::remove_file(&staging).map_err(|_| failure())?;
        sync_dir(&data)?;
    }
    Ok(Prepared {
        data: dest_data,
        cache: dest_cache,
        state_key,
        event_key,
        media_key,
        _locks: locks,
    })
}

fn check_generations(data: &Path, cache: &Path, expected: Option<&str>) -> Result<()> {
    for root in [data, cache] {
        for (count, e) in fs::read_dir(root).map_err(|_| failure())?.enumerate() {
            if count > 256 {
                return Err(failure());
            }
            let e = e.map_err(|_| failure())?;
            let n = e.file_name();
            let n = n.to_string_lossy();
            if n.starts_with("ode-cache-v1-") && Some(n.as_ref()) != expected {
                return Err(failure());
            }
        }
    }
    Ok(())
}
fn staging_open(
    data: &Path,
    cache: &Path,
    state_key: &[u8; 32],
    event_key: &[u8; 32],
    media_key: &[u8; 32],
) -> Result<()> {
    use matrix_sdk::store::StateStore;
    tokio::runtime::Handle::try_current()
        .map_err(|_| failure())?
        .block_on(async {
            let state = matrix_sdk_sqlite::SqliteStateStore::open_with_key(data, Some(state_key))
                .await
                .map_err(|_| failure())?;
            let events =
                matrix_sdk_sqlite::SqliteEventCacheStore::open_with_key(cache, Some(event_key))
                    .await
                    .map_err(|_| failure())?;
            let media = matrix_sdk_sqlite::SqliteMediaStore::open_with_key(cache, Some(media_key))
                .await
                .map_err(|_| failure())?;
            state.close().await.map_err(|_| failure())?;
            events.close().await.map_err(|_| failure())?;
            media.close().await.map_err(|_| failure())?;
            Ok(())
        })
}
pub(super) fn opening_checkpoint(_settings: &StorePaths, stage: &str) -> Result<()> {
    checkpoint(_settings, stage)
}
fn checkpoint(_settings: &StorePaths, _stage: &str) -> Result<()> {
    #[cfg(test)]
    {
        tests::checkpoint(_settings, _stage)
    }
    #[cfg(not(test))]
    {
        Ok(())
    }
}
#[cfg(test)]
mod tests;

fn sync_generation(root: &Path) -> Result<()> {
    for e in fs::read_dir(root).map_err(|_| failure())? {
        let e = e.map_err(|_| failure())?;
        if !exists(&e.path())? {
            return Err(failure());
        }
        OpenOptions::new()
            .read(true)
            .write(true)
            .open(e.path())
            .and_then(|f| f.sync_all())
            .map_err(|_| failure())?;
    }
    sync_dir(root)
}
/// Read-only missing-vault guard, including cache-only survivors and malformed protection markers.
pub(super) fn protected_root(root: &Path) -> Result<bool> {
    match fs::symlink_metadata(root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {},
        _ => return Err(failure()),
    }
    for (count, e) in fs::read_dir(root).map_err(|_| failure())?.enumerate() {
        if count > 256 {
            return Err(failure());
        }
        let e = e.map_err(|_| failure())?;
        let n = e.file_name();
        let n = n.to_string_lossy();
        if n == MANIFEST || n == STAGING || n.starts_with("ode-cache-v1-") {
            return Ok(true);
        }
    }
    for kind in KINDS {
        let p = root.join(kind.file_name());
        if exists(&p)? && matrix_sdk_sqlite::has_encrypted_cache(kind, &p)? {
            return Ok(true);
        }
    }
    Ok(false)
}

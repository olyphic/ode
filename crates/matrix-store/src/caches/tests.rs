use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use matrix_sdk::ruma::user_id;
use matrix_sdk::store::{StateStore, StateStoreDataKey, StateStoreDataValue};
use matrix_sdk_sqlite::SqliteStateStore;

use super::*;
type Hook = Arc<dyn Fn(&str) -> Result<()> + Send + Sync>;
fn hooks() -> &'static Mutex<HashMap<PathBuf, Hook>> {
    static H: OnceLock<Mutex<HashMap<PathBuf, Hook>>> = OnceLock::new();
    H.get_or_init(Default::default)
}
pub(super) fn checkpoint(settings: &StorePaths, stage: &str) -> Result<()> {
    let hook = hooks().lock().unwrap().get(&settings.sqlite_dir).cloned();
    hook.map_or(Ok(()), |h| h(stage))
}
struct Fixture {
    _dir: tempfile::TempDir,
    paths: StorePaths,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = StorePaths {
            user_id: user_id!("@cache:example.org").to_owned(),
            sqlite_dir: dir.path().join("data"),
            sqlite_cache_dir: dir.path().join("cache"),
        };
        Self { _dir: dir, paths }
    }
    async fn legacy(&self) {
        let s = SqliteStateStore::open(&self.paths.sqlite_dir, None).await.unwrap();
        s.set_kv_data(
            StateStoreDataKey::SyncToken,
            StateStoreDataValue::SyncToken("legacy-secret-sync-canary".into()),
        )
        .await
        .unwrap();
        s.set_custom_value(b"private-custom", b"legacy-custom-content".to_vec())
            .await
            .unwrap();
        s.close().await.unwrap();
    }
    async fn prepare(&self) -> Result<Prepared> {
        let p = self.paths.clone();
        tokio::task::spawn_blocking(move || super::prepare(&p, &[19; 32]))
            .await
            .unwrap()
    }
    fn hook(&self, h: Hook) {
        hooks().lock().unwrap().insert(self.paths.sqlite_dir.clone(), h);
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        hooks().lock().unwrap().remove(&self.paths.sqlite_dir);
    }
}
#[tokio::test]
async fn legacy_conversion_preserves_data_and_reopens_without_plaintext() {
    let f = Fixture::new();
    f.legacy().await;
    let p = f.prepare().await.unwrap();
    let generation = p.data.clone();
    assert!(!f.paths.sqlite_dir.join(CacheStoreKind::State.file_name()).exists());
    let s = SqliteStateStore::open_with_key(&p.data, Some(p.state_key.as_ref()))
        .await
        .unwrap();
    assert_eq!(
        s.get_custom_value(b"private-custom").await.unwrap().unwrap(),
        b"legacy-custom-content"
    );
    assert!(
        matches!(s.get_kv_data(StateStoreDataKey::SyncToken).await.unwrap(),Some(StateStoreDataValue::SyncToken(v)) if v=="legacy-secret-sync-canary")
    );
    s.close().await.unwrap();
    drop(s);
    drop(p);
    assert_eq!(f.prepare().await.unwrap().data, generation);
    for path in [
        generation.join(CacheStoreKind::State.file_name()),
        f.paths.sqlite_dir.join(MANIFEST),
    ] {
        let b = fs::read(path).unwrap();
        assert!(!b.windows(14).any(|v| v == b"legacy-custom-"));
    }
}
#[tokio::test]
async fn interruption_before_publication_retains_legacy_and_retry_rebuilds_owned_stage() {
    let f = Fixture::new();
    f.legacy().await;
    f.hook(Arc::new(|s| {
        if s == "before_publication" {
            Err(failure())
        } else {
            Ok(())
        }
    }));
    assert!(f.prepare().await.is_err());
    assert!(!f.paths.sqlite_dir.join(MANIFEST).exists());
    assert!(f.paths.sqlite_dir.join(CacheStoreKind::State.file_name()).is_file());
    hooks().lock().unwrap().remove(&f.paths.sqlite_dir);
    assert!(f.prepare().await.is_ok());
}
#[tokio::test]
async fn interruption_after_publication_resumes_the_same_generation_and_cleanup() {
    let f = Fixture::new();
    f.legacy().await;
    f.hook(Arc::new(|s| {
        if s == "after_publication" {
            Err(failure())
        } else {
            Ok(())
        }
    }));
    assert!(f.prepare().await.is_err());
    let before = fs::read(f.paths.sqlite_dir.join(MANIFEST)).unwrap();
    assert!(f.paths.sqlite_dir.join(CacheStoreKind::State.file_name()).exists());
    hooks().lock().unwrap().remove(&f.paths.sqlite_dir);
    assert!(f.prepare().await.is_ok());
    let data = f.paths.sqlite_dir.canonicalize().unwrap();
    let binding = aad(&f.paths).unwrap();
    let key = derive(&[19; 32], b"manifest");
    assert!(decode(&data.join(MANIFEST), &key, &binding).unwrap().legacy.is_empty());
    assert_ne!(fs::read(f.paths.sqlite_dir.join(MANIFEST)).unwrap(), before);
    assert!(!f.paths.sqlite_dir.join(CacheStoreKind::State.file_name()).exists());
}
#[tokio::test]
async fn missing_manifest_wrong_key_and_foreign_roots_never_initialize_over_encrypted_data() {
    let f = Fixture::new();
    let p = f.prepare().await.unwrap();
    let generation = p.data.clone();
    drop(p);
    let paths = f.paths.clone();
    assert!(
        tokio::task::spawn_blocking(move || super::prepare(&paths, &[20; 32]))
            .await
            .unwrap()
            .is_err()
    );
    let manifest = fs::read(f.paths.sqlite_dir.join(MANIFEST)).unwrap();
    fs::remove_file(f.paths.sqlite_dir.join(MANIFEST)).unwrap();
    assert!(f.prepare().await.is_err());
    assert!(generation.is_dir());
    fs::write(f.paths.sqlite_dir.join(MANIFEST), manifest).unwrap();
    let other = Fixture::new();
    let mut paths = other.paths.clone();
    paths.sqlite_cache_dir = f.paths.sqlite_cache_dir.clone();
    assert!(
        tokio::task::spawn_blocking(move || super::prepare(&paths, &[19; 32]))
            .await
            .unwrap()
            .is_err()
    );
}
#[tokio::test]
async fn an_unlisted_plaintext_database_after_cutover_is_not_ignored_or_deleted() {
    let f = Fixture::new();
    drop(f.prepare().await.unwrap());
    let s = SqliteStateStore::open(&f.paths.sqlite_dir, None).await.unwrap();
    s.close().await.unwrap();
    drop(s);
    assert!(f.prepare().await.is_err());
    assert!(f.paths.sqlite_dir.join(CacheStoreKind::State.file_name()).exists());
}
#[tokio::test]
async fn a_source_change_during_preparation_aborts_before_any_publication() {
    let f = Fixture::new();
    f.legacy().await;
    let source = f.paths.sqlite_dir.join(CacheStoreKind::State.file_name());
    let before = fs::read(&source).unwrap();
    f.hook(Arc::new(move |s| {
        if s == "before_publication" {
            let mut file = OpenOptions::new().append(true).open(&source).unwrap();
            file.write_all(b"new-durable-source-write").unwrap();
            file.sync_all().unwrap();
        }
        Ok(())
    }));
    assert!(f.prepare().await.is_err());
    assert!(!f.paths.sqlite_dir.join(MANIFEST).exists());
    assert!(
        fs::read(f.paths.sqlite_dir.join(CacheStoreKind::State.file_name()))
            .unwrap()
            .len() >
            before.len()
    );
}
#[tokio::test]
async fn same_resolved_data_and_cache_root_is_supported() {
    let mut f = Fixture::new();
    f.paths.sqlite_cache_dir = f.paths.sqlite_dir.clone();
    assert!(f.prepare().await.is_ok());
}
#[tokio::test]
async fn published_record_tampering_is_rejected_without_reset() {
    let f = Fixture::new();
    f.legacy().await;
    let p = f.prepare().await.unwrap();
    let target = p.data.join(CacheStoreKind::State.file_name());
    drop(p);
    // Corrupt authenticated manifest instead of using a writable SDK constructor in the failed-open path.
    let path = f.paths.sqlite_dir.join(MANIFEST);
    let mut e: Envelope = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    e.ciphertext[0] ^= 1;
    let bytes = serde_json::to_vec(&e).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert!(f.prepare().await.is_err());
    assert_eq!(fs::read(path).unwrap(), bytes);
    assert!(target.exists());
}
#[tokio::test]
async fn retained_conversion_work_owns_the_account_guard_after_caller_abort() {
    for phase in ["before_crypto", "before_conversion"] {
        struct Owner {
            file: Option<File>,
            dropped: Arc<std::sync::atomic::AtomicBool>,
        }
        impl Drop for Owner {
            fn drop(&mut self) {
                drop(self.file.take());
                self.dropped.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let f = Fixture::new();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let started_tx = Mutex::new(Some(started_tx));
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        f.hook(Arc::new(move |stage| {
            if stage == phase {
                started_tx.lock().unwrap().take().unwrap().send(()).unwrap();
                release_rx.lock().unwrap().recv().unwrap();
            }
            Ok(())
        }));
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let guard_path = f._dir.path().join("profile-guard");
        let file = File::create(&guard_path).unwrap();
        file.try_lock().unwrap();
        let competing = OpenOptions::new().read(true).write(true).open(&guard_path).unwrap();
        let owner = Arc::new(Owner { file: Some(file), dropped: dropped.clone() });
        let paths = f.paths.clone();
        let task =
            tokio::spawn(async move { crate::open_with_owner(&paths, &[19; 32], owner).await });
        tokio::time::timeout(std::time::Duration::from_secs(10), started_rx)
            .await
            .unwrap()
            .unwrap();
        task.abort();
        let _ = task.await;
        assert!(!dropped.load(std::sync::atomic::Ordering::SeqCst));
        assert!(competing.try_lock().is_err());
        release_tx.send(()).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !dropped.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(std::time::Instant::now() < until);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(competing.try_lock().is_ok());
    }
}

#[test]
#[ignore = "owned child creates a committed crash-left WAL for conversion"]
fn wal_crash_fixture() {
    let path = std::env::var_os("ODE_TEST_WAL_SOURCE").unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    db.execute(
        "UPDATE kv_blob SET value=? WHERE key=?",
        (b"committed-WAL-canary".as_slice(), b"custom:private-custom".as_slice()),
    )
    .unwrap();
    std::process::exit(0);
}
fn crash_wal(path: &Path) {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "caches::tests::wal_crash_fixture", "--ignored"])
        .env("ODE_TEST_WAL_SOURCE", path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Some(s) = child.try_wait().unwrap() {
            assert!(s.success());
            break;
        }
        if std::time::Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            panic!("WAL fixture deadline");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
#[tokio::test]
async fn committed_crash_wal_is_preserved_and_partial_cleanup_resumes() {
    let f = Fixture::new();
    f.legacy().await;
    let source = f.paths.sqlite_dir.join(CacheStoreKind::State.file_name());
    crash_wal(&source);
    assert!(
        original(&f.paths.sqlite_dir, &f.paths.sqlite_cache_dir, CacheStoreKind::State, "-wal")
            .exists()
    );
    f.hook(Arc::new(|stage| {
        if stage == "after_cleanup_file" {
            Err(failure())
        } else {
            Ok(())
        }
    }));
    assert!(f.prepare().await.is_err());
    assert!(f.paths.sqlite_dir.join(MANIFEST).exists());
    hooks().lock().unwrap().remove(&f.paths.sqlite_dir);
    let p = f.prepare().await.unwrap();
    let state = SqliteStateStore::open_with_key(&p.data, Some(p.state_key.as_ref()))
        .await
        .unwrap();
    assert_eq!(
        state.get_custom_value(b"private-custom").await.unwrap().unwrap(),
        b"committed-WAL-canary"
    );
    state.close().await.unwrap();
}
#[tokio::test]
async fn malformed_media_policy_fails_before_publication_with_originals_retained() {
    let f = Fixture::new();
    f.legacy().await;
    let media = matrix_sdk_sqlite::SqliteMediaStore::open(&f.paths.sqlite_cache_dir, None)
        .await
        .unwrap();
    media.close().await.unwrap();
    drop(media);
    let source = f.paths.sqlite_cache_dir.join(CacheStoreKind::Media.file_name());
    let db = rusqlite::Connection::open(&source).unwrap();
    db.execute("INSERT INTO kv(key,value) VALUES('media_retention_policy',?)", [
        b"invalid-msgpack-policy".as_slice(),
    ])
    .unwrap();
    drop(db);
    let before = fs::read(&source).unwrap();
    assert!(f.prepare().await.is_err());
    assert!(!f.paths.sqlite_dir.join(MANIFEST).exists());
    assert_eq!(fs::read(source).unwrap(), before);
}
#[cfg(unix)]
#[tokio::test]
async fn symlinked_generations_and_legacy_files_are_preserved_unchanged() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.legacy().await;
    let outside = f._dir.path().join("untouched");
    fs::write(&outside, b"sentinel").unwrap();
    let source = f.paths.sqlite_dir.join(CacheStoreKind::State.file_name());
    fs::remove_file(&source).unwrap();
    symlink(&outside, &source).unwrap();
    assert!(f.prepare().await.is_err());
    assert_eq!(fs::read(&outside).unwrap(), b"sentinel");
}

#[tokio::test]
async fn an_intact_encrypted_generation_can_move_to_new_data_and_cache_roots() {
    let mut f = Fixture::new();
    f.legacy().await;
    let p = f.prepare().await.unwrap();
    let generation = p.data.file_name().unwrap().to_owned();
    drop(p);
    let new_data = f._dir.path().join("relocated-data");
    let new_cache = f._dir.path().join("relocated-cache");
    fs::rename(&f.paths.sqlite_dir, &new_data).unwrap();
    fs::rename(&f.paths.sqlite_cache_dir, &new_cache).unwrap();
    f.paths.sqlite_dir = new_data;
    f.paths.sqlite_cache_dir = new_cache;
    let p = f.prepare().await.unwrap();
    assert_eq!(p.data.file_name().unwrap(), generation);
    let state = SqliteStateStore::open_with_key(&p.data, Some(p.state_key.as_ref()))
        .await
        .unwrap();
    assert_eq!(
        state.get_custom_value(b"private-custom").await.unwrap().unwrap(),
        b"legacy-custom-content"
    );
    state.close().await.unwrap();
}

#[tokio::test]
#[ignore = "quiet, opt-in 128 MiB cache conversion/startup/read profile; no concurrent builds"]
async fn cache_encryption_startup_and_media_read_profile() {
    use matrix_sdk::media::store::{IgnoreMediaRetentionPolicy, MediaStore};
    use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
    let f = Fixture::new();
    f.legacy().await;
    let media = matrix_sdk_sqlite::SqliteMediaStore::open(&f.paths.sqlite_cache_dir, None)
        .await
        .unwrap();
    let requests: Vec<_> = (0..32)
        .map(|i| {
            MediaRequestParameters {
                source: matrix_sdk::ruma::events::room::MediaSource::Plain(
                    format!("mxc://example.org/profile-{i}").into(),
                ),
                format: MediaFormat::File,
            }
        })
        .collect();
    for (i, r) in requests.iter().enumerate() {
        let mut bytes = vec![b'C'; 4 * 1024 * 1024];
        bytes[0] = i as u8;
        media
            .add_media_content(r, bytes, IgnoreMediaRetentionPolicy::Yes)
            .await
            .unwrap();
    }
    media.close().await.unwrap();
    drop(media);
    let at = std::time::Instant::now();
    let media = matrix_sdk_sqlite::SqliteMediaStore::open(&f.paths.sqlite_cache_dir, None)
        .await
        .unwrap();
    let plain_open = at.elapsed();
    let at = std::time::Instant::now();
    for (i, r) in requests.iter().enumerate() {
        let bytes = media.get_media_content(r).await.unwrap().unwrap();
        assert_eq!(bytes.len(), 4 * 1024 * 1024);
        assert_eq!(bytes[0], i as u8);
    }
    let plain_reads = at.elapsed();
    media.close().await.unwrap();
    drop(media);
    fn bytes(path: &Path) -> u64 {
        fs::read_dir(path)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                let m = e.metadata().unwrap();
                if m.is_dir() {
                    bytes(&e.path())
                } else {
                    m.len()
                }
            })
            .sum()
    }
    let before = bytes(f._dir.path());
    let peak = Arc::new(std::sync::atomic::AtomicU64::new(before));
    let observed = peak.clone();
    let root = f._dir.path().to_owned();
    f.hook(Arc::new(move |stage| {
        if stage == "before_publication" {
            observed.fetch_max(bytes(&root), std::sync::atomic::Ordering::SeqCst);
        }
        Ok(())
    }));
    let at = std::time::Instant::now();
    let p = f.prepare().await.unwrap();
    let conversion = at.elapsed();
    drop(p);
    hooks().lock().unwrap().remove(&f.paths.sqlite_dir);
    let mut reopens = Vec::new();
    let mut reads = Vec::new();
    for _ in 0..3 {
        let at = std::time::Instant::now();
        let p = f.prepare().await.unwrap();
        let media = matrix_sdk_sqlite::SqliteMediaStore::open_with_key(
            &p.cache,
            Some(p.media_key.as_ref()),
        )
        .await
        .unwrap();
        reopens.push(at.elapsed().as_secs_f64() * 1000.0);
        let at = std::time::Instant::now();
        for (i, r) in requests.iter().enumerate() {
            let bytes = media.get_media_content(r).await.unwrap().unwrap();
            assert_eq!(bytes.len(), 4 * 1024 * 1024);
            assert_eq!(bytes[0], i as u8);
        }
        reads.push(at.elapsed().as_secs_f64() * 1000.0);
        media.close().await.unwrap();
        drop(media);
        drop(p);
    }
    let report = serde_json::json!({"schema":1,"media_records":32,"media_payload_bytes":128*1024*1024,"plaintext_sdk_media_open_ms":plain_open.as_secs_f64()*1000.0,"plaintext_media_reads_ms":plain_reads.as_secs_f64()*1000.0,"one_time_full_generation_conversion_ms":conversion.as_secs_f64()*1000.0,"encrypted_generation_authentication_and_media_open_ms":reopens,"encrypted_media_reads_ms":reads,"logical_bytes_before":before,"logical_bytes_at_prepublication":peak.load(std::sync::atomic::Ordering::SeqCst),"logical_bytes_after":bytes(f._dir.path()),"scope":"Synthetic SDK cache operation timings, not vault unlock/network/full-app startup; sequential warm-cache windows in one process. Authenticated encrypted reopen intentionally scans stored encrypted payloads; logical bytes are not allocated blocks or peak RAM."});
    if let Some(path) = std::env::var_os("ODE_CACHE_PROFILE_OUTPUT") {
        fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
    println!("{report}");
}

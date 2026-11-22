use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use matrix_sdk::media::store::{IgnoreMediaRetentionPolicy, MediaStore};
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::ruma::user_id;
use matrix_sdk::store::{StateStore, StateStoreDataKey, StateStoreDataValue};
use matrix_sdk_sqlite::{SqliteMediaStore, SqliteStateStore};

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
    async fn prepare(&self) -> Result<Prepared> {
        let p = self.paths.clone();
        tokio::task::spawn_blocking(move || super::prepare(&p, &[19; 32]))
            .await
            .unwrap()
    }
    async fn seed(&self) -> PathBuf {
        let p = self.prepare().await.unwrap();
        let state = SqliteStateStore::open_with_key(&p.data, Some(p.state_key.as_ref()))
            .await
            .unwrap();
        state
            .set_kv_data(
                StateStoreDataKey::SyncToken,
                StateStoreDataValue::SyncToken("private-sync-canary".into()),
            )
            .await
            .unwrap();
        state
            .set_custom_value(b"private-custom", b"private-custom-content".to_vec())
            .await
            .unwrap();
        state.close().await.unwrap();
        let media = SqliteMediaStore::open_with_key(&p.cache, Some(p.media_key.as_ref()))
            .await
            .unwrap();
        media
            .add_media_content(
                &request(),
                b"private-media-canary".to_vec(),
                IgnoreMediaRetentionPolicy::Yes,
            )
            .await
            .unwrap();
        media.close().await.unwrap();
        p.data.clone()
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
fn request() -> MediaRequestParameters {
    MediaRequestParameters {
        source: matrix_sdk::ruma::events::room::MediaSource::Plain(
            "mxc://example.org/private".into(),
        ),
        format: MediaFormat::File,
    }
}
#[tokio::test]
async fn encrypted_generation_reopens_state_custom_values_and_protected_media() {
    let f = Fixture::new();
    let generation = f.seed().await;
    let manifest = fs::read(f.paths.sqlite_dir.join(MANIFEST)).unwrap();
    let p = f.prepare().await.unwrap();
    assert_eq!(p.data, generation);
    assert_eq!(fs::read(f.paths.sqlite_dir.join(MANIFEST)).unwrap(), manifest);
    assert!(!f.paths.sqlite_dir.join(STAGING).exists());
    let state = SqliteStateStore::open_with_key(&p.data, Some(p.state_key.as_ref()))
        .await
        .unwrap();
    assert_eq!(
        state.get_custom_value(b"private-custom").await.unwrap().unwrap(),
        b"private-custom-content"
    );
    assert!(matches!(state.get_kv_data(StateStoreDataKey::SyncToken).await.unwrap(),
        Some(StateStoreDataValue::SyncToken(v)) if v == "private-sync-canary"));
    state.close().await.unwrap();
    let media = SqliteMediaStore::open_with_key(&p.cache, Some(p.media_key.as_ref()))
        .await
        .unwrap();
    assert_eq!(
        media.get_media_content(&request()).await.unwrap().unwrap(),
        b"private-media-canary"
    );
    media.close().await.unwrap();
    for root in [&p.data, &p.cache] {
        for entry in fs::read_dir(root).unwrap() {
            let bytes = fs::read(entry.unwrap().path()).unwrap();
            for canary in [
                b"private-sync-canary".as_slice(),
                b"private-custom-content",
                b"private-media-canary",
            ] {
                assert!(!bytes.windows(canary.len()).any(|v| v == canary));
            }
        }
    }
}
#[tokio::test]
async fn interrupted_fresh_initialization_rebuilds_only_owned_staging() {
    let f = Fixture::new();
    f.hook(Arc::new(|stage| {
        if stage == "before_publication" {
            Err(failure())
        } else {
            Ok(())
        }
    }));
    assert!(f.prepare().await.is_err());
    assert!(!f.paths.sqlite_dir.join(MANIFEST).exists());
    assert!(f.paths.sqlite_dir.join(STAGING).exists());
    hooks().lock().unwrap().remove(&f.paths.sqlite_dir);
    drop(f.prepare().await.unwrap());
    assert!(!f.paths.sqlite_dir.join(STAGING).exists());
    assert_eq!(
        fs::read_dir(&f.paths.sqlite_dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("ode-cache-v1-")
            })
            .count(),
        1
    );
}
#[tokio::test]
async fn interruption_after_publication_resumes_the_identical_committed_generation() {
    let f = Fixture::new();
    f.hook(Arc::new(|stage| {
        if stage == "after_publication" {
            Err(failure())
        } else {
            Ok(())
        }
    }));
    assert!(f.prepare().await.is_err());
    let before = fs::read(f.paths.sqlite_dir.join(MANIFEST)).unwrap();
    hooks().lock().unwrap().remove(&f.paths.sqlite_dir);
    drop(f.prepare().await.unwrap());
    assert_eq!(fs::read(f.paths.sqlite_dir.join(MANIFEST)).unwrap(), before);
    assert!(!f.paths.sqlite_dir.join(STAGING).exists());
}
#[tokio::test]
async fn missing_manifest_wrong_key_and_foreign_roots_never_reset_encrypted_data() {
    let f = Fixture::new();
    let generation = f.seed().await;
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
    fs::write(f.paths.sqlite_dir.join(MANIFEST), &manifest).unwrap();
    let other = Fixture::new();
    let mut paths = other.paths.clone();
    paths.sqlite_cache_dir = f.paths.sqlite_cache_dir.clone();
    assert!(
        tokio::task::spawn_blocking(move || super::prepare(&paths, &[19; 32]))
            .await
            .unwrap()
            .is_err()
    );
    let mut paths = f.paths.clone();
    paths.user_id = user_id!("@foreign:example.org").to_owned();
    assert!(
        tokio::task::spawn_blocking(move || super::prepare(&paths, &[19; 32]))
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(fs::read(f.paths.sqlite_dir.join(MANIFEST)).unwrap(), manifest);
}
#[tokio::test]
async fn unmanaged_databases_and_orphan_sidecars_are_rejected_unchanged_before_or_after_initialization()
 {
    for published in [false, true] {
        for kind in KINDS {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                for in_cache in [false, true] {
                    let f = Fixture::new();
                    if published {
                        drop(f.prepare().await.unwrap());
                    }
                    let root = if in_cache {
                        &f.paths.sqlite_cache_dir
                    } else {
                        &f.paths.sqlite_dir
                    };
                    fs::create_dir_all(root).unwrap();
                    let path = root.join(format!("{}{}", kind.file_name(), suffix));
                    fs::write(&path, b"unsupported-source-must-remain").unwrap();
                    assert!(f.prepare().await.is_err());
                    assert_eq!(fs::read(path).unwrap(), b"unsupported-source-must-remain");
                    assert_eq!(f.paths.sqlite_dir.join(MANIFEST).exists(), published);
                    assert!(!f.paths.sqlite_dir.join(STAGING).exists());
                }
            }
        }
    }
}
#[tokio::test]
async fn same_resolved_data_and_cache_root_is_supported() {
    let mut f = Fixture::new();
    f.paths.sqlite_cache_dir = f.paths.sqlite_dir.clone();
    drop(f.prepare().await.unwrap());
    drop(f.prepare().await.unwrap());
}
#[tokio::test]
async fn tampered_manifest_is_rejected_without_rewriting_it() {
    let f = Fixture::new();
    f.seed().await;
    let path = f.paths.sqlite_dir.join(MANIFEST);
    let mut e: Envelope = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    e.ciphertext[0] ^= 1;
    let bytes = serde_json::to_vec(&e).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert!(f.prepare().await.is_err());
    assert_eq!(fs::read(path).unwrap(), bytes);
}
#[tokio::test]
async fn obsolete_conversion_metadata_is_rejected_without_cleanup_or_rewrite() {
    let f = Fixture::new();
    let p = f.prepare().await.unwrap();
    let plain = serde_json::to_vec(&serde_json::json!({"version":1,
        "generation":p.data.file_name().unwrap().to_str().unwrap(),"legacy":[]}))
    .unwrap();
    drop(p);
    let key = derive(&[19; 32], b"manifest");
    let nonce = random::<24>().unwrap();
    let ciphertext = XChaCha20Poly1305::new((&*key).into())
        .encrypt(&XNonce::try_from(nonce.as_slice()).unwrap(), Payload {
            msg: &plain,
            aad: &aad(&f.paths).unwrap(),
        })
        .unwrap();
    let bytes =
        serde_json::to_vec(&Envelope { version: 1, nonce: nonce.to_vec(), ciphertext }).unwrap();
    let path = f.paths.sqlite_dir.join(MANIFEST);
    fs::write(&path, &bytes).unwrap();
    assert!(f.prepare().await.is_err());
    assert_eq!(fs::read(path).unwrap(), bytes);
}
#[cfg(unix)]
#[tokio::test]
async fn symlinked_generations_and_unmanaged_files_are_never_followed_or_deleted() {
    use std::os::unix::fs::symlink;
    for generated in [false, true] {
        let f = Fixture::new();
        fs::create_dir_all(&f.paths.sqlite_dir).unwrap();
        let outside = f._dir.path().join("untouched");
        if generated {
            fs::create_dir(&outside).unwrap();
        } else {
            fs::write(&outside, b"sentinel").unwrap();
        }
        let path = f.paths.sqlite_dir.join(if generated {
            "ode-cache-v1-00000000000000000000000000000000"
        } else {
            "matrix-sdk-state.sqlite3"
        });
        symlink(&outside, path).unwrap();
        assert!(f.prepare().await.is_err());
        if generated {
            assert!(outside.is_dir());
        } else {
            assert_eq!(fs::read(outside).unwrap(), b"sentinel");
        }
    }
}
#[tokio::test]
async fn intact_encrypted_generation_relocation_preserves_its_keys_and_content() {
    let mut f = Fixture::new();
    let generation = f.seed().await.file_name().unwrap().to_owned();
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
        b"private-custom-content"
    );
    state.close().await.unwrap();
}

#[tokio::test]
async fn retained_initialization_work_owns_the_account_guard_after_caller_abort() {
    for phase in ["before_crypto", "before_initialization"] {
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

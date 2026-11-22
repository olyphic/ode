//! Persistent normalized images in the selected account's existing SDK media store.
//!
//! Synthetic MXC names are local database keys only: never send them to the media API.
//! Successful normalized PNGs follow the application's SDK retention policy; failures,
//! encryption keys, and original downloaded payloads are not stored by this layer.
use std::time::Duration;

use matrix_sdk::Client;
use matrix_sdk::media::store::IgnoreMediaRetentionPolicy;
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::ruma::events::room::MediaSource;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::media::{ImageAttachment, LoadKind};

const NORMALIZATION_VERSION: &str = "ode-image-normalization-v1";
const CACHE_IO_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) fn key(
    client: &Client,
    image: &ImageAttachment,
    kind: LoadKind,
) -> Option<MediaRequestParameters> {
    scoped_key(client.user_id()?.as_str(), client.homeserver().as_str(), image, kind)
}

fn scoped_key(
    user: &str,
    homeserver: &str,
    image: &ImageAttachment,
    kind: LoadKind,
) -> Option<MediaRequestParameters> {
    // Serialize directly into a zeroizing buffer: an encrypted source includes private key material.
    let mut material = Zeroizing::new(Vec::new());
    let mode = match kind {
        LoadKind::Preview => "preview",
        LoadKind::Full => "full",
        LoadKind::Avatar => "avatar-circle64-v1",
    };
    serde_json::to_writer(
        &mut *material,
        &(
            NORMALIZATION_VERSION,
            user,
            homeserver,
            mode,
            &image.source,
            image.width,
            image.height,
            image.mime.as_deref(),
            image.size,
        ),
    )
    .ok()?;
    let digest = Sha256::digest(&*material);
    let uri = format!("mxc://ode-image-cache.invalid/v1_{digest:x}");
    Some(MediaRequestParameters {
        source: MediaSource::Plain(uri.into()),
        format: MediaFormat::File,
    })
}

pub(super) async fn read(client: &Client, request: &MediaRequestParameters) -> Option<Vec<u8>> {
    match tokio::time::timeout(CACHE_IO_TIMEOUT, read_inner(client, request)).await {
        Ok(bytes) => bytes,
        Err(_) => {
            tracing::debug!("Image cache read timed out");
            None
        },
    }
}

async fn read_inner(client: &Client, request: &MediaRequestParameters) -> Option<Vec<u8>> {
    let Ok(store) = client.media_store().lock().await else {
        tracing::debug!("Image cache is unavailable");
        return None;
    };
    match store.get_media_content(request).await {
        Ok(bytes) => bytes,
        Err(_) => {
            tracing::debug!("Could not read the image cache");
            None
        },
    }
}

pub(super) async fn write(client: &Client, request: &MediaRequestParameters, bytes: &[u8]) {
    if tokio::time::timeout(CACHE_IO_TIMEOUT, write_inner(client, request, bytes))
        .await
        .is_err()
    {
        tracing::debug!("Image cache write timed out");
    }
}

async fn write_inner(client: &Client, request: &MediaRequestParameters, bytes: &[u8]) {
    let Ok(store) = client.media_store().lock().await else {
        tracing::debug!("Image cache is unavailable");
        return;
    };
    if store
        .add_media_content(request, bytes.to_vec(), IgnoreMediaRetentionPolicy::No)
        .await
        .is_err()
    {
        // An optional cache must never prevent displaying a successful download.
        tracing::debug!("Could not write the image cache");
    }
}

pub(super) async fn remove(client: &Client, request: &MediaRequestParameters) {
    if tokio::time::timeout(CACHE_IO_TIMEOUT, remove_inner(client, request))
        .await
        .is_err()
    {
        tracing::debug!("Image cache removal timed out");
    }
}

async fn remove_inner(client: &Client, request: &MediaRequestParameters) {
    let Ok(store) = client.media_store().lock().await else {
        tracing::debug!("Image cache is unavailable");
        return;
    };
    if store.remove_media_content(request).await.is_err() {
        tracing::debug!("Could not discard an invalid cached image");
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use matrix_sdk::authentication::matrix::MatrixSession;
    use matrix_sdk::ruma::api::MatrixVersion;
    use matrix_sdk::{SessionMeta, SessionTokens};

    use super::*;

    fn image() -> ImageAttachment {
        ImageAttachment {
            source: MediaSource::Plain("mxc://example.org/picture".into()),
            width: Some(1600),
            height: Some(1200),
            mime: Some("image/png".into()),
            size: Some(2048),
        }
    }

    fn uri(request: MediaRequestParameters) -> String {
        match request.source {
            MediaSource::Plain(uri) => uri.to_string(),
            _ => unreachable!(),
        }
    }

    #[test]
    fn keys_are_account_server_source_metadata_and_mode_specific() {
        let user = "@user:example.org";
        let server = "https://matrix.example.org/";
        let image = image();
        let key = uri(scoped_key(user, server, &image, LoadKind::Preview).unwrap());
        assert!(key.starts_with("mxc://ode-image-cache.invalid/v1_"));
        assert!(!key.contains("picture"));
        assert_eq!(key, uri(scoped_key(user, server, &image, LoadKind::Preview).unwrap()));
        assert_ne!(key, uri(scoped_key(user, server, &image, LoadKind::Full).unwrap()));
        assert_ne!(key, uri(scoped_key(user, server, &image, LoadKind::Avatar).unwrap()));
        assert_ne!(
            uri(scoped_key(user, server, &image, LoadKind::Full).unwrap()),
            uri(scoped_key(user, server, &image, LoadKind::Avatar).unwrap())
        );
        assert_ne!(
            uri(scoped_key(user, server, &image, LoadKind::Avatar).unwrap()),
            uri(scoped_key("@other:example.org", server, &image, LoadKind::Avatar).unwrap())
        );
        assert_ne!(
            uri(scoped_key(user, server, &image, LoadKind::Avatar).unwrap()),
            uri(scoped_key(user, "https://other.example.org/", &image, LoadKind::Avatar).unwrap())
        );
        assert_ne!(
            key,
            uri(scoped_key("@other:example.org", server, &image, LoadKind::Preview).unwrap())
        );
        assert_ne!(
            key,
            uri(scoped_key(user, "https://other.example.org/", &image, LoadKind::Preview).unwrap())
        );
        for changed in [
            ImageAttachment { width: Some(800), ..image.clone() },
            ImageAttachment { height: Some(600), ..image.clone() },
            ImageAttachment { size: Some(2049), ..image.clone() },
            ImageAttachment { mime: Some("image/jpeg".into()), ..image.clone() },
            ImageAttachment {
                source: MediaSource::Plain("mxc://example.org/edited".into()),
                ..image.clone()
            },
        ] {
            assert_ne!(key, uri(scoped_key(user, server, &changed, LoadKind::Preview).unwrap()));
        }
    }

    #[test]
    fn changed_encryption_material_on_the_same_mxc_never_hits_an_old_key() {
        let mut image = image();
        let source = serde_json::json!({"file": {
            "url":"mxc://example.org/private", "key":{"kty":"oct","key_ops":["encrypt","decrypt"],"alg":"A256CTR","k":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","ext":true},
            "iv":"AAAAAAAAAAAAAAAAAAAAAA", "hashes":{"sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}, "v":"v2"
        }});
        image.source = serde_json::from_value(source.clone()).unwrap();
        let first = uri(scoped_key(
            "@user:example.org",
            "https://matrix.example.org/",
            &image,
            LoadKind::Full,
        )
        .unwrap());
        for field in ["key", "iv", "hash"] {
            let mut edited = source.clone();
            match field {
                "key" => {
                    edited["file"]["key"]["k"] =
                        "AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()
                },
                "iv" => edited["file"]["iv"] = "AQAAAAAAAAAAAAAAAAAAAA".into(),
                "hash" => {
                    edited["file"]["hashes"]["sha256"] =
                        "AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()
                },
                _ => unreachable!(),
            }
            image.source = serde_json::from_value(edited).unwrap();
            let changed = uri(scoped_key(
                "@user:example.org",
                "https://matrix.example.org/",
                &image,
                LoadKind::Full,
            )
            .unwrap());
            assert_ne!(first, changed);
            assert!(!changed.contains("AAAAAAAA"));
        }
    }

    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!(
                    "ode-image-cache-test-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                )))
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    async fn sqlite_client(directory: &Path) -> Client {
        let client = Client::builder()
            .cross_process_store_config(
                matrix_sdk::cross_process_lock::CrossProcessLockConfig::MultiProcess {
                    holder_name: format!(
                        "cache-fixture-{}",
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap()
                            .as_nanos()
                    ),
                },
            )
            .homeserver_url("http://127.0.0.1:9")
            .server_versions([MatrixVersion::V1_11])
            .sqlite_store_with_cache_path(directory.join("state"), directory.join("cache"), None)
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: SessionMeta {
                    user_id: "@user:example.org".try_into().unwrap(),
                    device_id: "CACHEFIXTURE".into(),
                },
                tokens: SessionTokens {
                    access_token: "cache-fixture-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        client
            .media()
            .set_media_retention_policy(Default::default())
            .await
            .unwrap();
        client
    }

    #[tokio::test]
    async fn contended_sdk_cache_lock_falls_back_promptly_without_removing_the_entry() {
        let directory = Directory::new();
        // Locks are reentrant on the same Client, so independent SDK clients model real contention.
        let holder = sqlite_client(&directory.0).await;
        let reader = sqlite_client(&directory.0).await;
        let request = key(&reader, &image(), LoadKind::Preview).unwrap();
        write(&holder, &request, b"cached fixture").await;
        assert_eq!(read(&reader, &request).await.as_deref(), Some(b"cached fixture".as_slice()));
        let guard = holder.media_store().lock().await.unwrap();
        let started = std::time::Instant::now();
        assert!(
            read(&reader, &request).await.is_none(),
            "optional cache contention must act as a miss"
        );
        assert!(started.elapsed() <= CACHE_IO_TIMEOUT + Duration::from_secs(1));
        drop(guard);
        // The SDK may retain the contending client's backoff/lease state briefly; verify the
        // database content through the original holder rather than racing its lease handoff.
        assert_eq!(read(&holder, &request).await.as_deref(), Some(b"cached fixture".as_slice()));
        holder.media_store().close().await.unwrap();
        reader.media_store().close().await.unwrap();
    }

    #[tokio::test]
    async fn shared_sdk_retention_evicts_old_posters_but_preserves_touched_images_and_queued_uploads()
     {
        use matrix_sdk::config::StoreConfig;
        use matrix_sdk::cross_process_lock::CrossProcessLockConfig;
        use matrix_sdk::media::store::{MediaRetentionPolicy, MediaStore, MediaStoreInner};
        use matrix_sdk::ruma::time::SystemTime;

        let directory = Directory::new();
        let cache = matrix_sdk::SqliteMediaStore::open(directory.0.join("cache"), None)
            .await
            .unwrap();
        let client = Client::builder()
            .homeserver_url("http://127.0.0.1:9")
            .server_versions([MatrixVersion::V1_11])
            .store_config(
                StoreConfig::new(CrossProcessLockConfig::SingleProcess).media_store(cache.clone()),
            )
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: SessionMeta {
                    user_id: "@retention:example.org".try_into().unwrap(),
                    device_id: "RETENTIONFIXTURE".into(),
                },
                tokens: SessionTokens {
                    access_token: "synthetic-retention-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        let mut output = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(8, 4)
            .write_to(&mut output, image::ImageFormat::Png)
            .unwrap();
        let png = output.into_inner();
        // Disable automatic passes so the awaited manual cleanup below cannot race another pass.
        client
            .media()
            .set_media_retention_policy(
                MediaRetentionPolicy::empty().with_max_cache_size(Some(png.len() as u64)),
            )
            .await
            .unwrap();
        let normal = key(&client, &image(), LoadKind::Preview).unwrap();
        let poster = MediaRequestParameters {
            source: MediaSource::Plain(
                "mxc://ode-video-poster-cache.invalid/retention-fixture".into(),
            ),
            format: MediaFormat::File,
        };
        let queued = MediaRequestParameters {
            source: MediaSource::Plain("mxc://send-queue.local/retention-fixture".into()),
            format: MediaFormat::File,
        };
        write(&client, &normal, &png).await;
        write(&client, &poster, &png).await;
        // A retryable upload is deliberately larger than the entire disposable-cache budget.
        let protected = vec![7; png.len() * 2];
        cache
            .add_media_content(&queued, protected.clone(), IgnoreMediaRetentionPolicy::Yes)
            .await
            .unwrap();
        // Seed a deterministic older last-access timestamp through the SDK's public inner API.
        // No wall-clock sleep is needed, and ordinary reads below genuinely touch the image.
        assert_eq!(
            cache
                .get_media_content_inner(&poster, SystemTime::UNIX_EPOCH + Duration::from_secs(1))
                .await
                .unwrap()
                .as_deref(),
            Some(png.as_slice()),
        );
        assert_eq!(read(&client, &normal).await.unwrap(), png);
        client.media().clean().await.unwrap();
        assert!(
            read(&client, &poster).await.is_none(),
            "generated posters share the image cache's eviction budget"
        );
        assert_eq!(
            read(&client, &normal).await.unwrap(),
            png,
            "the recently touched image is retained"
        );
        assert_eq!(
            cache.get_media_content(&queued).await.unwrap().unwrap(),
            protected,
            "cleanup must preserve bytes needed for queued-upload retry"
        );
        client.media_store().close().await.unwrap();
    }

    #[tokio::test]
    async fn normalized_png_survives_reopening_the_sdk_sqlite_cache_without_a_server() {
        let directory = Directory::new();
        let client = sqlite_client(&directory.0).await;
        let image = image();
        let request = key(&client, &image, LoadKind::Preview).unwrap();
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(8, 4)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let png = bytes.into_inner();
        write(&client, &request, &png).await;
        assert_eq!(read(&client, &request).await.unwrap(), png);
        client.media_store().close().await.unwrap();
        drop(client);
        let reopened = sqlite_client(&directory.0).await;
        let request = key(&reopened, &image, LoadKind::Preview).unwrap();
        assert_eq!(read(&reopened, &request).await.unwrap(), png);
        assert!(
            read(&reopened, &key(&reopened, &image, LoadKind::Full).unwrap())
                .await
                .is_none()
        );
        remove(&reopened, &request).await;
        assert!(read(&reopened, &request).await.is_none());
        reopened.media_store().close().await.unwrap();
    }
}

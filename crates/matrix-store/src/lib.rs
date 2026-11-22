//! Account-owned encrypted Matrix stores with crash-safe generation initialization.
mod caches;
use std::path::PathBuf;

use matrix_sdk::config::StoreConfig;
use matrix_sdk::cross_process_lock::CrossProcessLockConfig;
use matrix_sdk::ruma::OwnedUserId;
use matrix_sdk_sqlite::{
    SqliteCryptoStore,
    SqliteEventCacheStore,
    SqliteMediaStore,
    SqliteStateStore,
};

/// Account identity and SDK database locations, independent of application configuration.
#[derive(Clone)]
pub struct StorePaths {
    pub user_id: OwnedUserId,
    pub sqlite_dir: PathBuf,
    pub sqlite_cache_dir: PathBuf,
}

/// A lost vault must never lead to generating a replacement key over an encrypted SDK store.
pub fn has_encrypted_account_data(
    profile_directory: &std::path::Path,
    cache_directory: Option<&std::path::Path>,
) -> Result<bool, String> {
    let root = profile_directory.join("sqlite");
    if SqliteCryptoStore::has_encrypted_store(&root)? || caches::protected_root(&root)? {
        return Ok(true);
    }
    cache_directory
        .map(caches::protected_root)
        .transpose()
        .map(|v| v.unwrap_or(false))
}

/// The wrapping key must already be durably saved in the account's unlocked vault before calling.
pub async fn open(settings: &StorePaths, key: &[u8; 32]) -> Result<StoreConfig, String> {
    open_inner(settings, key, None).await
}

/// Keep the account key/profile-lock owner alive even if a caller abandons blocking preparation.
pub async fn open_with_owner(
    settings: &StorePaths,
    key: &[u8; 32],
    owner: std::sync::Arc<dyn Send + Sync>,
) -> Result<StoreConfig, String> {
    open_inner(settings, key, Some(owner)).await
}
async fn open_inner(
    settings: &StorePaths,
    key: &[u8; 32],
    owner: Option<std::sync::Arc<dyn Send + Sync>>,
) -> Result<StoreConfig, String> {
    let settings = settings.clone();
    let key = zeroize::Zeroizing::new(*key);
    // One owned job spans crypto initialization, cache preparation and all SDK constructors.
    // Abandoning the awaiter cannot release its profile lock while an issued writer continues.
    tokio::task::spawn_blocking(move || {
        let _owner = owner;
        let runtime = tokio::runtime::Handle::current();
        caches::opening_checkpoint(&settings, "before_crypto")?;
        // A failed private-crypto guard must not initialize or change any cache databases.
        let crypto = runtime.block_on(SqliteCryptoStore::open_encrypted(
            &settings.sqlite_dir,
            &key,
            &settings.user_id,
        ))?;
        let prepared = caches::prepare(&settings, &key)?;
        let (state, events, media) = runtime
            .block_on(async {
                tokio::try_join!(
                    SqliteStateStore::open_with_key(
                        &prepared.data,
                        Some(prepared.state_key.as_ref())
                    ),
                    SqliteEventCacheStore::open_with_key(
                        &prepared.cache,
                        Some(prepared.event_key.as_ref())
                    ),
                    SqliteMediaStore::open_with_key(
                        &prepared.cache,
                        Some(prepared.media_key.as_ref())
                    ),
                )
            })
            .map_err(|_| "Could not open this account's encrypted Matrix caches.".to_owned())?;
        Ok(StoreConfig::new(CrossProcessLockConfig::SingleProcess)
            .crypto_store(crypto)
            .state_store(state)
            .event_cache_store(events)
            .media_store(media))
    })
    .await
    .map_err(|_| "Could not finish opening this account's encrypted storage.".to_owned())?
}

#[cfg(test)]
mod tests {
    use matrix_sdk::ruma::events::AnyMessageLikeEventContent;
    use matrix_sdk::ruma::serde::Raw;
    use matrix_sdk::ruma::{device_id, room_id, user_id};
    use matrix_sdk_crypto::olm::{Account, SenderData};
    use matrix_sdk_crypto::store::CryptoStore;
    use matrix_sdk_crypto::store::types::{Changes, DeviceChanges, RoomPendingKeyBundleDetails};
    use matrix_sdk_crypto::{
        DecryptionSettings,
        DeviceData,
        EncryptionSettings,
        OlmMachineBuilder,
        TrustRequirement,
    };

    use super::*;

    const CANARY: &[u8] = b"private-ode-fixture-canary-must-be-encrypted-on-disk";

    #[tokio::test]
    async fn keyed_store_roundtrip_preserves_device_private_identity_olm_and_room_key_decryption() {
        let directory = tempfile::tempdir().unwrap();
        let profile = directory.path();
        let database = profile.join("sqlite");
        let user = user_id!("@encrypted:example.org");
        let device = device_id!("PRESERVED_DEVICE");
        let key = [37; 32];
        let original = SqliteCryptoStore::open_encrypted(&database, &key, user).await.unwrap();
        let machine = OlmMachineBuilder::new(user, device)
            .with_crypto_store(original.clone())
            .build()
            .await
            .unwrap();
        machine.bootstrap_cross_signing(false).await.unwrap();
        let private = machine.export_cross_signing_keys().await.unwrap().unwrap();
        let identity = machine.identity_keys();
        let account = original.load_account().await.unwrap().unwrap();
        let mut peer = Account::with_device_id(user_id!("@peer:example.org"), device_id!("PEER"));
        peer.generate_one_time_keys(1);
        let peer_device = DeviceData::from_account(&peer);
        let olm = account
            .create_outbound_session(
                &peer_device,
                &peer.signed_one_time_keys(),
                account.device_keys(),
            )
            .unwrap();
        let olm_id = olm.session_id().to_owned();
        let peer_key = peer.identity_keys().curve25519.to_base64();
        let mut inbound = Vec::new();
        let mut outbound = Vec::new();
        let mut encrypted = Vec::new();
        for room in [room_id!("!one:example.org"), room_id!("!two:example.org")] {
            let (sending, receiving) = account
                .create_group_session_pair(
                    room,
                    EncryptionSettings::default(),
                    SenderData::unknown(),
                )
                .await
                .unwrap();
            let content = Raw::<AnyMessageLikeEventContent>::from_json(
                serde_json::value::to_raw_value(
                    &serde_json::json!({"msgtype":"m.text","body":"historical encrypted message"}),
                )
                .unwrap(),
            );
            let ciphertext = sending.encrypt("m.room.message", &content).await;
            encrypted.push((room.to_owned(),receiving.session_id().to_owned(),serde_json::json!({
                "type":"m.room.encrypted","room_id":room,"event_id":format!("$historical-{}",encrypted.len()),
                "sender":user,"origin_server_ts":123,"content":ciphertext.content
            })));
            inbound.push(receiving);
            outbound.push(sending);
        }
        let mut changes = Changes {
            sessions: vec![olm],
            inbound_group_sessions: inbound,
            outbound_group_sessions: outbound,
            devices: DeviceChanges { new: vec![peer_device], ..Default::default() },
            ..Default::default()
        };
        changes.rooms_pending_key_bundle.insert(
            room_id!("!one:example.org").to_owned(),
            Some(RoomPendingKeyBundleDetails {
                room_id: room_id!("!one:example.org").to_owned(),
                inviter: user_id!("@peer:example.org").to_owned(),
                invite_accepted_at: matrix_sdk::ruma::MilliSecondsSinceUnixEpoch(456u32.into()),
            }),
        );
        changes
            .rooms_pending_key_bundle
            .insert(room_id!("!two:example.org").to_owned(), None);
        original.save_changes(changes).await.unwrap();
        original
            .save_tracked_users(&[(user_id!("@peer:example.org"), true)])
            .await
            .unwrap();
        original
            .set_custom_value("ode-fixture-private", CANARY.to_vec())
            .await
            .unwrap();
        assert!(has_encrypted_account_data(profile, None).unwrap());
        drop(machine);
        original.close().await.unwrap();
        drop(original);

        let reopened = SqliteCryptoStore::open_encrypted(&database, &key, user).await.unwrap();
        assert!(has_encrypted_account_data(profile, None).unwrap());
        let restored_account = reopened.load_account().await.unwrap().unwrap();
        assert_eq!(restored_account.user_id, user);
        assert_eq!(restored_account.device_id, device);
        assert_eq!(restored_account.identity_keys(), identity);
        assert_eq!(
            reopened.get_custom_value("ode-fixture-private").await.unwrap().as_deref(),
            Some(CANARY)
        );
        let sessions = reopened.get_sessions(&peer_key).await.unwrap().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id(), olm_id);
        assert!(
            reopened
                .get_device(user_id!("@peer:example.org"), device_id!("PEER"))
                .await
                .unwrap()
                .is_some()
        );
        let tracked = reopened.load_tracked_users().await.unwrap();
        assert!(
            tracked
                .iter()
                .any(|tracked| tracked.user_id == user_id!("@peer:example.org") && tracked.dirty)
        );
        assert_eq!(reopened.get_inbound_group_sessions().await.unwrap().len(), 2);
        let pending = reopened.get_all_rooms_pending_key_bundles().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].room_id, room_id!("!one:example.org"));
        assert_eq!(pending[0].inviter, user_id!("@peer:example.org"));
        let restored = OlmMachineBuilder::new(user, device)
            .with_crypto_store(reopened.clone())
            .build()
            .await
            .unwrap();
        let restored_private = restored.export_cross_signing_keys().await.unwrap().unwrap();
        assert!(private.master_key == restored_private.master_key);
        assert!(private.self_signing_key == restored_private.self_signing_key);
        assert!(private.user_signing_key == restored_private.user_signing_key);
        for (room, session_id, event) in encrypted {
            assert!(
                reopened
                    .get_inbound_group_session(&room, &session_id)
                    .await
                    .unwrap()
                    .is_some()
            );
            assert!(reopened.get_outbound_group_session(&room).await.unwrap().is_some());
            let raw = Raw::from_json(serde_json::value::to_raw_value(&event).unwrap());
            let decrypted = restored
                .decrypt_room_event(&raw, &room, &DecryptionSettings {
                    sender_device_trust_requirement: TrustRequirement::Untrusted,
                })
                .await
                .unwrap();
            let event: serde_json::Value =
                serde_json::from_str(decrypted.event.json().get()).unwrap();
            assert_eq!(event["content"]["body"], "historical encrypted message");
        }
        drop(restored);
        reopened.close().await.unwrap();
        drop(reopened);
        for entry in std::fs::read_dir(&database).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type().unwrap().is_file() {
                let bytes = match std::fs::read(entry.path()) {
                    Ok(bytes) => bytes,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::NotFound &&
                            matches!(
                                name.as_str(),
                                "matrix-sdk-crypto.sqlite3-wal" | "matrix-sdk-crypto.sqlite3-shm"
                            ) =>
                    {
                        continue;
                    },
                    Err(error) => panic!("could not inspect {name}: {error}"),
                };
                assert!(
                    !bytes.windows(CANARY.len()).any(|part| part == CANARY),
                    "plaintext private data in {name}"
                );
            }
        }
        // Closing a deadpool store schedules some SQLite destruction on blocking threads. An
        // immediate account switch/reopen must wait briefly for those handles, not fail falsely.
        for _ in 0..6 {
            let reopened = SqliteCryptoStore::open_encrypted(&database, &key, user).await.unwrap();
            assert_eq!(reopened.load_account().await.unwrap().unwrap().identity_keys(), identity);
            reopened.close().await.unwrap();
        }
    }

    #[tokio::test]
    async fn wrong_key_and_wrong_account_never_replace_an_existing_identity() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("sqlite");
        let user = user_id!("@owner:example.org");
        let device = device_id!("ORIGINAL");
        let original = SqliteCryptoStore::open_encrypted(&database, &[7; 32], user).await.unwrap();
        let machine = OlmMachineBuilder::new(user, device)
            .with_crypto_store(original.clone())
            .build()
            .await
            .unwrap();
        let identity = machine.identity_keys();
        drop(machine);
        original.close().await.unwrap();
        drop(original);
        assert!(
            SqliteCryptoStore::open_encrypted(&database, &[7; 32], user_id!("@other:example.org"))
                .await
                .is_err()
        );
        assert!(has_encrypted_account_data(directory.path(), None).unwrap());
        let before = std::fs::read(database.join("matrix-sdk-crypto.sqlite3")).unwrap();
        assert!(SqliteCryptoStore::open_encrypted(&database, &[8; 32], user).await.is_err());
        assert_eq!(std::fs::read(database.join("matrix-sdk-crypto.sqlite3")).unwrap(), before);
        let reopened = SqliteCryptoStore::open_encrypted(&database, &[7; 32], user).await.unwrap();
        assert_eq!(reopened.load_account().await.unwrap().unwrap().identity_keys(), identity);
        reopened.close().await.unwrap();
    }

    #[tokio::test]
    async fn plaintext_identity_is_rejected_unchanged() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("sqlite");
        let user = user_id!("@plaintext:example.org");
        let original = SqliteCryptoStore::open(&database, None).await.unwrap();
        let machine = OlmMachineBuilder::new(user, device_id!("PLAINTEXT"))
            .with_crypto_store(original.clone())
            .build()
            .await
            .unwrap();
        let identity = machine.identity_keys();
        original.set_custom_value("preserved", CANARY.to_vec()).await.unwrap();
        drop(machine);
        original.close().await.unwrap();
        drop(original);
        let before = std::fs::read(database.join("matrix-sdk-crypto.sqlite3")).unwrap();
        assert!(SqliteCryptoStore::open_encrypted(&database, &[7; 32], user).await.is_err());
        assert!(!has_encrypted_account_data(directory.path(), None).unwrap());
        assert_eq!(std::fs::read(database.join("matrix-sdk-crypto.sqlite3")).unwrap(), before);
        let unchanged = SqliteCryptoStore::open(&database, None).await.unwrap();
        assert_eq!(unchanged.load_account().await.unwrap().unwrap().identity_keys(), identity);
        assert_eq!(unchanged.get_custom_value("preserved").await.unwrap().as_deref(), Some(CANARY));
        unchanged.close().await.unwrap();
    }

    #[tokio::test]
    async fn all_store_encryption_preserves_media_across_client_restart() {
        use matrix_sdk::media::store::IgnoreMediaRetentionPolicy;
        use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
        let directory = tempfile::tempdir().unwrap();
        let settings = StorePaths {
            user_id: user_id!("@cache:example.org").to_owned(),
            sqlite_dir: directory.path().join("sqlite"),
            sqlite_cache_dir: directory.path().join("cache"),
        };
        let request = MediaRequestParameters {
            source: matrix_sdk::ruma::events::room::MediaSource::Plain(
                "mxc://example.org/existing-avatar".into(),
            ),
            format: MediaFormat::File,
        };
        let initial = matrix_sdk::Client::builder()
            .homeserver_url("http://localhost:1")
            .store_config(open(&settings, &[19; 32]).await.unwrap())
            .build()
            .await
            .unwrap();
        initial
            .media_store()
            .lock()
            .await
            .unwrap()
            .add_media_content(
                &request,
                b"existing normalized cache".to_vec(),
                IgnoreMediaRetentionPolicy::Yes,
            )
            .await
            .unwrap();
        initial.media_store().close().await.unwrap();
        drop(initial);
        let config = open(&settings, &[19; 32]).await.unwrap();
        let client = matrix_sdk::Client::builder()
            .homeserver_url("http://localhost:1")
            .store_config(config)
            .build()
            .await
            .unwrap();
        let cached = client
            .media_store()
            .lock()
            .await
            .unwrap()
            .get_media_content(&request)
            .await
            .unwrap();
        assert_eq!(cached.as_deref(), Some(b"existing normalized cache".as_slice()));
        assert!(has_encrypted_account_data(directory.path(), None).unwrap());
        client.media_store().close().await.unwrap();
    }

    #[test]
    fn encrypted_store_probe_fails_closed_for_malformed_databases_without_writing() {
        let directory = tempfile::tempdir().unwrap();
        assert!(!has_encrypted_account_data(directory.path(), None).unwrap());
        std::fs::create_dir(directory.path().join("sqlite")).unwrap();
        let database = directory.path().join("sqlite/matrix-sdk-crypto.sqlite3");
        std::fs::write(&database, b"malformed crypto database").unwrap();
        assert!(has_encrypted_account_data(directory.path(), None).is_err());
        assert_eq!(std::fs::read(&database).unwrap(), b"malformed crypto database");
    }
}

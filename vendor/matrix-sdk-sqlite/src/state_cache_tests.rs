// Licensed under the Apache License, Version 2.0.
//! SDK-oracle checks for the Ode-only custom-value codec and state cutover.

use matrix_sdk_base::store::SerializableEventContent;
use ruma::events::room::message::RoomMessageEventContent;
use ruma::{event_id, room_id};

use super::*;

const CANARY: &[u8] = b"ode-custom-value-sensitive-fixture-canary";

fn assert_no_plaintext(directory: &Path, canaries: &[&[u8]]) {
    assert!(directory.join(DATABASE_NAME).is_file());
    for entry in std::fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        if !entry.file_type().unwrap().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let bytes = match std::fs::read(entry.path()) {
            Ok(bytes) => bytes,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound &&
                    matches!(
                        name.as_str(),
                        "matrix-sdk-state.sqlite3-wal" | "matrix-sdk-state.sqlite3-shm"
                    ) =>
            {
                continue;
            },
            Err(error) => panic!("could not inspect synthetic state-store file: {error}"),
        };
        for canary in canaries {
            assert!(!bytes.windows(canary.len()).any(|value| value == *canary));
        }
    }
}

#[tokio::test]
async fn ode_cache_custom_values_preserve_return_bytes_in_plain_and_keyed_stores() {
    let key = [39; 32];
    for key in [None, Some(key.as_slice())] {
        let directory = tempfile::tempdir().unwrap();
        let store = SqliteStateStore::open_with_key(directory.path(), key).await.unwrap();
        assert_eq!(store.get_custom_value(b"fixture").await.unwrap(), None);
        assert_eq!(store.set_custom_value(b"fixture", CANARY.to_vec()).await.unwrap(), None);
        assert_eq!(store.get_custom_value(b"fixture").await.unwrap().as_deref(), Some(CANARY));
        let raw = store
            .read()
            .await
            .unwrap()
            .get_kv_blob(store.encode_custom_key(b"fixture"))
            .await
            .unwrap()
            .unwrap();
        if key.is_some() {
            assert_ne!(raw.as_slice(), CANARY);
            assert_no_plaintext(directory.path(), &[CANARY]);
        } else {
            assert_eq!(raw, CANARY);
        }
        assert_eq!(
            store
                .set_custom_value(b"fixture", b"second".to_vec())
                .await
                .unwrap()
                .as_deref(),
            Some(CANARY)
        );
        store
            .set_custom_value_no_read(b"fixture", b"third".to_vec())
            .await
            .unwrap();
        store.close().await.unwrap();
        let restored = SqliteStateStore::open_with_key(directory.path(), key).await.unwrap();
        assert_eq!(restored.get_custom_value(b"fixture").await.unwrap(), Some(b"third".to_vec()));
        assert_eq!(
            restored.remove_custom_value(b"fixture").await.unwrap(),
            Some(b"third".to_vec())
        );
        assert_eq!(restored.remove_custom_value(b"fixture").await.unwrap(), None);
        restored.close().await.unwrap();
    }
}

#[tokio::test]
async fn ode_cache_corrupt_custom_values_are_not_overwritten_or_deleted() {
    let directory = tempfile::tempdir().unwrap();
    let store = SqliteStateStore::open_with_key(directory.path(), Some(&[41; 32]))
        .await
        .unwrap();
    let raw = b"not-an-encrypted-record".to_vec();
    store
        .write()
        .await
        .unwrap()
        .set_kv_blob(store.encode_custom_key(b"fixture"), raw.clone())
        .await
        .unwrap();
    assert!(store.get_custom_value(b"fixture").await.is_err());
    assert!(store.set_custom_value(b"fixture", b"replacement".to_vec()).await.is_err());
    assert!(store.remove_custom_value(b"fixture").await.is_err());
    assert_eq!(
        store
            .read()
            .await
            .unwrap()
            .get_kv_blob(store.encode_custom_key(b"fixture"))
            .await
            .unwrap(),
        Some(raw)
    );
    store.close().await.unwrap();
}

fn message(body: &str) -> QueuedRequestKind {
    SerializableEventContent::new(&RoomMessageEventContent::text_plain(body).into())
        .unwrap()
        .into()
}

fn request_snapshot(requests: Vec<QueuedRequest>) -> Vec<serde_json::Value> {
    requests
        .into_iter()
        .map(|request| {
            serde_json::json!({
                "id": request.transaction_id,
                "content": request.kind,
                "error": request.error,
                "priority": request.priority,
                "created_at": request.created_at,
            })
        })
        .collect()
}

fn dependent_snapshot(requests: Vec<DependentQueuedRequest>) -> Vec<serde_json::Value> {
    requests
        .into_iter()
        .map(|request| {
            serde_json::json!({
                "id": request.own_transaction_id,
                "parent": request.parent_transaction_id,
                "parent_key": request.parent_key,
                "content": request.kind,
                "created_at": request.created_at,
            })
        })
        .collect()
}

#[tokio::test]
async fn ode_cache_state_conversion_preserves_sync_custom_values_and_durable_queue_order() {
    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let store = SqliteStateStore::open(source.path(), None).await.unwrap();
    let room = room_id!("!queued:example.invalid");
    store.set_custom_value(b"private-fixture", CANARY.to_vec()).await.unwrap();
    store
        .set_kv_data(
            StateStoreDataKey::SyncToken,
            StateStoreDataValue::SyncToken("preserved-sync-token".into()),
        )
        .await
        .unwrap();
    for (id, priority, time) in [
        ("second-name", 3, 7u32),
        ("first-name", 3, 5),
        ("urgent", 8, 11),
    ] {
        store
            .save_send_queue_request(
                room,
                id.into(),
                MilliSecondsSinceUnixEpoch(time.into()),
                message(&format!("sensitive queued message {id}")),
                priority,
            )
            .await
            .unwrap();
    }
    store
        .update_send_queue_request_status(
            room,
            &OwnedTransactionId::from("first-name"),
            Some(QueueWedgeError::GenericApiError { msg: "preserve this private error".into() }),
        )
        .await
        .unwrap();
    for (id, time) in [("dependent-second", 13u32), ("dependent-first", 12)] {
        store
            .save_dependent_queued_request(
                room,
                &OwnedTransactionId::from("second-name"),
                ChildTransactionId::from(id.to_owned()),
                MilliSecondsSinceUnixEpoch(time.into()),
                DependentQueuedRequestKind::ReactEvent { key: "private-reaction".into() },
            )
            .await
            .unwrap();
    }
    store
        .mark_dependent_queued_requests_as_ready(
            room,
            &OwnedTransactionId::from("second-name"),
            SentRequestKey::Event {
                event_id: event_id!("$already-sent").to_owned(),
                event: Raw::new(&RoomMessageEventContent::text_plain("sent parent").into())
                    .unwrap(),
                event_type: "m.room.message".into(),
            },
        )
        .await
        .unwrap();
    let queue = request_snapshot(store.load_send_queue_requests(room).await.unwrap());
    let dependents = dependent_snapshot(store.load_dependent_queued_requests(room).await.unwrap());
    store.close().await.unwrap();

    let database = source.path().join(DATABASE_NAME);
    let original = std::fs::read(&database).unwrap();
    crate::create_encrypted_cache(
        crate::CacheStoreKind::State,
        Some(&database),
        &target.path().join(DATABASE_NAME),
        &[43; 32],
    )
    .unwrap();
    assert_eq!(std::fs::read(database).unwrap(), original, "source database must remain unchanged");

    let restored = SqliteStateStore::open_with_key(target.path(), Some(&[43; 32]))
        .await
        .unwrap();
    assert_eq!(
        restored.get_custom_value(b"private-fixture").await.unwrap().as_deref(),
        Some(CANARY)
    );
    assert!(matches!(
        restored.get_kv_data(StateStoreDataKey::SyncToken).await.unwrap(),
        Some(StateStoreDataValue::SyncToken(value)) if value == "preserved-sync-token"
    ));
    assert_eq!(request_snapshot(restored.load_send_queue_requests(room).await.unwrap()), queue);
    assert_eq!(
        dependent_snapshot(restored.load_dependent_queued_requests(room).await.unwrap()),
        dependents
    );
    assert_eq!(restored.load_rooms_with_unsent_requests().await.unwrap(), vec![room.to_owned()]);
    restored.close().await.unwrap();
    assert_no_plaintext(target.path(), &[
        CANARY,
        b"sensitive queued message",
        b"preserved-sync-token",
        b"private-reaction",
    ]);
}

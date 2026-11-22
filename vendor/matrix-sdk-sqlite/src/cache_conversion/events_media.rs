//! Pinned event/media schema and codecs for Ode's one-time plaintext conversion.
//!
//! These definitions describe the final 0.19.1 schemas, not a replay of upstream
//! migrations: several historical migrations intentionally discard cache data.
use super::{Column, StorePlan, Table};

const KV: Table = Table {
    name: "kv",
    create_sql: "CREATE TABLE kv (key TEXT PRIMARY KEY NOT NULL, value BLOB NOT NULL)",
    rowid: true,
    columns: &[("key", Column::Keep), ("value", Column::Keep)],
};

const LEASE_LOCKS: Table = Table {
    name: "lease_locks",
    create_sql: "CREATE TABLE lease_locks (key TEXT PRIMARY KEY NOT NULL, holder TEXT NOT NULL, expiration REAL NOT NULL, generation INTEGER NOT NULL DEFAULT 1)",
    rowid: true,
    columns: &[
        ("key", Column::Keep),
        ("holder", Column::Keep),
        ("expiration", Column::Keep),
        ("generation", Column::Keep),
    ],
};

pub(super) fn event_plan() -> &'static StorePlan {
    &StorePlan {
        version: 18,
        allowed_kv: &["version"],
        tables: &[
            KV,
            LEASE_LOCKS,
            Table {
                name: "linked_chunks",
                create_sql: "CREATE TABLE linked_chunks (linked_chunk_id BLOB NOT NULL, id INTEGER NOT NULL, previous INTEGER, next INTEGER, type TEXT CHECK(type IN ('E', 'G')) NOT NULL, PRIMARY KEY (linked_chunk_id, id)) WITHOUT ROWID",
                rowid: false,
                columns: &[
                    ("linked_chunk_id", Column::Hash("linked_chunks")),
                    ("id", Column::Keep),
                    ("previous", Column::Keep),
                    ("next", Column::Keep),
                    ("type", Column::Keep),
                ],
            },
            Table {
                name: "event_chunks",
                create_sql: "CREATE TABLE event_chunks (linked_chunk_id BLOB NOT NULL, chunk_id INTEGER NOT NULL, event_id BLOB NOT NULL, position INTEGER NOT NULL, PRIMARY KEY (linked_chunk_id, chunk_id, position), UNIQUE (linked_chunk_id, event_id), FOREIGN KEY (linked_chunk_id, chunk_id) REFERENCES linked_chunks(linked_chunk_id, id) ON DELETE CASCADE) WITHOUT ROWID",
                rowid: false,
                columns: &[
                    ("linked_chunk_id", Column::Hash("linked_chunks")),
                    ("chunk_id", Column::Keep),
                    ("event_id", Column::Hash("events")),
                    ("position", Column::Keep),
                ],
            },
            Table {
                name: "gap_chunks",
                create_sql: "CREATE TABLE gap_chunks (linked_chunk_id BLOB NOT NULL, chunk_id INTEGER NOT NULL, prev_token BLOB NOT NULL, PRIMARY KEY (linked_chunk_id, chunk_id), FOREIGN KEY (chunk_id, linked_chunk_id) REFERENCES linked_chunks(id, linked_chunk_id) ON DELETE CASCADE) WITHOUT ROWID",
                rowid: false,
                columns: &[
                    ("linked_chunk_id", Column::Hash("linked_chunks")),
                    ("chunk_id", Column::Keep),
                    ("prev_token", Column::Encrypt),
                ],
            },
            Table {
                name: "events",
                create_sql: "CREATE TABLE events (room_id BLOB NOT NULL, event_id BLOB NOT NULL, event_type BLOB NOT NULL, session_id BLOB, content BLOB NOT NULL, relates_to BLOB, rel_type BLOB, PRIMARY KEY (event_id)) WITHOUT ROWID",
                rowid: false,
                columns: &[
                    ("room_id", Column::Hash("events")),
                    ("event_id", Column::Hash("events")),
                    ("event_type", Column::Hash("events")),
                    ("session_id", Column::NullableHash("events")),
                    ("content", Column::Encrypt),
                    ("relates_to", Column::NullableHash("events")),
                    ("rel_type", Column::Keep),
                ],
            },
            Table {
                name: "threads",
                create_sql: "CREATE TABLE threads (linked_chunk_id BLOB NOT NULL, room_id BLOB NOT NULL, event_id BLOB NOT NULL, info BLOB NOT NULL, PRIMARY KEY (linked_chunk_id, room_id)) WITHOUT ROWID",
                rowid: false,
                columns: &[
                    ("linked_chunk_id", Column::Hash("linked_chunks")),
                    ("room_id", Column::Hash("events")),
                    // Unlike events.event_id, this is a recoverable value: the
                    // SDK decodes it to reconstruct LinkedChunkId::Thread.
                    ("event_id", Column::Encrypt),
                    ("info", Column::Encrypt),
                ],
            },
        ],
        indices: &[
            "CREATE INDEX relates_to_idx ON events (room_id, relates_to)",
            "CREATE INDEX relates_to_rel_type_idx ON events (room_id, relates_to, rel_type)",
            "CREATE INDEX event_type_index ON events (room_id, event_type, session_id)",
            "CREATE INDEX event_chunks_event_id_idx ON event_chunks (event_id)",
        ],
    }
}

pub(super) fn media_plan() -> &'static StorePlan {
    &StorePlan {
        version: 2,
        allowed_kv: &[
            "version",
            "media_retention_policy",
            "last_media_cleanup_time",
        ],
        tables: &[KV, LEASE_LOCKS, Table {
            name: "media",
            create_sql: "CREATE TABLE media (uri BLOB NOT NULL, format BLOB NOT NULL, data BLOB NOT NULL, last_access INTEGER NOT NULL, ignore_policy BOOLEAN NOT NULL DEFAULT FALSE, PRIMARY KEY (uri, format))",
            rowid: true,
            columns: &[
                ("uri", Column::Hash("media")),
                ("format", Column::Hash("media")),
                ("data", Column::Encrypt),
                ("last_access", Column::Keep),
                ("ignore_policy", Column::Keep),
            ],
        }],
        indices: &[],
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    use matrix_sdk_base::deserialized_responses::TimelineEvent;
    use matrix_sdk_base::event_cache::store::EventCacheStore;
    use matrix_sdk_base::event_cache::store::integration_tests::make_test_event_with_event_id;
    use matrix_sdk_base::event_cache::{Event, Gap};
    use matrix_sdk_base::linked_chunk::{
        ChunkContent,
        ChunkIdentifier as CId,
        LinkedChunkId,
        Position,
        RawChunk,
        Update,
    };
    use matrix_sdk_base::media::store::{
        IgnoreMediaRetentionPolicy,
        MediaRetentionPolicy,
        MediaStore,
        MediaStoreInner,
    };
    use matrix_sdk_base::media::{MediaFormat, MediaRequestParameters};
    use matrix_sdk_test::event_factory::EventFactory;
    use ruma::events::room::MediaSource;
    use ruma::{event_id, mxc_uri, room_id};
    use rusqlite::Connection;
    use serde_json::{Value, json};

    use super::super::{CacheStoreKind, create_encrypted_cache};
    use crate::{SqliteEventCacheStore, SqliteMediaStore};

    const KEY: [u8; 32] = [81; 32];
    const CANARY: &str = "ode-private-conversion-event-media-canary";

    fn checkpoint(path: &Path) {
        let connection = Connection::open(path).unwrap();
        connection.busy_timeout(Duration::from_secs(2)).unwrap();
        connection.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    }

    fn chunks(chunks: Vec<RawChunk<Event, Gap>>) -> Value {
        Value::Array(
            chunks
                .into_iter()
                .map(|chunk| {
                    let content = match chunk.content {
                        ChunkContent::Items(events) => json!({"events": events}),
                        ChunkContent::Gap(gap) => json!({"gap": gap.token}),
                    };
                    json!({
                        "id":chunk.identifier.index(),
                        "previous":chunk.previous.map(|id|id.index()),
                        "next":chunk.next.map(|id|id.index()),
                        "content":content,
                    })
                })
                .collect(),
        )
    }

    fn assert_no_canary(path: &Path, needles: &[&[u8]]) {
        for entry in std::fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            if !entry.file_type().unwrap().is_file() {
                continue;
            }
            let bytes = match std::fs::read(entry.path()) {
                Ok(bytes) => bytes,
                // SQLite may remove an already-closed sidecar between the directory listing
                // and this read. The main database is never an optional observation.
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound &&
                        matches!(
                            entry.path().extension().and_then(|s| s.to_str()),
                            Some("sqlite3-wal" | "sqlite3-shm")
                        ) =>
                {
                    continue;
                },
                Err(error) => panic!("could not inspect converted fixture: {error}"),
            };
            for needle in needles {
                assert!(!bytes.windows(needle.len()).any(|part| part == *needle));
            }
        }
    }

    #[tokio::test]
    async fn event_conversion_preserves_decrypted_history_relations_gaps_and_threads() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let room = room_id!("!conversion-private-room:example.org");
        let root = event_id!("$conversion-private-root");
        let reaction_id = event_id!("$conversion-private-reaction");
        let thread_id = event_id!("$conversion-private-thread");
        let detached_id = event_id!("$conversion-private-detached");
        let store = SqliteEventCacheStore::open(source.path(), None).await.unwrap();
        let event = make_test_event_with_event_id(room, CANARY, Some(root));
        let reaction = TimelineEvent::from_plaintext(
            EventFactory::new()
                .room(room)
                .sender(ruma::user_id!("@alice:example.org"))
                .reaction(root, "👍")
                .event_id(reaction_id)
                .into_raw(),
        );
        store
            .handle_linked_chunk_updates(LinkedChunkId::Room(room), vec![
                Update::NewItemsChunk { previous: None, new: CId::new(0), next: None },
                Update::PushItems {
                    at: Position::new(CId::new(0), 0),
                    items: vec![event, reaction],
                },
                Update::NewGapChunk {
                    previous: Some(CId::new(0)),
                    new: CId::new(1),
                    next: None,
                    gap: Gap { token: format!("private-gap-{CANARY}") },
                },
            ])
            .await
            .unwrap();
        store.load_thread_info(room, thread_id).await.unwrap();
        store
            .handle_linked_chunk_updates(LinkedChunkId::Thread(room, thread_id), vec![
                Update::NewItemsChunk { previous: None, new: CId::new(0), next: None },
                Update::PushItems {
                    at: Position::new(CId::new(0), 0),
                    items: vec![make_test_event_with_event_id(
                        room,
                        "private thread reply",
                        Some(thread_id),
                    )],
                },
            ])
            .await
            .unwrap();
        store
            .save_event(
                room,
                make_test_event_with_event_id(room, "private detached event", Some(detached_id)),
            )
            .await
            .unwrap();
        let room_before = chunks(store.load_all_chunks(LinkedChunkId::Room(room)).await.unwrap());
        let thread_before = chunks(
            store
                .load_all_chunks(LinkedChunkId::Thread(room, thread_id))
                .await
                .unwrap(),
        );
        let info_before =
            serde_json::to_value(store.load_thread_info(room, thread_id).await.unwrap()).unwrap();
        let detached_before =
            serde_json::to_value(store.find_event(room, detached_id).await.unwrap()).unwrap();
        store.close().await.unwrap();
        drop(store);

        let source_db = source.path().join("matrix-sdk-event-cache.sqlite3");
        let target_db = target.path().join("matrix-sdk-event-cache.sqlite3");
        checkpoint(&source_db);
        let original = std::fs::read(&source_db).unwrap();
        create_encrypted_cache(CacheStoreKind::Events, Some(&source_db), &target_db, &KEY).unwrap();
        assert_eq!(std::fs::read(&source_db).unwrap(), original);
        assert_no_canary(target.path(), &[
            CANARY.as_bytes(),
            room.as_bytes(),
            root.as_bytes(),
            thread_id.as_bytes(),
        ]);

        let keyed = SqliteEventCacheStore::open_with_key(target.path(), Some(&KEY))
            .await
            .unwrap();
        assert_eq!(
            chunks(keyed.load_all_chunks(LinkedChunkId::Room(room)).await.unwrap()),
            room_before
        );
        assert_eq!(
            chunks(
                keyed
                    .load_all_chunks(LinkedChunkId::Thread(room, thread_id))
                    .await
                    .unwrap()
            ),
            thread_before
        );
        assert_eq!(
            serde_json::to_value(keyed.load_thread_info(room, thread_id).await.unwrap()).unwrap(),
            info_before
        );
        assert_eq!(
            serde_json::to_value(keyed.find_event(room, detached_id).await.unwrap()).unwrap(),
            detached_before
        );
        let relations = keyed.find_event_relations(room, root, None).await.unwrap();
        assert_eq!(relations.len(), 1);
        assert_eq!(relations[0].0.event_id(), Some(reaction_id));
        assert_eq!(relations[0].1, Some(Position::new(CId::new(0), 1)));
        // Decrypted entries retain their session lookup, while the ordinary reaction has NULL.
        assert!(
            !keyed
                .get_room_events(room, None, Some("mysessionid9"))
                .await
                .unwrap()
                .is_empty()
        );
        keyed.close().await.unwrap();
        drop(keyed);
    }

    fn media_metadata(path: &Path) -> (Vec<(i64, i64)>, Vec<(String, Vec<u8>)>) {
        let connection =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let media = connection
            .prepare("SELECT last_access,ignore_policy FROM media ORDER BY rowid")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let kv = connection.prepare("SELECT key,value FROM kv WHERE key NOT IN ('cipher','ode_cache_format') ORDER BY key")
            .unwrap().query_map([],|row|Ok((row.get(0)?,row.get(1)?))).unwrap()
            .collect::<Result<_,_>>().unwrap();
        (media, kv)
    }

    #[tokio::test]
    async fn media_conversion_preserves_pending_upload_bytes_access_times_and_retention() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let request = MediaRequestParameters {
            source: MediaSource::Plain(
                mxc_uri!("mxc://example.org/private-conversion-media").to_owned(),
            ),
            format: MediaFormat::File,
        };
        let protected = MediaRequestParameters {
            source: MediaSource::Plain(
                mxc_uri!("mxc://example.org/private-pending-upload").to_owned(),
            ),
            format: MediaFormat::File,
        };
        let policy = MediaRetentionPolicy::default()
            .with_max_file_size(Some(1024 * 1024))
            .with_max_cache_size(None)
            .with_last_access_expiry(None)
            .with_cleanup_frequency(None);
        let access = SystemTime::UNIX_EPOCH + Duration::from_secs(1234);
        let store = SqliteMediaStore::open(source.path(), None).await.unwrap();
        store.set_media_retention_policy(policy).await.unwrap();
        store
            .add_media_content_inner(
                &request,
                CANARY.as_bytes().to_vec(),
                access,
                policy,
                IgnoreMediaRetentionPolicy::No,
            )
            .await
            .unwrap();
        let upload = format!("pending-upload-{CANARY}").into_bytes();
        store
            .add_media_content_inner(
                &protected,
                upload.clone(),
                access + Duration::from_secs(12),
                policy,
                IgnoreMediaRetentionPolicy::Yes,
            )
            .await
            .unwrap();
        store.clean_inner(policy, access + Duration::from_secs(20)).await.unwrap();
        let cleanup_before = store.last_media_cleanup_time_inner().await.unwrap();
        assert_eq!(cleanup_before, Some(access + Duration::from_secs(20)));
        store.close().await.unwrap();
        drop(store);
        let source_db = source.path().join("matrix-sdk-media.sqlite3");
        let target_db = target.path().join("matrix-sdk-media.sqlite3");
        checkpoint(&source_db);
        let original = std::fs::read(&source_db).unwrap();
        let metadata = media_metadata(&source_db);
        assert_eq!(metadata.0, vec![(1234, 0), (1246, 1)]);
        create_encrypted_cache(CacheStoreKind::Media, Some(&source_db), &target_db, &KEY).unwrap();
        assert_eq!(std::fs::read(&source_db).unwrap(), original);
        assert_eq!(media_metadata(&target_db), metadata);
        assert_no_canary(target.path(), &[
            CANARY.as_bytes(),
            b"private-conversion-media",
            b"private-pending-upload",
        ]);
        let keyed = SqliteMediaStore::open_with_key(target.path(), Some(&KEY)).await.unwrap();
        assert_eq!(keyed.media_retention_policy(), policy);
        assert_eq!(keyed.last_media_cleanup_time_inner().await.unwrap(), cleanup_before);
        assert_eq!(
            keyed.get_media_content(&request).await.unwrap(),
            Some(CANARY.as_bytes().to_vec())
        );
        assert_eq!(keyed.get_media_content(&protected).await.unwrap(), Some(upload.clone()));
        // A restrictive policy must still retain the upload protection after conversion.
        let restrictive = policy.with_max_file_size(Some(1));
        keyed
            .clean_inner(restrictive, access + Duration::from_secs(30))
            .await
            .unwrap();
        assert_eq!(keyed.get_media_content(&request).await.unwrap(), None);
        assert_eq!(keyed.get_media_content(&protected).await.unwrap(), Some(upload));
        keyed.close().await.unwrap();
        drop(keyed);
    }
}

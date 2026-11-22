//! Canonical encrypted event/media schemas and protected fields.
//! These definitions initialize and validate the existing Ode format without replaying migrations.
use super::{Column, StoreSchema, Table};

const KV: Table = Table {
    name: "kv",
    create_sql: "CREATE TABLE kv (key TEXT PRIMARY KEY NOT NULL, value BLOB NOT NULL)",
    rowid: true,
    columns: &[("key", Column::Metadata), ("value", Column::Metadata)],
};

const LEASE_LOCKS: Table = Table {
    name: "lease_locks",
    create_sql: "CREATE TABLE lease_locks (key TEXT PRIMARY KEY NOT NULL, holder TEXT NOT NULL, expiration REAL NOT NULL, generation INTEGER NOT NULL DEFAULT 1)",
    rowid: true,
    columns: &[
        ("key", Column::Metadata),
        ("holder", Column::Metadata),
        ("expiration", Column::Metadata),
        ("generation", Column::Metadata),
    ],
};

pub(super) fn event_schema() -> &'static StoreSchema {
    &StoreSchema {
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
                    ("linked_chunk_id", Column::Metadata),
                    ("id", Column::Metadata),
                    ("previous", Column::Metadata),
                    ("next", Column::Metadata),
                    ("type", Column::Metadata),
                ],
            },
            Table {
                name: "event_chunks",
                create_sql: "CREATE TABLE event_chunks (linked_chunk_id BLOB NOT NULL, chunk_id INTEGER NOT NULL, event_id BLOB NOT NULL, position INTEGER NOT NULL, PRIMARY KEY (linked_chunk_id, chunk_id, position), UNIQUE (linked_chunk_id, event_id), FOREIGN KEY (linked_chunk_id, chunk_id) REFERENCES linked_chunks(linked_chunk_id, id) ON DELETE CASCADE) WITHOUT ROWID",
                rowid: false,
                columns: &[
                    ("linked_chunk_id", Column::Metadata),
                    ("chunk_id", Column::Metadata),
                    ("event_id", Column::Metadata),
                    ("position", Column::Metadata),
                ],
            },
            Table {
                name: "gap_chunks",
                create_sql: "CREATE TABLE gap_chunks (linked_chunk_id BLOB NOT NULL, chunk_id INTEGER NOT NULL, prev_token BLOB NOT NULL, PRIMARY KEY (linked_chunk_id, chunk_id), FOREIGN KEY (chunk_id, linked_chunk_id) REFERENCES linked_chunks(id, linked_chunk_id) ON DELETE CASCADE) WITHOUT ROWID",
                rowid: false,
                columns: &[
                    ("linked_chunk_id", Column::Metadata),
                    ("chunk_id", Column::Metadata),
                    ("prev_token", Column::Encrypted),
                ],
            },
            Table {
                name: "events",
                create_sql: "CREATE TABLE events (room_id BLOB NOT NULL, event_id BLOB NOT NULL, event_type BLOB NOT NULL, session_id BLOB, content BLOB NOT NULL, relates_to BLOB, rel_type BLOB, PRIMARY KEY (event_id)) WITHOUT ROWID",
                rowid: false,
                columns: &[
                    ("room_id", Column::Metadata),
                    ("event_id", Column::Metadata),
                    ("event_type", Column::Metadata),
                    ("session_id", Column::Metadata),
                    ("content", Column::Encrypted),
                    ("relates_to", Column::Metadata),
                    ("rel_type", Column::Metadata),
                ],
            },
            Table {
                name: "threads",
                create_sql: "CREATE TABLE threads (linked_chunk_id BLOB NOT NULL, room_id BLOB NOT NULL, event_id BLOB NOT NULL, info BLOB NOT NULL, PRIMARY KEY (linked_chunk_id, room_id)) WITHOUT ROWID",
                rowid: false,
                columns: &[
                    ("linked_chunk_id", Column::Metadata),
                    ("room_id", Column::Metadata),
                    // Unlike events.event_id, this is a recoverable value: the
                    // SDK decodes it to reconstruct LinkedChunkId::Thread.
                    ("event_id", Column::Encrypted),
                    ("info", Column::Encrypted),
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

pub(super) fn media_schema() -> &'static StoreSchema {
    &StoreSchema {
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
                ("uri", Column::Metadata),
                ("format", Column::Metadata),
                ("data", Column::Encrypted),
                ("last_access", Column::Metadata),
                ("ignore_policy", Column::Metadata),
            ],
        }],
        indices: &[],
    }
}

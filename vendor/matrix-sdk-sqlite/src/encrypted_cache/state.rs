// Licensed under the Apache License, Version 2.0.
//! Canonical state-store v16 schema and protected fields for encrypted initialization/preflight.
//! These definitions validate the current wire format; they do not import prior stores.

use super::{Column, StoreSchema, Table};

pub(super) fn schema() -> &'static StoreSchema {
    &StoreSchema {
        version: 16,
        allowed_kv: &["version"],
        indices: &[
            "CREATE INDEX room_info_room_id_state ON room_info (room_id, state)",
            "CREATE INDEX state_event_room_id_event_type_stripped_event_id ON state_event (room_id, event_type, stripped, event_id)",
            "CREATE INDEX member_room_id_membership ON member (room_id, membership)",
            "CREATE INDEX receipt_room_id_receipt_type_thread_id_event_id ON receipt (room_id, receipt_type, thread, event_id)",
        ],
        tables: &[
            Table {
                rowid: true,
                name: "kv",
                create_sql: "CREATE TABLE kv (key TEXT PRIMARY KEY NOT NULL, value BLOB NOT NULL)",
                columns: &[("key", Column::Metadata), ("value", Column::Metadata)],
            },
            Table {
                rowid: true,
                name: "kv_blob",
                create_sql: "CREATE TABLE kv_blob (key BLOB PRIMARY KEY NOT NULL, value BLOB NOT NULL)",
                // The Ode-gated custom-value APIs use the same record codec
                // as every other protected kv_blob value.
                columns: &[("key", Column::Metadata), ("value", Column::Encrypted)],
            },
            Table {
                rowid: true,
                name: "room_info",
                create_sql: "CREATE TABLE room_info (room_id BLOB PRIMARY KEY NOT NULL, state BLOB NOT NULL, data BLOB NOT NULL)",
                columns: &[
                    ("room_id", Column::Metadata),
                    ("state", Column::Metadata),
                    ("data", Column::Encrypted),
                ],
            },
            Table {
                rowid: true,
                name: "state_event",
                create_sql: "CREATE TABLE state_event (room_id BLOB NOT NULL, event_type BLOB NOT NULL, state_key BLOB NOT NULL, stripped BOOLEAN NOT NULL, event_id BLOB, data BLOB NOT NULL, PRIMARY KEY (room_id, event_type, state_key))",
                columns: &[
                    ("room_id", Column::Metadata),
                    ("event_type", Column::Metadata),
                    ("state_key", Column::Metadata),
                    ("stripped", Column::Metadata),
                    ("event_id", Column::Metadata),
                    ("data", Column::Encrypted),
                ],
            },
            Table {
                rowid: true,
                name: "global_account_data",
                create_sql: "CREATE TABLE global_account_data (event_type BLOB PRIMARY KEY NOT NULL, data BLOB NOT NULL)",
                columns: &[
                    ("event_type", Column::Metadata),
                    ("data", Column::Encrypted),
                ],
            },
            Table {
                rowid: true,
                name: "room_account_data",
                create_sql: "CREATE TABLE room_account_data (room_id BLOB NOT NULL, event_type BLOB NOT NULL, data BLOB NOT NULL, PRIMARY KEY (room_id, event_type))",
                columns: &[
                    ("room_id", Column::Metadata),
                    ("event_type", Column::Metadata),
                    ("data", Column::Encrypted),
                ],
            },
            Table {
                rowid: true,
                name: "member",
                create_sql: "CREATE TABLE member (room_id BLOB NOT NULL, user_id BLOB NOT NULL, membership BLOB NOT NULL, stripped BOOLEAN NOT NULL, data BLOB NOT NULL, PRIMARY KEY (room_id, user_id))",
                columns: &[
                    ("room_id", Column::Metadata),
                    ("user_id", Column::Metadata),
                    ("membership", Column::Metadata),
                    ("stripped", Column::Metadata),
                    ("data", Column::Encrypted),
                ],
            },
            Table {
                rowid: true,
                name: "profile",
                create_sql: "CREATE TABLE profile (room_id BLOB NOT NULL, user_id BLOB NOT NULL, data BLOB NOT NULL, PRIMARY KEY (room_id, user_id))",
                columns: &[
                    ("room_id", Column::Metadata),
                    ("user_id", Column::Metadata),
                    ("data", Column::Encrypted),
                ],
            },
            Table {
                rowid: true,
                name: "receipt",
                create_sql: "CREATE TABLE receipt (room_id BLOB NOT NULL, user_id BLOB NOT NULL, receipt_type BLOB NOT NULL, thread BLOB NOT NULL, event_id BLOB NOT NULL, data BLOB NOT NULL, PRIMARY KEY (room_id, user_id, receipt_type, thread))",
                columns: &[
                    ("room_id", Column::Metadata),
                    ("user_id", Column::Metadata),
                    ("receipt_type", Column::Metadata),
                    ("thread", Column::Metadata),
                    ("event_id", Column::Metadata),
                    ("data", Column::Encrypted),
                ],
            },
            Table {
                rowid: true,
                name: "display_name",
                create_sql: "CREATE TABLE display_name (room_id BLOB NOT NULL, name BLOB NOT NULL, data BLOB NOT NULL, PRIMARY KEY (room_id, name))",
                columns: &[
                    ("room_id", Column::Metadata),
                    ("name", Column::Metadata),
                    ("data", Column::Encrypted),
                ],
            },
            Table {
                rowid: true,
                name: "send_queue_events",
                create_sql: "CREATE TABLE send_queue_events (room_id BLOB NOT NULL, room_id_val BLOB NOT NULL, transaction_id BLOB NOT NULL, content BLOB NOT NULL, wedge_reason BLOB, priority INTEGER NOT NULL DEFAULT 0, created_at INTEGER DEFAULT NULL, PRIMARY KEY (room_id, transaction_id))",
                columns: &[
                    ("room_id", Column::Metadata),
                    ("room_id_val", Column::Encrypted),
                    ("transaction_id", Column::Metadata),
                    ("content", Column::Encrypted),
                    ("wedge_reason", Column::NullableEncrypted),
                    ("priority", Column::Metadata),
                    ("created_at", Column::Metadata),
                ],
            },
            Table {
                rowid: true,
                name: "dependent_send_queue_events",
                create_sql: "CREATE TABLE dependent_send_queue_events (room_id BLOB NOT NULL, parent_transaction_id BLOB NOT NULL, own_transaction_id BLOB NOT NULL, parent_key BLOB NULL, content BLOB NOT NULL, created_at INTEGER DEFAULT NULL)",
                columns: &[
                    ("room_id", Column::Metadata),
                    ("parent_transaction_id", Column::Metadata),
                    ("own_transaction_id", Column::Metadata),
                    ("parent_key", Column::NullableEncrypted),
                    ("content", Column::Encrypted),
                    ("created_at", Column::Metadata),
                ],
            },
            Table {
                rowid: true,
                name: "thread_subscriptions",
                create_sql: "CREATE TABLE thread_subscriptions (room_id BLOB NOT NULL, event_id BLOB NOT NULL, status TEXT NOT NULL, bump_stamp INTEGER, PRIMARY KEY (room_id, event_id))",
                columns: &[
                    ("room_id", Column::Metadata),
                    ("event_id", Column::Metadata),
                    ("status", Column::Metadata),
                    ("bump_stamp", Column::Metadata),
                ],
            },
            Table {
                rowid: true,
                name: "global_profiles",
                create_sql: "CREATE TABLE global_profiles (user_id BLOB PRIMARY KEY NOT NULL, profile_data BLOB NOT NULL)",
                columns: &[
                    ("user_id", Column::Metadata),
                    ("profile_data", Column::Encrypted),
                ],
            },
        ],
    }
}

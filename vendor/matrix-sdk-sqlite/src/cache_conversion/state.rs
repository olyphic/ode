// Licensed under the Apache License, Version 2.0.
//! The exact state-store v16 schema and codecs used by the owned cache cutover.
//!
//! A fresh destination avoids copying plaintext freelist pages. Keep the table
//! names used by `state_store::keys` as hash domains, including for columns
//! whose values are also used as lookup keys in a different table.

use super::{Column, StorePlan, Table};

pub(super) fn plan() -> &'static StorePlan {
    &StorePlan {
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
                columns: &[("key", Column::Keep), ("value", Column::Keep)],
            },
            Table {
                rowid: true,
                name: "kv_blob",
                create_sql: "CREATE TABLE kv_blob (key BLOB PRIMARY KEY NOT NULL, value BLOB NOT NULL)",
                // This includes custom values: the Ode-gated custom-value APIs
                // below use the same record codec as every other kv_blob value.
                columns: &[("key", Column::Hash("kv_blob")), ("value", Column::Encrypt)],
            },
            Table {
                rowid: true,
                name: "room_info",
                create_sql: "CREATE TABLE room_info (room_id BLOB PRIMARY KEY NOT NULL, state BLOB NOT NULL, data BLOB NOT NULL)",
                columns: &[
                    ("room_id", Column::Hash("room_info")),
                    ("state", Column::Hash("room_info")),
                    ("data", Column::Encrypt),
                ],
            },
            Table {
                rowid: true,
                name: "state_event",
                create_sql: "CREATE TABLE state_event (room_id BLOB NOT NULL, event_type BLOB NOT NULL, state_key BLOB NOT NULL, stripped BOOLEAN NOT NULL, event_id BLOB, data BLOB NOT NULL, PRIMARY KEY (room_id, event_type, state_key))",
                columns: &[
                    ("room_id", Column::Hash("state_event")),
                    ("event_type", Column::Hash("state_event")),
                    ("state_key", Column::Hash("state_event")),
                    ("stripped", Column::Keep),
                    ("event_id", Column::NullableHash("state_event")),
                    ("data", Column::Encrypt),
                ],
            },
            Table {
                rowid: true,
                name: "global_account_data",
                create_sql: "CREATE TABLE global_account_data (event_type BLOB PRIMARY KEY NOT NULL, data BLOB NOT NULL)",
                columns: &[
                    ("event_type", Column::Hash("global_account_data")),
                    ("data", Column::Encrypt),
                ],
            },
            Table {
                rowid: true,
                name: "room_account_data",
                create_sql: "CREATE TABLE room_account_data (room_id BLOB NOT NULL, event_type BLOB NOT NULL, data BLOB NOT NULL, PRIMARY KEY (room_id, event_type))",
                columns: &[
                    ("room_id", Column::Hash("room_account_data")),
                    ("event_type", Column::Hash("room_account_data")),
                    ("data", Column::Encrypt),
                ],
            },
            Table {
                rowid: true,
                name: "member",
                create_sql: "CREATE TABLE member (room_id BLOB NOT NULL, user_id BLOB NOT NULL, membership BLOB NOT NULL, stripped BOOLEAN NOT NULL, data BLOB NOT NULL, PRIMARY KEY (room_id, user_id))",
                columns: &[
                    ("room_id", Column::Hash("member")),
                    ("user_id", Column::Hash("member")),
                    ("membership", Column::Hash("member")),
                    ("stripped", Column::Keep),
                    ("data", Column::Encrypt),
                ],
            },
            Table {
                rowid: true,
                name: "profile",
                create_sql: "CREATE TABLE profile (room_id BLOB NOT NULL, user_id BLOB NOT NULL, data BLOB NOT NULL, PRIMARY KEY (room_id, user_id))",
                columns: &[
                    ("room_id", Column::Hash("profile")),
                    ("user_id", Column::Hash("profile")),
                    ("data", Column::Encrypt),
                ],
            },
            Table {
                rowid: true,
                name: "receipt",
                create_sql: "CREATE TABLE receipt (room_id BLOB NOT NULL, user_id BLOB NOT NULL, receipt_type BLOB NOT NULL, thread BLOB NOT NULL, event_id BLOB NOT NULL, data BLOB NOT NULL, PRIMARY KEY (room_id, user_id, receipt_type, thread))",
                columns: &[
                    ("room_id", Column::Hash("receipt")),
                    ("user_id", Column::Hash("receipt")),
                    ("receipt_type", Column::Hash("receipt")),
                    ("thread", Column::Hash("receipt")),
                    ("event_id", Column::Hash("receipt")),
                    ("data", Column::Encrypt),
                ],
            },
            Table {
                rowid: true,
                name: "display_name",
                create_sql: "CREATE TABLE display_name (room_id BLOB NOT NULL, name BLOB NOT NULL, data BLOB NOT NULL, PRIMARY KEY (room_id, name))",
                columns: &[
                    ("room_id", Column::Hash("display_name")),
                    ("name", Column::Hash("display_name")),
                    ("data", Column::Encrypt),
                ],
            },
            Table {
                rowid: true,
                name: "send_queue_events",
                create_sql: "CREATE TABLE send_queue_events (room_id BLOB NOT NULL, room_id_val BLOB NOT NULL, transaction_id BLOB NOT NULL, content BLOB NOT NULL, wedge_reason BLOB, priority INTEGER NOT NULL DEFAULT 0, created_at INTEGER DEFAULT NULL, PRIMARY KEY (room_id, transaction_id))",
                columns: &[
                    ("room_id", Column::Hash("send_queue_events")),
                    ("room_id_val", Column::Encrypt),
                    ("transaction_id", Column::Keep),
                    ("content", Column::Encrypt),
                    ("wedge_reason", Column::NullableEncrypt),
                    ("priority", Column::Keep),
                    ("created_at", Column::Keep),
                ],
            },
            Table {
                rowid: true,
                name: "dependent_send_queue_events",
                create_sql: "CREATE TABLE dependent_send_queue_events (room_id BLOB NOT NULL, parent_transaction_id BLOB NOT NULL, own_transaction_id BLOB NOT NULL, parent_key BLOB NULL, content BLOB NOT NULL, created_at INTEGER DEFAULT NULL)",
                columns: &[
                    ("room_id", Column::Hash("dependent_send_queue_events")),
                    ("parent_transaction_id", Column::Keep),
                    ("own_transaction_id", Column::Keep),
                    ("parent_key", Column::NullableEncrypt),
                    ("content", Column::Encrypt),
                    ("created_at", Column::Keep),
                ],
            },
            Table {
                rowid: true,
                name: "thread_subscriptions",
                create_sql: "CREATE TABLE thread_subscriptions (room_id BLOB NOT NULL, event_id BLOB NOT NULL, status TEXT NOT NULL, bump_stamp INTEGER, PRIMARY KEY (room_id, event_id))",
                columns: &[
                    ("room_id", Column::Hash("thread_subscriptions")),
                    ("event_id", Column::Hash("thread_subscriptions")),
                    ("status", Column::Keep),
                    ("bump_stamp", Column::Keep),
                ],
            },
            Table {
                rowid: true,
                name: "global_profiles",
                create_sql: "CREATE TABLE global_profiles (user_id BLOB PRIMARY KEY NOT NULL, profile_data BLOB NOT NULL)",
                columns: &[
                    ("user_id", Column::Hash("global_profiles")),
                    ("profile_data", Column::Encrypt),
                ],
            },
        ],
    }
}

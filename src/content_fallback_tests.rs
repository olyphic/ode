//! Production decoder, relation handling and native-model projection of unsupported inputs.
use matrix_sdk::ruma::event_id;
use matrix_sdk::ruma::serde::Raw;
use serde_json::{Value, json};

use super::*;
use crate::backend::model::{ContentNoticeKind, Snapshot, ViewKey};
use crate::backend::runtime::tests::{ReactionFixture, reaction_fixture};

const PRIVATE: &str = "PRIVATE_EXT_FIELD_MUST_NOT_RENDER";

fn event(kind: &str, id: &str, content: Value) -> Value {
    json!({"type":kind,"event_id":id,"sender":"@alice:example.org","origin_server_ts":7,"content":content})
}

fn timeline(value: Value) -> TimelineEvent {
    TimelineEvent::from_plaintext(Raw::from_json(serde_json::value::to_raw_value(&value).unwrap()))
}

async fn project(fixture: &ReactionFixture, values: Vec<Value>, thread: Option<&str>) -> Snapshot {
    let room = fixture.client.get_room(&crate::tests::TEST_ROOM1_ID).unwrap();
    project_cached_timeline(&room, &fixture.store, values.into_iter().map(timeline).collect())
        .await;
    let locked = fixture.store.lock().await;
    crate::backend::runtime::snapshot(
        &locked,
        Some(ViewKey {
            room: room.room_id().to_string(),
            thread: thread.map(ToOwned::to_owned),
        }),
        200,
    )
}

#[tokio::test]
async fn unsupported_and_invalid_content_keep_real_order_without_painting_raw_fields() {
    let fixture = reaction_fixture(false).await;
    let snapshot = project(&fixture, vec![
        event("m.room.message", "$before", json!({"msgtype":"m.text","body":"Before"})),
        event("com.example.note", "$unknown", json!({"body":"Readable unknown body", "private":PRIVATE})),
        event("m.room.message", "$custom", json!({"msgtype":"com.example.custom","body":"Readable custom BRAVO","private":PRIVATE})),
        event("m.room.message", "$empty", json!({"msgtype":"com.example.empty","body":"","private":PRIVATE})),
        event("m.room.message", "$bad-image", json!({"msgtype":"m.image","body":"secret invalid image","private":PRIVATE})),
        event("m.room.message", "$bad-gallery", json!({"msgtype":"dm.filament.gallery","body":"secret invalid gallery","itemtypes":[{"itemtype":"m.image","body":"missing source","private":PRIVATE}]})),
        event("m.call.invite", "$call", json!({"private":PRIVATE})),
        event("m.key.verification.start", "$verification", json!({"private":PRIVATE})),
        event("m.room.message", "$edit", json!({"msgtype":"m.text","body":"* Updated","m.new_content":{"msgtype":"m.text","body":"Updated"},"m.relates_to":{"rel_type":"m.replace","event_id":"$before"}})),
        event("m.reaction", "$reaction", json!({"m.relates_to":{"rel_type":"m.annotation","event_id":"$before","key":"👍"}})),
        event("m.room.message", "$after", json!({"msgtype":"m.text","body":"After"})),
    ], None).await;
    assert_eq!(
        snapshot
            .messages
            .iter()
            .filter_map(|m| m.id.as_deref())
            .collect::<Vec<_>>(),
        [
            "$before",
            "$unknown",
            "$custom",
            "$empty",
            "$bad-image",
            "$bad-gallery",
            "$after"
        ]
    );
    assert_eq!(snapshot.messages[0].body, "Updated");
    assert_eq!(snapshot.messages[0].reactions, [("👍".into(), 1)]);
    for (index, kind) in [
        (1, ContentNoticeKind::Unsupported),
        (2, ContentNoticeKind::Unsupported),
        (3, ContentNoticeKind::Unsupported),
        (4, ContentNoticeKind::Invalid),
        (5, ContentNoticeKind::Invalid),
    ] {
        let message = &snapshot.messages[index];
        assert_eq!(message.content_notice.as_ref().unwrap().kind, kind);
        assert_eq!(message.capabilities, Some(Default::default()));
    }
    assert_eq!(snapshot.messages[2].body, "Readable custom BRAVO");
    for index in [1, 3, 4, 5] {
        assert!(snapshot.messages[index].body.is_empty());
    }
    let presented = format!("{snapshot:?}");
    assert!(!presented.contains(PRIVATE));
    assert!(!presented.contains("Readable unknown body"));
    assert!(!presented.contains("secret invalid"));
    assert!(
        !snapshot.content_warning,
        "safe invalid-content envelopes get real cards, not unindexed warnings"
    );
}

#[tokio::test]
async fn unsafe_envelopes_get_one_unindexed_warning_and_rebuild_clears_it() {
    let fixture = reaction_fixture(false).await;
    let valid =
        event("m.room.message", "$valid", json!({"msgtype":"m.text","body":"Still visible"}));
    let mut missing_id =
        event("m.room.message", "$missing", json!({"msgtype":"m.image","private":PRIVATE}));
    missing_id.as_object_mut().unwrap().remove("event_id");
    let mut invalid_sender =
        event("m.room.message", "$sender", json!({"msgtype":"m.image","private":PRIVATE}));
    invalid_sender["sender"] = json!("invalid-user");
    let mut bad_timestamp =
        event("m.room.message", "$timestamp", json!({"msgtype":"m.image","private":PRIVATE}));
    bad_timestamp["origin_server_ts"] = json!(-1);
    let mut other_room =
        event("m.room.message", "$cross-room", json!({"msgtype":"m.image","private":PRIVATE}));
    other_room["room_id"] = json!("!another:example.org");
    let snapshot = project(
        &fixture,
        vec![
            valid.clone(),
            missing_id,
            invalid_sender,
            bad_timestamp,
            other_room,
        ],
        None,
    )
    .await;
    assert!(snapshot.content_warning);
    assert_eq!(snapshot.messages.len(), 1);
    assert_eq!(snapshot.messages[0].id.as_deref(), Some("$valid"));
    assert!(!format!("{snapshot:?}").contains(PRIVATE));
    let clean = project(&fixture, vec![valid], None).await;
    assert!(!clean.content_warning);
}

#[tokio::test]
async fn malformed_thread_content_keeps_real_thread_and_hidden_control_receipt_positions() {
    let fixture = reaction_fixture(false).await;
    let snapshot=project(&fixture,vec![
        event("m.room.message","$root",json!({"msgtype":"m.text","body":"Thread root"})),
        event("m.room.message","$bad-thread-image",json!({"msgtype":"m.image","body":"private bad image","m.relates_to":{"rel_type":"m.thread","event_id":"$root","is_falling_back":true}})),
        event("m.call.invite","$hidden-control",json!({"private":PRIVATE,"m.relates_to":{"rel_type":"m.thread","event_id":"$root"}})),
    ],Some("$root")).await;
    assert_eq!(
        snapshot
            .messages
            .iter()
            .filter_map(|message| message.id.as_deref())
            .collect::<Vec<_>>(),
        ["$root", "$bad-thread-image"]
    );
    assert_eq!(
        snapshot.messages[1].content_notice.as_ref().unwrap().kind,
        ContentNoticeKind::Invalid
    );
    let locked = fixture.store.lock().await;
    let info = &locked.application.rooms[&*crate::tests::TEST_ROOM1_ID];
    assert_eq!(
        info.get_receipt_thread(event_id!("$hidden-control")),
        Some(ReceiptThread::Thread(event_id!("$root").to_owned()))
    );
    assert!(info.get_message_key(event_id!("$hidden-control")).is_some());
    assert!(info.get_event(event_id!("$hidden-control")).is_none());
}

#[tokio::test]
async fn redaction_erases_fallback_state_and_undecryptable_bodies_without_new_wire_events() {
    let fixture = reaction_fixture(false).await;
    let mut state = event("m.room.topic", "$state", json!({"topic":"private state"}));
    state["state_key"] = json!("");
    let values = vec![
        event("com.example.note", "$unknown", json!({"private":PRIVATE})),
        event("m.room.message", "$invalid", json!({"msgtype":"m.image","body":"private invalid"})),
        state,
        event(
            "m.room.encrypted",
            "$utd",
            json!({"algorithm":"m.megolm.v1.aes-sha2","ciphertext":PRIVATE,"sender_key":"synthetic","device_id":"TEST","session_id":"synthetic"}),
        ),
    ];
    project(&fixture, values, None).await;
    {
        let mut locked = fixture.store.lock().await;
        let info = locked.application.get_room_info(crate::tests::TEST_ROOM1_ID.clone());
        for target in ["$unknown", "$invalid", "$state", "$utd"] {
            info.redact(
                serde_json::from_value(
                    event("m.room.redaction", "$redact", json!({}))
                        .as_object()
                        .map(|fields| {
                            let mut event = fields.clone();
                            event.insert("redacts".into(), target.into());
                            Value::Object(event)
                        })
                        .unwrap(),
                )
                .unwrap(),
            );
        }
    }
    let locked = fixture.store.lock().await;
    let snapshot = crate::backend::runtime::snapshot(
        &locked,
        Some(ViewKey {
            room: crate::tests::TEST_ROOM1_ID.to_string(),
            thread: None,
        }),
        200,
    );
    assert_eq!(snapshot.messages.len(), 4);
    for message in snapshot.messages {
        assert!(message.content_notice.is_none());
        assert_eq!(message.body, "[Redacted]");
        assert!(!message.capabilities.unwrap().react);
    }
}

#[tokio::test]
async fn unsupported_known_spoilers_and_technical_identifiers_are_bounded_without_rewriting_sdk_raw()
 {
    let fixture = reaction_fixture(false).await;
    let wire_type = format!("com.example.{}\u{001b}\u{202e}", "好".repeat(500));
    let raw = event(
        "m.room.message",
        "$custom-spoiler",
        json!({"msgtype":wire_type,"body":PRIVATE,"format":"org.matrix.custom.html","formatted_body":format!("<span data-mx-spoiler>{PRIVATE}</span>"),"private":PRIVATE}),
    );
    let raw_event = timeline(raw.clone());
    let before = raw_event.raw().json().get().to_owned();
    let room = fixture.client.get_room(&crate::tests::TEST_ROOM1_ID).unwrap();
    project_cached_timeline(&room, &fixture.store, vec![raw_event.clone()]).await;
    assert_eq!(
        raw_event.raw().json().get(),
        before,
        "application fallback must not rewrite SDK raw storage"
    );
    let locked = fixture.store.lock().await;
    let snapshot = crate::backend::runtime::snapshot(
        &locked,
        Some(ViewKey { room: room.room_id().to_string(), thread: None }),
        200,
    );
    let message = &snapshot.messages[0];
    assert_eq!(message.body, "[Spoiler]");
    assert!(message.rich_body.as_ref().unwrap().has_spoilers());
    assert_eq!(message.inspection_body.as_deref(), Some("[Spoiler]"));
    let identifier = message.content_notice.as_ref().unwrap().message_type.as_ref().unwrap();
    assert!(identifier.len() <= 256);
    assert!(!identifier.contains('\u{001b}') && !identifier.contains('\u{202e}'));
    assert!(!format!("{snapshot:?}").contains(PRIVATE));
}

#[tokio::test]
async fn reply_to_visible_fallback_has_safe_focusable_summary_instead_of_empty_content() {
    let fixture = reaction_fixture(false).await;
    let snapshot=project(&fixture,vec![
        event("com.example.note","$unknown",json!({"body":PRIVATE})),
        event("m.room.message","$invalid",json!({"msgtype":"m.image","body":PRIVATE})),
        event("m.room.message","$reply-unknown",json!({"msgtype":"m.text","body":"Answer","m.relates_to":{"m.in_reply_to":{"event_id":"$unknown"}}})),
        event("m.room.message","$reply-invalid",json!({"msgtype":"m.text","body":"Answer","m.relates_to":{"m.in_reply_to":{"event_id":"$invalid"}}})),
    ],None).await;
    assert_eq!(snapshot.messages[2].reply.as_ref().unwrap().body, "Unsupported message");
    assert_eq!(snapshot.messages[3].reply.as_ref().unwrap().body, "Message could not be read");
    assert_eq!(
        snapshot.messages[2].reply.as_ref().unwrap().availability,
        crate::backend::model::ReplyAvailability::Ready
    );
    assert_eq!(
        snapshot.messages[3].reply.as_ref().unwrap().availability,
        crate::backend::model::ReplyAvailability::Ready
    );
    assert!(!format!("{snapshot:?}").contains(PRIVATE));
}

#[test]
fn canonical_redacted_duplicates_replace_state_and_encrypted_placeholders_at_same_identity() {
    use matrix_sdk::ruma::events::room::encrypted::RoomEncryptedEvent;

    use crate::message::{MessageId, MessageKey, Messages};
    for encrypted in [false, true] {
        let id = if encrypted {
            "$canonical-utd"
        } else {
            "$canonical-state"
        };
        let mut original = if encrypted {
            event(
                "m.room.encrypted",
                id,
                json!({"algorithm":"m.megolm.v1.aes-sha2","ciphertext":PRIVATE,"sender_key":"synthetic","device_id":"TEST","session_id":"synthetic"}),
            )
        } else {
            event("m.room.topic", id, json!({"topic":PRIVATE}))
        };
        // RoomEncryptedEvent is the full event form; its canonical redaction fixture
        // must carry room scope (the state branch tolerates this extra sync field).
        original["room_id"] = json!(crate::tests::TEST_ROOM1_ID.as_str());
        if !encrypted {
            original["state_key"] = json!("");
        }
        let mut redacted = original.clone();
        redacted["content"] = json!({});
        redacted["unsigned"] = json!({"redacted_because":{"type":"m.room.redaction","event_id":"$canonical-redact","sender":"@alice:example.org","origin_server_ts":8,"redacts":id,"content":{}}});
        redacted["unsigned"]["redacted_because"]["room_id"] =
            json!(crate::tests::TEST_ROOM1_ID.as_str());
        let decode = |raw: Value| -> Message {
            if encrypted {
                Message::from(serde_json::from_value::<RoomEncryptedEvent>(raw).unwrap())
            } else {
                Message::from(serde_json::from_value::<AnySyncStateEvent>(raw).unwrap())
            }
        };
        let original = decode(original);
        let key = MessageKey {
            order: 1,
            ts: original.timestamp,
            id: MessageId::Origin(id.try_into().unwrap()),
        };
        let mut messages = Messages::default();
        messages.insert_message(key.clone(), original);
        messages.insert_message(key.clone(), decode(redacted));
        assert_eq!(messages.len(), 1);
        assert!(!messages[&key].event.body().contains(PRIVATE));
        assert!(messages[&key].event.body().to_ascii_lowercase().contains("redacted"));
    }
}

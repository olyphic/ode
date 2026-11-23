//! Renderer-neutral reply identity, safe excerpts and content capabilities.
use matrix_sdk::ruma::events::room::message::{
    MessageType,
    Relation,
    RoomMessageEventContentWithoutRelation,
};
use matrix_sdk::ruma::{EventId, OwnedEventId};

use super::{Message, MessageEvent};
use crate::backend::model::{MessageCapabilities, ReplyAvailability, ReplyContext};
use crate::base::RoomInfo;

const EXCERPT_BYTES: usize = 2048;

fn relation_target(
    relation: Option<&Relation<RoomMessageEventContentWithoutRelation>>,
) -> Option<&EventId> {
    match relation? {
        Relation::Reply(reply) => Some(&reply.in_reply_to.event_id),
        Relation::Thread(thread) if !thread.is_falling_back => {
            thread.in_reply_to.as_ref().map(|reply| reply.event_id.as_ref())
        },
        _ => None,
    }
}

pub(super) fn target(event: &MessageEvent) -> Option<OwnedEventId> {
    match event {
        MessageEvent::Original(event, _) => {
            relation_target(event.content.relates_to.as_ref()).map(ToOwned::to_owned)
        },
        MessageEvent::Local(_, _, event) => {
            relation_target(event.relates_to.as_ref()).map(ToOwned::to_owned)
        },
        _ => None,
    }
}

pub(super) fn content_notice(event: &MessageEvent) -> Option<crate::backend::model::ContentNotice> {
    use crate::backend::event_policy::technical_type;
    use crate::backend::model::{ContentNotice, ContentNoticeKind};
    if let MessageEvent::ContentFallback(fallback) = event {
        return Some(ContentNotice {
            kind: if fallback.invalid {
                ContentNoticeKind::Invalid
            } else {
                ContentNoticeKind::Unsupported
            },
            event_type: fallback.event_type.clone(),
            message_type: fallback.message_type.clone(),
        });
    }
    if let Some(MessageType::_Custom(_)) = event.msgtype() {
        return Some(ContentNotice {
            kind: ContentNoticeKind::Unsupported,
            event_type: "m.room.message".into(),
            message_type: event.msgtype().map(|msgtype| technical_type(msgtype.msgtype())),
        });
    }
    None
}

pub(super) fn capabilities(event: &MessageEvent) -> MessageCapabilities {
    if matches!(event, MessageEvent::ContentFallback(_)) ||
        matches!(event.msgtype(), Some(MessageType::_Custom(_)))
    {
        return MessageCapabilities::default();
    }

    let original = matches!(event, MessageEvent::Original(..));
    let remote = event.event_id().is_some();
    MessageCapabilities {
        reply: original,
        react: remote &&
            !matches!(event, MessageEvent::State(event) if event.is_redacted()) &&
            !matches!(
                event,
                MessageEvent::EncryptedOriginal(_) |
                    MessageEvent::EncryptedRedacted(_) |
                    MessageEvent::Redacted(..)
            ),
        thread: original ||
            matches!(
                event,
                MessageEvent::Sticker(_) | MessageEvent::Poll(_) | MessageEvent::UnstablePoll(_)
            ),
        download: super::attachment(event).is_some(),
    }
}

pub(super) fn bounded(text: &str) -> String {
    let text = text.trim();
    if text.len() <= EXCERPT_BYTES {
        return text.to_owned();
    }
    let mut end = EXCERPT_BYTES - '…'.len_utf8();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

pub(super) fn inspection_body(event: &MessageEvent) -> Option<String> {
    let mut remaining = crate::backend::formatted::MAX_INPUT;
    match crate::backend::formatted::source(event, &mut remaining)? {
        crate::backend::formatted::Source::Rejected => {
            Some(if event.msgtype().is_some_and(crate::backend::formatted::spoiler_hint) {
                "[Spoiler]".into()
            } else {
                crate::backend::rich_text::FORMATTED_FALLBACK.into()
            })
        },
        crate::backend::formatted::Source::Html { html, .. }
            if html.to_ascii_lowercase().contains("data-mx-spoiler") =>
        {
            Some("[Spoiler]".into())
        },
        _ => None,
    }
}

fn safe_body(event: &MessageEvent) -> String {
    if let MessageEvent::ContentFallback(fallback) = event {
        return if fallback.invalid {
            "Message could not be read"
        } else {
            "Unsupported message"
        }
        .into();
    }

    if let Some(msgtype) = event.msgtype() {
        if let Some(body) = inspection_body(event) {
            return body;
        }
        let body = match msgtype {
            MessageType::Image(content) => {
                if content.body.trim().is_empty() {
                    "Image"
                } else {
                    &content.body
                }
            },
            MessageType::Audio(content) => {
                if content.body.trim().is_empty() {
                    "Audio"
                } else {
                    &content.body
                }
            },
            MessageType::Video(content) => {
                if content.body.trim().is_empty() {
                    "Video"
                } else {
                    &content.body
                }
            },
            MessageType::File(content) => {
                if content.body.trim().is_empty() {
                    "File"
                } else {
                    &content.body
                }
            },
            MessageType::Gallery(content) => {
                if content.body.trim().is_empty() {
                    "Gallery"
                } else {
                    &content.body
                }
            },
            _ => msgtype.body(),
        };
        return if body.trim().is_empty() {
            if matches!(msgtype, MessageType::_Custom(_)) {
                "Unsupported message".into()
            } else {
                "Message".into()
            }
        } else {
            bounded(body)
        };
    }
    bounded(&event.body())
}

pub(super) fn summary(message: &Message, info: Option<&RoomInfo>) -> ReplyContext {
    let availability = match &message.event {
        MessageEvent::Redacted(..) | MessageEvent::EncryptedRedacted(_) => {
            ReplyAvailability::Redacted
        },
        MessageEvent::EncryptedOriginal(_) => ReplyAvailability::UnableToDecrypt,
        MessageEvent::State(event) if event.is_redacted() => ReplyAvailability::Redacted,
        _ => ReplyAvailability::Ready,
    };
    let event = message.event.event_id().map(ToString::to_string).unwrap_or_default();
    let body = match availability {
        ReplyAvailability::Redacted => "Message removed".into(),
        ReplyAvailability::UnableToDecrypt => "Unable to decrypt original".into(),
        _ => safe_body(&message.event),
    };
    let thread = info
        .and_then(|info| info.get_receipt_thread(message.event.event_id()?))
        .and_then(|scope| {
            match scope {
                crate::prelude::ReceiptThread::Thread(root) => Some(root.to_string()),
                _ => None,
            }
        });
    ReplyContext {
        event,
        sender: info
            .and_then(|info| info.display_names.get(&message.sender).map(|name| name.into_owned()))
            .unwrap_or_else(|| message.sender.localpart().to_owned()),
        sender_id: message.sender.to_string(),
        body,
        availability,
        thread,
    }
}

/// Call only after releasing application-store ownership; DOM parsing is synchronous and owned.
pub(super) fn formatted_summary(
    mut context: ReplyContext,
    source: Option<crate::backend::formatted::Source>,
) -> ReplyContext {
    if context.availability == ReplyAvailability::Ready &&
        let Some(source) = source
    {
        context.body = bounded(&crate::backend::formatted::concealed(source));
    }
    context
}

pub(super) fn owned_summary(message: &Message, info: &RoomInfo) -> ReplyContext {
    let mut remaining = crate::backend::formatted::MAX_INPUT;
    formatted_summary(
        summary(message, Some(info)),
        crate::backend::formatted::source(&message.event, &mut remaining),
    )
}

pub(super) fn projection(message: &Message, info: &RoomInfo) -> Option<ReplyContext> {
    let target = target(&message.event)?;
    if message.event.event_id() == Some(&target) {
        return Some(ReplyContext::unavailable(target.to_string(), ReplyAvailability::Unsupported));
    }
    Some(
        info.get_event(&target)
            .map(|original| summary(original, Some(info)))
            .unwrap_or_else(|| {
                ReplyContext::unavailable(target.to_string(), ReplyAvailability::NotLoaded)
            }),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn message(id: &str, content: Value) -> Message {
        let event =
            serde_json::from_value::<crate::prelude::RoomMessageEventContent>(content).unwrap();
        let event = serde_json::from_value::<crate::prelude::OriginalRoomMessageEvent>(json!({"type":"m.room.message", "event_id":id,"room_id":"!room:example.org","sender":"@alice:example.org","origin_server_ts":1,"content":event})).unwrap();
        Message::from(event)
    }

    #[test]
    fn explicit_reply_is_distinct_from_thread_continuity_and_self_reference() {
        let reply = |fallback| {
            message(
                "$reply",
                json!({"msgtype":"m.text","body":"answer","m.relates_to":{"rel_type":"m.thread","event_id":"$root","is_falling_back":fallback,"m.in_reply_to":{"event_id":"$target"}}}),
            )
        };
        assert!(target(&reply(true).event).is_none());
        assert_eq!(target(&reply(false).event).unwrap().as_str(), "$target");
        let self_reply = message(
            "$self",
            json!({"msgtype":"m.text","body":"answer","m.relates_to":{"m.in_reply_to":{"event_id":"$self"}}}),
        );
        assert_eq!(
            projection(&self_reply, &RoomInfo::default()).unwrap().availability,
            ReplyAvailability::Unsupported
        );
    }

    #[test]
    fn excerpts_conceal_spoilers_strip_nested_fallback_and_bound_utf8() {
        let spoiler = message(
            "$spoiler",
            json!({"msgtype":"m.text","body":"private ending","format":"org.matrix.custom.html","formatted_body":"<span data-mx-spoiler>private ending</span>"}),
        );
        assert_eq!(summary(&spoiler, None).body, "[Spoiler]");
        let reply = message(
            "$reply",
            json!({"msgtype":"m.notice","body":"> <@bob:example.org> ancestor\n\nActual reply","m.relates_to":{"m.in_reply_to":{"event_id":"$ancestor"}}}),
        );
        assert_eq!(summary(&reply, None).body, "Actual reply");
        let long = message("$long", json!({"msgtype":"m.text","body":"好".repeat(5000)}));
        assert!(summary(&long, None).body.len() <= EXCERPT_BYTES);
    }

    #[test]
    fn malformed_custom_rich_metadata_conceals_inspection_and_loaded_reply_excerpts() {
        const PRIVATE: &str = "PRIVATE_MALFORMED_FORMAT_FALLBACK";
        let html = "org.matrix.custom.html";
        let malformed = [
            json!({"format":html}),
            json!({"formatted_body":"<b>formatted</b>"}),
            json!({"format":null,"formatted_body":"formatted"}),
            json!({"format":true,"formatted_body":"formatted"}),
            json!({"format":1,"formatted_body":"formatted"}),
            json!({"format":{},"formatted_body":"formatted"}),
            json!({"format":[],"formatted_body":"formatted"}),
            json!({"format":html,"formatted_body":null}),
            json!({"format":html,"formatted_body":true}),
            json!({"format":html,"formatted_body":1}),
            json!({"format":html,"formatted_body":{}}),
            json!({"format":html,"formatted_body":[]}),
        ];
        let settings = crate::tests::mock_settings();
        let reply = message(
            "$reply",
            json!({"msgtype":"m.text","body":"Answer","m.relates_to":{"m.in_reply_to":{"event_id":"$target"}}}),
        );
        for metadata in malformed {
            let mut content = json!({"msgtype":"com.example.custom","body":PRIVATE});
            content
                .as_object_mut()
                .unwrap()
                .extend(metadata.as_object().unwrap().clone());
            // Decode a real custom room-message shape, then exercise the same
            // inspection and loaded-reply projections used by production snapshots.
            let original = message("$target", content.clone());
            assert_eq!(original.event.body(), PRIVATE, "preserve the domain fallback");
            assert_eq!(
                inspection_body(&original.event).as_deref(),
                Some("[Formatted message]"),
                "{metadata}"
            );
            assert_eq!(summary(&original, None).body, "[Formatted message]", "{metadata}");
            let item = super::super::message_item(&original, &RoomInfo::default(), &settings);
            assert!(item.body.is_empty(), "reuse the existing concealed custom-card policy");
            assert_eq!(item.inspection_body.as_deref(), Some("[Formatted message]"));
            assert!(item.content_notice.is_some());
            assert_eq!(item.capabilities, Some(MessageCapabilities::default()));
            assert!(!format!("{item:?}").contains(PRIVATE));
            let mut info = RoomInfo::default();
            info.insert_message(serde_json::from_value(json!({"type":"m.room.message","event_id":"$target","room_id":"!room:example.org","sender":"@alice:example.org","origin_server_ts":1,"content":content})).unwrap(), &settings);
            let context = projection(&reply, &info).unwrap();
            assert_eq!(context.body, "[Formatted message]", "{metadata}");
            assert_eq!(context.availability, ReplyAvailability::Ready);
            assert!(!format!("{context:?}").contains(PRIVATE));
        }
    }

    #[test]
    fn ordinary_rich_and_spoiler_metadata_keep_their_existing_safe_projection_policy() {
        for msgtype in ["m.text", "com.example.custom"] {
            for (metadata, expected) in [
                (json!({}), None),
                (
                    json!({"format":"org.matrix.custom.html","formatted_body":"<b>Readable</b>"}),
                    None,
                ),
                (json!({"format":"org.matrix.custom.html","formatted_body":""}), None),
                (
                    json!({"format":"com.example.unfamiliar","formatted_body":"formatted"}),
                    Some("[Formatted message]"),
                ),
                (
                    json!({"format":"org.matrix.custom.html","formatted_body":"<span DATA-MX-SPOILER>private</span>"}),
                    Some("[Spoiler]"),
                ),
            ] {
                let mut content = json!({"msgtype":msgtype,"body":"Readable fallback"});
                content
                    .as_object_mut()
                    .unwrap()
                    .extend(metadata.as_object().unwrap().clone());
                let original = message("$target", content);
                assert_eq!(
                    inspection_body(&original.event).as_deref(),
                    expected,
                    "{msgtype}: {metadata}"
                );
                assert_eq!(
                    summary(&original, None).body,
                    expected.unwrap_or("Readable fallback"),
                    "{msgtype}: {metadata}"
                );
            }
        }
        // Known spoiler metadata remains authoritative even when the other field
        // is malformed; no need to parse or render HTML to conceal that excerpt.
        let original = message(
            "$target",
            json!({"msgtype":"com.example.custom","body":"private","format":{},"formatted_body":"<span data-mx-spoiler>private</span>"}),
        );
        assert_eq!(inspection_body(&original.event).as_deref(), Some("[Spoiler]"));
    }

    #[test]
    fn malformed_custom_formatting_updates_after_an_edit_and_clears_on_redaction() {
        let settings = crate::tests::mock_settings();
        let mut info = RoomInfo::default();
        let envelope = |id: &str, content: Value| json!({"type":"m.room.message","event_id":id,"room_id":"!room:example.org","sender":"@alice:example.org","origin_server_ts":1,"content":content});
        info.insert_message(
            serde_json::from_value(envelope(
                "$target",
                json!({"msgtype":"com.example.custom","body":"Readable original"}),
            ))
            .unwrap(),
            &settings,
        );
        let reply = message(
            "$reply",
            json!({"msgtype":"m.text","body":"Answer","m.relates_to":{"m.in_reply_to":{"event_id":"$target"}}}),
        );
        assert_eq!(projection(&reply, &info).unwrap().body, "Readable original");
        info.insert_message(serde_json::from_value(envelope("$edit", json!({"msgtype":"com.example.custom","body":"* PRIVATE_EDITED_FALLBACK","m.new_content":{"msgtype":"com.example.custom","body":"PRIVATE_EDITED_FALLBACK","format":"org.matrix.custom.html","formatted_body":{}},"m.relates_to":{"rel_type":"m.replace","event_id":"$target"}}))).unwrap(), &settings);
        let target = info.get_event("$target".try_into().unwrap()).unwrap();
        assert_eq!(inspection_body(&target.event).as_deref(), Some("[Formatted message]"));
        assert_eq!(projection(&reply, &info).unwrap().body, "[Formatted message]");
        info.redact(serde_json::from_value(json!({"type":"m.room.redaction","event_id":"$redact","sender":"@alice:example.org","origin_server_ts":3,"redacts":"$target","content":{}})).unwrap());
        let target = info.get_event("$target".try_into().unwrap()).unwrap();
        assert!(inspection_body(&target.event).is_none());
        let context = projection(&reply, &info).unwrap();
        assert_eq!(context.availability, ReplyAvailability::Redacted);
        assert!(!context.body.contains("PRIVATE_EDITED_FALLBACK"));
    }

    #[test]
    fn nested_preview_preserves_the_targets_own_quote_after_one_normalization() {
        let original = message(
            "$nested",
            json!({"msgtype":"m.text","body":"> <@ancestor:example.org> ancestor\n\n> <@quoted:example.org> authors own quote\n\nActual answer","m.relates_to":{"m.in_reply_to":{"event_id":"$ancestor"}}}),
        );
        assert_eq!(
            summary(&original, None).body,
            "> <@quoted:example.org> authors own quote\n\nActual answer"
        );
    }

    #[test]
    fn loaded_reply_refreshes_after_edits_redaction_and_late_decryption() {
        let settings = crate::tests::mock_settings();
        let mut info = RoomInfo::default();
        let envelope = |id: &str, content: Value| json!({"type":"m.room.message","event_id":id,"room_id":"!room:example.org","sender":"@alice:example.org","origin_server_ts":1,"content":content});
        info.insert_message(
            serde_json::from_value(envelope(
                "$target",
                json!({"msgtype":"m.text","body":"Before"}),
            ))
            .unwrap(),
            &settings,
        );
        let reply = message(
            "$reply",
            json!({"msgtype":"m.text","body":"answer","m.relates_to":{"m.in_reply_to":{"event_id":"$target"}}}),
        );
        assert_eq!(projection(&reply, &info).unwrap().body, "Before");
        info.insert_message(serde_json::from_value(envelope("$edit",json!({"msgtype":"m.text","body":"* After","m.new_content":{"msgtype":"m.text","body":"After"},"m.relates_to":{"rel_type":"m.replace","event_id":"$target"}}))).unwrap(),&settings);
        assert_eq!(projection(&reply, &info).unwrap().body, "After");
        info.redact(serde_json::from_value(json!({"type":"m.room.redaction","event_id":"$redaction","sender":"@alice:example.org","origin_server_ts":3,"redacts":"$target","content":{}})).unwrap());
        let redacted = projection(&reply, &info).unwrap();
        assert_eq!(redacted.availability, ReplyAvailability::Redacted);
        assert!(!redacted.body.contains("After"));
        let mut info = RoomInfo::default();
        info.insert_encrypted(serde_json::from_value(json!({"type":"m.room.encrypted","event_id":"$target","room_id":"!room:example.org","sender":"@alice:example.org","origin_server_ts":1,"content":{"algorithm":"m.megolm.v1.aes-sha2","ciphertext":"synthetic","sender_key":"synthetic","device_id":"TEST","session_id":"synthetic"}})).unwrap());
        assert_eq!(
            projection(&reply, &info).unwrap().availability,
            ReplyAvailability::UnableToDecrypt
        );
        info.insert_message(
            serde_json::from_value(envelope(
                "$target",
                json!({"msgtype":"m.text","body":"Decrypted"}),
            ))
            .unwrap(),
            &settings,
        );
        assert_eq!(projection(&reply, &info).unwrap().body, "Decrypted");
    }

    #[test]
    fn canonical_redacted_state_target_is_not_a_ready_original_excerpt() {
        let event=serde_json::from_value(json!({"type":"m.room.topic","event_id":"$state","state_key":"","sender":"@alice:example.org","origin_server_ts":1,"content":{},"unsigned":{"redacted_because":{"type":"m.room.redaction","event_id":"$redact-state","sender":"@alice:example.org","origin_server_ts":2,"redacts":"$state","content":{}}}})).unwrap();
        let message = Message::new(
            MessageEvent::State(Box::new(event)),
            "@alice:example.org".try_into().unwrap(),
            crate::prelude::MilliSecondsSinceUnixEpoch::from_system_time(std::time::UNIX_EPOCH)
                .unwrap()
                .into(),
        );
        let context = summary(&message, None);
        assert_eq!(context.availability, ReplyAvailability::Redacted);
        assert_eq!(context.body, "Message removed");
    }

    #[test]
    fn unknown_target_is_not_called_deleted_and_state_cannot_offer_reply() {
        let reply = message(
            "$reply",
            json!({"msgtype":"m.text","body":"answer","m.relates_to":{"m.in_reply_to":{"event_id":"$unloaded"}}}),
        );
        let projected = projection(&reply, &RoomInfo::default()).unwrap();
        assert_eq!(projected.availability, ReplyAvailability::NotLoaded);
        assert!(projected.body.is_empty());
        assert!(capabilities(&reply.event).reply);
        let state = serde_json::from_value(json!({"type":"m.room.topic","event_id":"$state","state_key":"","sender":"@alice:example.org","origin_server_ts":1,"content":{"topic":"Topic"}})).unwrap();
        assert!(!capabilities(&MessageEvent::State(Box::new(state))).reply);
    }
}

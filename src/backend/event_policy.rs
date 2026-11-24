//! Explicit timeline dispositions. Classification does not claim a dedicated renderer exists.
use matrix_sdk::ruma::events::poll::unstable_start::UnstablePollStartEventContent;
use matrix_sdk::ruma::events::room::message::Relation;
use matrix_sdk::ruma::events::{AnyMessageLikeEvent, AnyTimelineEvent, MessageLikeEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Disposition {
    Content,
    Relation,
    StateSummary,
    HiddenControl,
    UnsupportedContent,
    Invalid,
}

pub(crate) fn classify(event: &AnyTimelineEvent, state_display: bool) -> Disposition {
    if matches!(event, AnyTimelineEvent::State(_)) {
        return if state_display {
            Disposition::StateSummary
        } else {
            Disposition::HiddenControl
        };
    }
    let replacement = match event {
        AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::RoomMessage(
            MessageLikeEvent::Original(event),
        )) => matches!(&event.content.relates_to, Some(Relation::Replacement(_))),
        AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::PollStart(
            MessageLikeEvent::Original(event),
        )) => matches!(&event.content.relates_to, Some(Relation::Replacement(_))),
        AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::UnstablePollStart(
            MessageLikeEvent::Original(event),
        )) => matches!(&event.content, UnstablePollStartEventContent::Replacement(_)),
        _ => false,
    };
    if replacement {
        return Disposition::Relation;
    }
    if matches!(event, AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::RoomMessage(MessageLikeEvent::Original(event)))
        if matches!(event.content.msgtype, matrix_sdk::ruma::events::room::message::MessageType::_Custom(_)))
    {
        return Disposition::UnsupportedContent;
    }
    classify_type(&event.event_type().to_string())
}

pub(crate) fn classify_type(kind: &str) -> Disposition {
    match kind {
        "m.room.message" |
        "m.room.encrypted" |
        "m.sticker" |
        "m.poll.start" |
        "org.matrix.msc3381.poll.start" => Disposition::Content,
        "m.reaction" |
        "m.room.redaction" |
        "m.poll.response" |
        "m.poll.end" |
        "org.matrix.msc3381.poll.response" |
        "org.matrix.msc3381.poll.end" => Disposition::Relation,
        kind if kind.starts_with("m.call.") ||
            kind.starts_with("org.matrix.call.") ||
            kind.starts_with("m.key.verification.") ||
            matches!(
                kind,
                "org.matrix.msc4075.call.notify" |
                    "org.matrix.msc4075.rtc.notification" |
                    "org.matrix.msc4310.rtc.decline" |
                    "m.rtc.notification" |
                    "m.rtc.decline"
            ) =>
        {
            Disposition::HiddenControl
        },
        _ => Disposition::UnsupportedContent,
    }
}

/// Metadata displayed as technical details is bounded and cannot inject terminal controls.
pub(crate) fn technical_type(kind: &str) -> String {
    let mut bounded = String::new();
    for character in kind.chars().filter(|c| {
        !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }) {
        if bounded.len() + character.len_utf8() > 256 {
            break;
        }
        bounded.push(character);
    }
    if bounded.is_empty() {
        "Unknown type".into()
    } else {
        bounded
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn envelope(kind: &str, content: Value) -> Value {
        json!({"type":kind,"event_id":"$fixture","room_id":"!fixture:example.org","sender":"@alice:example.org","origin_server_ts":1,"content":content})
    }

    #[test]
    fn every_room_message_branch_decodes_and_has_an_explicit_content_disposition() {
        let catalog: Value =
            serde_json::from_str(include_str!("../../docs/architecture/matrix-event-catalog.json"))
                .unwrap();
        let mut tested = Vec::new();
        for branch in catalog["room_message_types"].as_array().unwrap() {
            let wire = branch["msgtype"].as_str().unwrap();
            let wire = if wire == "*" {
                "org.example.custom"
            } else {
                wire
            };
            let mut content = json!({"msgtype":wire,"body":"Synthetic content"});
            match wire {
                "m.image" | "m.audio" | "m.file" | "m.video" => {
                    content["url"] = "mxc://example.org/fixture".into()
                },
                "m.location" => content["geo_uri"] = "geo:0,0".into(),
                "dm.filament.gallery" => content["itemtypes"] = json!([]),
                "m.server_notice" => {
                    content["server_notice_type"] = "m.server_notice.usage_limit_reached".into();
                    content["admin_contact"] = "mailto:admin@example.org".into();
                    content["limit_type"] = "monthly_active_user".into();
                },
                "m.key.verification.request" => {
                    content["from_device"] = "SYNTHETIC".into();
                    content["to"] = "@bob:example.org".into();
                    content["methods"] = json!(["m.sas.v1"]);
                },
                _ => {},
            }
            let event: AnyTimelineEvent =
                serde_json::from_value(envelope("m.room.message", content))
                    .unwrap_or_else(|error| panic!("C01-C12: {wire}: {error}"));
            assert_eq!(
                classify(&event, true),
                if wire == "org.example.custom" {
                    Disposition::UnsupportedContent
                } else {
                    Disposition::Content
                },
                "C01-C12: {wire}"
            );
            tested.push(wire);
        }
        assert_eq!(tested.len(), 12);
    }

    #[test]
    fn every_named_message_family_has_an_intentional_receive_policy() {
        let catalog: Value =
            serde_json::from_str(include_str!("../../docs/architecture/matrix-event-catalog.json"))
                .unwrap();
        let mut count = 0;
        for entry in catalog["event_types"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["family"] == "MessageLike")
        {
            let expected = match entry["timeline_disposition"].as_str().unwrap() {
                "message_content_or_relation" |
                "undecrypted_or_redacted_placeholder" |
                "sticker_text_and_image" |
                "poll_text" => Disposition::Content,
                "aggregate_on_target" | "apply_to_target" | "aggregate_on_poll" => {
                    Disposition::Relation
                },
                "skipped_by_timeline_dispatch" => {
                    let kind = entry["event_type"].as_str().unwrap();
                    if kind.contains("call.") ||
                        kind.contains("rtc.") ||
                        kind.starts_with("m.key.verification.")
                    {
                        Disposition::HiddenControl
                    } else {
                        Disposition::UnsupportedContent
                    }
                },
                other => panic!("Unclassified timeline disposition: {other}"),
            };
            assert_eq!(
                classify_type(entry["event_type"].as_str().unwrap()),
                expected,
                "C13-C21: {}",
                entry["event_type"]
            );
            for alias in entry["aliases"].as_array().unwrap() {
                assert_eq!(classify_type(alias.as_str().unwrap()), expected, "alias {}", alias);
            }
            count += 1;
        }
        assert_eq!(count, 39);
    }

    #[test]
    fn replies_are_content_but_edits_aggregate_and_unknown_content_is_not_signalling() {
        let original = json!({"msgtype":"m.text","body":"reply","m.relates_to":{"m.in_reply_to":{"event_id":"$original"}}});
        let event = serde_json::from_value(envelope("m.room.message", original)).unwrap();
        assert_eq!(classify(&event, true), Disposition::Content);
        let edit = json!({"msgtype":"m.text","body":"* corrected","m.new_content":{"msgtype":"m.text","body":"corrected"},"m.relates_to":{"rel_type":"m.replace","event_id":"$original"}});
        assert_eq!(
            classify(&serde_json::from_value(envelope("m.room.message", edit)).unwrap(), true),
            Disposition::Relation
        );
        let custom =
            serde_json::from_value(envelope("org.example.content", json!({"body":"Readable"})))
                .unwrap();
        assert_eq!(classify(&custom, true), Disposition::UnsupportedContent);
    }

    #[test]
    fn state_setting_and_malformed_input_remain_distinct_policies() {
        let mut state = envelope("m.room.topic", json!({"topic":"Synthetic"}));
        state["state_key"] = "".into();
        let event = serde_json::from_value(state).unwrap();
        assert_eq!(classify(&event, true), Disposition::StateSummary);
        assert_eq!(classify(&event, false), Disposition::HiddenControl);
        assert!(
            serde_json::from_value::<AnyTimelineEvent>(envelope(
                "m.room.message",
                json!({"msgtype":"m.image","body":"missing source"})
            ))
            .is_err()
        );
        assert_ne!(Disposition::Invalid, Disposition::UnsupportedContent);
    }
}

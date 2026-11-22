// Copyright 2026 The Matrix.org Foundation C.I.C.
// SPDX-License-Identifier: Apache-2.0
//! Local relation identity for canonical redactions, stored with encrypted cache events.
//! The reserved field is stripped at network ingress; it is never sent to a server.
use matrix_sdk_base::deserialized_responses::TimelineEvent as Event;
use ruma::OwnedEventId;
use ruma::events::AnySyncTimelineEvent;
use ruma::serde::Raw;
use serde_json::{Value, json};

const FIELD: &str = "org.ode.retained_relation";

/// Relation identity learned before a locally cached event was redacted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetainedRelation {
    /// One of `m.thread`, `m.replace`, or `m.annotation`.
    pub relation_type: String,
    /// The thread root, replaced event, or reaction target. No erased body is retained.
    pub target: OwnedEventId,
}

fn parse(value: &Value) -> Option<RetainedRelation> {
    let kind = value.get("rel_type")?.as_str()?;
    if !matches!(kind, "m.thread" | "m.replace" | "m.annotation") {
        return None;
    }
    Some(RetainedRelation {
        relation_type: kind.to_owned(),
        target: value.get("event_id")?.as_str()?.try_into().ok()?,
    })
}

/// Read local identity only from a canonical-redacted cache event.
/// Events obtained directly from a homeserver must first pass cache ingress sanitization.
pub fn retained_relation(event: &Event) -> Option<RetainedRelation> {
    let unsigned = event.raw().get_field::<Value>("unsigned").ok().flatten()?;
    unsigned.get("redacted_because")?;
    parse(unsigned.get(FIELD)?)
}

pub(crate) fn sanitize_network_events(events: &mut [Event]) {
    for event in events {
        let has_hint = event
            .raw()
            .get_field::<Value>("unsigned")
            .ok()
            .flatten()
            .is_some_and(|unsigned| unsigned.get(FIELD).is_some());
        if !has_hint {
            continue;
        }
        if let Ok(mut value) = serde_json::from_str::<Value>(event.raw().json().get()) {
            if let Some(unsigned) = value.get_mut("unsigned").and_then(Value::as_object_mut) {
                unsigned.remove(FIELD);
            }
            if let Ok(raw) = serde_json::value::to_raw_value(&value) {
                event.replace_raw(Raw::from_json(raw));
            }
        }
    }
}

/// Called exclusively after local canonical redaction of a known original event.
pub(crate) fn preserve_relation<T>(
    original: &Raw<AnySyncTimelineEvent>,
    redacted: Raw<T>,
) -> Raw<T> {
    let relation = original
        .get_field::<Value>("content")
        .ok()
        .flatten()
        .and_then(|content| content.get("m.relates_to").and_then(parse))
        .or_else(|| {
            let unsigned = original.get_field::<Value>("unsigned").ok().flatten()?;
            unsigned.get("redacted_because")?;
            parse(unsigned.get(FIELD)?)
        });
    let Some(relation) = relation else {
        return redacted;
    };
    let Ok(mut value) = serde_json::from_str::<Value>(redacted.json().get()) else {
        return redacted;
    };
    if value["unsigned"].get("redacted_because").is_none() {
        return redacted;
    }
    value["unsigned"][FIELD] =
        json!({"rel_type":relation.relation_type,"event_id":relation.target});
    serde_json::value::to_raw_value(&value)
        .map(Raw::from_json)
        .unwrap_or(redacted)
}

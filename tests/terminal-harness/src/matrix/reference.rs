//! Exact-event responses for explicit reply resolution, separate from history pagination.
use super::*;

/// Reuse the configured synthetic corpus without implicitly syncing historical targets.
/// Later archive entries replace initial copies, and canonical redactions erase bodies.
pub(super) fn event(inner: &Inner, room: &str, id: &str) -> Option<Value> {
    let historical = inner.controls.room_history.get(room).into_iter().flatten().rev();
    let initial = inner.options.rooms.get(room)?.timeline.iter();
    let delivered = inner.controls.timeline_archive.get(room).into_iter().flatten();
    let mut selected = None;
    let mut redaction = None;
    for item in historical.chain(initial).chain(delivered) {
        if item["event_id"].as_str() == Some(id) {
            selected = Some(item.clone());
        }
        if item["type"] == "m.room.redaction" &&
            item.get("redacts")
                .or_else(|| item["content"].get("redacts"))
                .and_then(Value::as_str) ==
                Some(id)
        {
            redaction = Some(item.clone());
        }
    }
    let mut selected = selected?;
    selected["room_id"] = room.into();
    if let Some(redaction) = redaction &&
        matches!(selected["type"].as_str(), Some("m.room.message" | "m.reaction"))
    {
        selected["content"] = json!({});
        selected["unsigned"]["redacted_because"] = redaction;
    }
    Some(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_event_lookup_does_not_require_syncing_the_target_and_honors_redaction() {
        let room = "!reference:example.invalid";
        let mut inner = Inner {
            options: MatrixOptions {
                rooms: BTreeMap::from([(room.into(), Room::default())]),
                ..Default::default()
            },
            controls: Controls::default(),
            snapshot: MatrixSnapshot::default(),
            tokens: BTreeMap::new(),
            device_keys: BTreeMap::new(),
        };
        inner.controls.room_history.insert(room.into(), vec![json!({
            "type":"m.room.message","event_id":"$original","content":{"msgtype":"m.text","body":"Historical original"}
        })]);
        let original = event(&inner, room, "$original").unwrap();
        assert_eq!(original["content"]["body"], "Historical original");
        assert_eq!(original["room_id"], room);
        assert!(event(&inner, room, "$absent").is_none());
        assert!(event(&inner, "!other:example.invalid", "$original").is_none());
        inner.controls.timeline_archive.insert(room.into(), vec![json!({
            "type":"m.room.redaction","event_id":"$redaction","redacts":"$original","content":{}
        })]);
        let redacted = event(&inner, room, "$original").unwrap();
        assert_eq!(redacted["content"], json!({}));
        assert_eq!(redacted["unsigned"]["redacted_because"]["event_id"], "$redaction");
        assert_eq!(inner.snapshot.context_events_served, 0);
        assert_eq!(inner.snapshot.history_events_served, 0);
    }
}

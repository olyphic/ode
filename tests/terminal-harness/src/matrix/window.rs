//! Bounded, timestamp-independent context and bidirectional history for window tests.
use super::*;

const MAX_ARCHIVE_EVENTS: usize = 8192;

/// Observe IDs from the configured historical corpus, independent of endpoint
/// and duplicated/overlapping responses. Raw endpoint totals remain separate.
pub(super) fn record_history_served(
    inner: &mut Inner,
    room: &str,
    events: &[Value],
    context: bool,
) {
    let history: BTreeSet<_> = inner
        .controls
        .room_history
        .get(room)
        .into_iter()
        .flatten()
        .filter_map(|event| event["event_id"].as_str())
        .collect();
    let ids: Vec<_> = events
        .iter()
        .filter_map(|event| event["event_id"].as_str())
        .filter(|id| history.contains(id))
        .map(ToOwned::to_owned)
        .collect();
    if context {
        inner.snapshot.history_via_context += ids.len();
    } else {
        inner.snapshot.history_via_messages += ids.len();
    }
    if !ids.is_empty() {
        inner
            .snapshot
            .history_ids_served
            .entry(room.to_owned())
            .or_default()
            .extend(ids);
    }
}

pub(super) fn record(inner: &mut Inner, room: &str, events: &[Value]) {
    let archive = inner.controls.timeline_archive.entry(room.to_owned()).or_default();
    for event in events {
        let Some(id) = event["event_id"].as_str() else {
            continue;
        };
        if let Some(previous) = archive.iter_mut().find(|old| old["event_id"].as_str() == Some(id))
        {
            *previous = event.clone();
        } else {
            archive.push(event.clone());
        }
    }
    if archive.len() > MAX_ARCHIVE_EVENTS {
        drop(archive.drain(..archive.len() - MAX_ARCHIVE_EVENTS));
    }
}

fn events(inner: &Inner, room: &str) -> Vec<Value> {
    let mut result: Vec<Value> = Vec::new();
    let history = inner.controls.room_history.get(room).into_iter().flatten().rev();
    let initial = inner
        .options
        .rooms
        .get(room)
        .into_iter()
        .flat_map(|room| room.timeline.iter());
    let delivered = inner.controls.timeline_archive.get(room).into_iter().flatten();
    let mut positions = BTreeMap::new();
    for event in history.chain(initial).chain(delivered) {
        let Some(id) = event["event_id"].as_str() else {
            continue;
        };
        let mut event = event.clone();
        event["room_id"] = room.into();
        if let Some(index) = positions.get(id).copied() {
            result[index] = event;
        } else {
            positions.insert(id.to_owned(), result.len());
            result.push(event);
        }
    }
    // The fixture models redaction only for the message/reaction types used by these
    // scenarios. Protocol redaction rules and room versions belong in Tuwunel tests.
    let redactions: Vec<_> = result
        .iter()
        .filter_map(|event| {
            if event["type"] != "m.room.redaction" {
                return None;
            }
            let target = event
                .get("redacts")
                .or_else(|| event["content"].get("redacts"))?
                .as_str()?;
            Some((target.to_owned(), event.clone()))
        })
        .collect();
    for (id, redaction) in redactions {
        if let Some(index) = positions.get(&id).copied() &&
            matches!(result[index]["type"].as_str(), Some("m.room.message" | "m.reaction"))
        {
            result[index]["content"] = json!({});
            result[index]["unsigned"]["redacted_because"] = redaction;
        }
    }
    result
}

fn limit(query: &BTreeMap<String, String>) -> usize {
    query
        .get("limit")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(50)
        .clamp(1, 512)
}

fn boundary(query: &BTreeMap<String, String>, size: usize) -> Option<usize> {
    query
        .get("from")?
        .strip_prefix("window-")?
        .parse::<usize>()
        .ok()
        .map(|index| index.min(size))
}

pub(super) fn context(
    inner: &mut Inner,
    room: &str,
    event: &str,
    query: &BTreeMap<String, String>,
) -> Option<Value> {
    let events = events(inner, room);
    let focus = events.iter().position(|value| value["event_id"].as_str() == Some(event))?;
    let before = limit(query) / 2;
    let begin = focus.saturating_sub(before);
    let end = (focus + 1 + limit(query) - before).min(events.len());
    record_history_served(inner, room, &events[begin..end], true);
    inner.snapshot.context_events_served += end - begin;
    Some(json!({"event":events[focus],
        "events_before":events[begin..focus].iter().rev().collect::<Vec<_>>(),
        "events_after":&events[focus+1..end],
        "start":(begin>0).then(||format!("window-{begin}")),
        "end":(end<events.len()).then(||format!("window-{end}")),
        "state":inner.options.rooms.get(room).map(|room|room.state.clone()).unwrap_or_default()}))
}

pub(super) fn messages(
    inner: &mut Inner,
    room: &str,
    query: &BTreeMap<String, String>,
) -> Option<Value> {
    let events = events(inner, room);
    let from = boundary(query, events.len())?;
    let forward = query.get("dir").is_some_and(|value| value == "f");
    let (begin, end) = if forward {
        (from, (from + limit(query)).min(events.len()))
    } else {
        (from.saturating_sub(limit(query)), from)
    };
    record_history_served(inner, room, &events[begin..end], false);
    let chunk: Vec<_> = if forward {
        events[begin..end].iter().collect()
    } else {
        events[begin..end].iter().rev().collect()
    };
    if forward {
        inner.snapshot.forward_events_served += chunk.len();
    }
    let next = if forward {
        (end < events.len()).then(|| format!("window-{end}"))
    } else {
        (begin > 0).then(|| format!("window-{begin}"))
    };
    Some(json!({"start":query["from"],"end":next,"chunk":chunk,"state":[]}))
}

pub(super) fn thread(
    inner: &mut Inner,
    room: &str,
    root: &str,
    query: &BTreeMap<String, String>,
) -> Value {
    let events = events(inner, room);
    let forward = query.get("dir").is_some_and(|value| value == "f");
    let from = boundary(query, events.len()).unwrap_or(if forward { 0 } else { events.len() });
    let indices: Vec<_> = (0..events.len())
        .filter(|index| {
            let relation = &events[*index]["content"]["m.relates_to"];
            relation["rel_type"] == "m.thread" &&
                relation["event_id"] == root &&
                if forward {
                    *index >= from
                } else {
                    *index < from
                }
        })
        .collect();
    let selected: Vec<_> = if forward {
        indices.into_iter().take(limit(query)).collect()
    } else {
        indices.into_iter().rev().take(limit(query)).collect()
    };
    let next = selected.last().and_then(|index| {
        let next = if forward { index + 1 } else { *index };
        (next > 0 && next < events.len()).then(|| format!("window-{next}"))
    });
    json!({"chunk":selected.iter().map(|index|&events[*index]).collect::<Vec<_>>(),"next_batch":next})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Inner {
        let event = |id: usize| json!({"event_id":format!("${id}"),"type":"m.room.message","origin_server_ts":20-id,"content":{"msgtype":"m.text","body":format!("event {id}")}});
        let mut inner = Inner {
            options: MatrixOptions {
                rooms: BTreeMap::from([("!window:example.invalid".into(), Room {
                    timeline: (4..8).map(event).collect(),
                    ..Default::default()
                })]),
                ..Default::default()
            },
            controls: Controls::default(),
            snapshot: MatrixSnapshot::default(),
            tokens: BTreeMap::new(),
            device_keys: BTreeMap::new(),
        };
        inner
            .controls
            .room_history
            .insert("!window:example.invalid".into(), (0..=4).rev().map(event).collect());
        record(&mut inner, "!window:example.invalid", &(6..10).map(event).collect::<Vec<_>>());
        inner
    }

    #[test]
    fn context_and_bidirectional_tokens_preserve_order_despite_clock_skew_and_overlap() {
        let mut inner = fixture();
        let query = BTreeMap::from([("limit".into(), "4".into())]);
        let response = context(&mut inner, "!window:example.invalid", "$5", &query).unwrap();
        assert_eq!(response["events_before"][0]["event_id"], "$4");
        assert_eq!(response["events_before"][1]["event_id"], "$3");
        assert_eq!(response["events_after"][0]["event_id"], "$6");
        assert_eq!(response["start"], "window-3");
        assert_eq!(response["end"], "window-8");
        let back = messages(
            &mut inner,
            "!window:example.invalid",
            &BTreeMap::from([
                ("from".into(), "window-3".into()),
                ("dir".into(), "b".into()),
            ]),
        )
        .unwrap();
        assert_eq!(
            back["chunk"]
                .as_array()
                .unwrap()
                .iter()
                .map(|event| event["event_id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["$2", "$1", "$0"]
        );
        assert!(back["end"].is_null());
        let forward = messages(
            &mut inner,
            "!window:example.invalid",
            &BTreeMap::from([
                ("from".into(), "window-8".into()),
                ("dir".into(), "f".into()),
            ]),
        )
        .unwrap();
        assert_eq!(forward["chunk"][0]["event_id"], "$8");
        assert_eq!(forward["chunk"][1]["event_id"], "$9");
        assert!(forward["end"].is_null());
    }

    #[test]
    fn overlapping_context_and_messages_count_each_configured_history_id_once() {
        let mut inner = fixture();
        let room = "!window:example.invalid";
        let query = BTreeMap::from([("limit".into(), "4".into())]);
        context(&mut inner, room, "$5", &query).unwrap();
        context(&mut inner, room, "$5", &query).unwrap();
        assert_eq!(inner.snapshot.history_via_context, 4);
        assert_eq!(inner.snapshot.history_ids_served[room].len(), 2);
        messages(
            &mut inner,
            room,
            &BTreeMap::from([
                ("from".into(), "window-3".into()),
                ("dir".into(), "b".into()),
            ]),
        )
        .unwrap();
        assert_eq!(inner.snapshot.history_via_messages, 3);
        assert_eq!(
            inner.snapshot.history_ids_served[room],
            (0..=4).map(|index| format!("${index}")).collect::<BTreeSet<_>>()
        );
    }

    #[test]
    fn context_applies_canonical_redaction_without_timestamp_sorting() {
        let mut inner = fixture();
        record(&mut inner, "!window:example.invalid", &[
            json!({"event_id":"$redact","type":"m.room.redaction","redacts":"$5","content":{}}),
        ]);
        let response =
            context(&mut inner, "!window:example.invalid", "$5", &BTreeMap::new()).unwrap();
        assert_eq!(response["event"]["content"], json!({}));
        assert_eq!(response["event"]["unsigned"]["redacted_because"]["event_id"], "$redact");
        assert!(
            context(&mut inner, "!window:example.invalid", "$missing", &BTreeMap::new()).is_none()
        );
    }
}

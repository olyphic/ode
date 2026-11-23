//! Conservative grouping and compact metadata; message bodies remain literal Matrix text.
use chrono::{DateTime, NaiveDateTime};
use matrix_sdk::ruma::UserId;

use super::model::{ContentNoticeKind, MessageItem, SendQueueItem};

/// Controlled presentation text; remote technical identifiers stay in More details.
pub(super) fn content_label(message: &MessageItem) -> Option<&'static str> {
    Some(match message.content_notice.as_ref()?.kind {
        ContentNoticeKind::Unsupported => "Unsupported message",
        ContentNoticeKind::Invalid => "Message could not be read",
    })
}

pub(super) fn content_explanation(message: &MessageItem) -> Option<&'static str> {
    Some(match message.content_notice.as_ref()?.kind {
        ContentNoticeKind::Unsupported => "This message uses a format ode cannot display yet.",
        ContentNoticeKind::Invalid => "The message data could not be read.",
    })
}

/// Notice-only cards have one label, not an extra empty text row or repeated fallback.
pub(super) fn body_text(message: &MessageItem, inspecting: bool) -> Option<&str> {
    let body = if inspecting {
        message.inspection_body.as_deref().unwrap_or(&message.body)
    } else {
        &message.body
    };
    if let Some(label) = content_label(message) {
        let trimmed = body.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(label) {
            return None;
        }
    }
    Some(body)
}

pub(super) struct Presentation {
    pub grouped: bool,
    pub date: Option<String>,
    pub sender: String,
    pub own_label: Option<&'static str>,
    pub time: String,
}

fn queue_status(queue: &SendQueueItem) -> String {
    if queue.error.is_some() {
        return "failed".into();
    }
    match &queue.upload {
        Some(upload) if upload.finished => "sending…".into(),
        Some(upload) if upload.total > 0 && upload.current >= upload.total => {
            "waiting for server…".into()
        },
        Some(upload) if upload.total > 0 => {
            let percent = u128::from(upload.current) * 100 / u128::from(upload.total);
            format!("uploading {percent}%")
        },
        Some(_) => "uploading…".into(),
        None => "queued…".into(),
    }
}

pub(super) fn upload_detail(message: &MessageItem) -> Option<String> {
    let queue = message.send_queue.as_ref()?;
    if queue.error.is_some() {
        return None;
    }
    let upload = queue.upload.as_ref().filter(|upload| !upload.finished)?;
    if upload.total == 0 {
        return Some(format!("{} uploaded", super::upload_limits::binary_size(upload.current)));
    }
    let current = upload.current.min(upload.total);
    for (divisor, unit) in [
        (1_u64 << 60, "EiB"),
        (1 << 50, "PiB"),
        (1 << 40, "TiB"),
        (1 << 30, "GiB"),
        (1 << 20, "MiB"),
        (1 << 10, "KiB"),
    ] {
        if upload.total >= divisor {
            return Some(format!(
                "{:.1} / {:.1} {unit}",
                current as f64 / divisor as f64,
                upload.total as f64 / divisor as f64
            ));
        }
    }
    Some(format!("{current} / {} B", upload.total))
}

fn dated_time(message: &MessageItem) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(&message.time, "%Y-%m-%d %H:%M").ok()
}

pub(super) fn present(
    index: usize,
    message: &MessageItem,
    previous: Option<(usize, &MessageItem)>,
) -> Presentation {
    let dated = dated_time(message);
    let previous_date = previous.and_then(|(_, previous)| dated_time(previous));
    let grouped = previous.is_some_and(|(previous_index, previous)| {
        previous_index.checked_add(1) == Some(index) &&
            message.groupable &&
            previous.groupable &&
            message.content_notice.is_none() &&
            previous.content_notice.is_none() &&
            <&UserId>::try_from(message.sender_id.as_str()).is_ok() &&
            message.sender_id == previous.sender_id &&
            message.own == previous.own &&
            dated.zip(previous_date).is_some_and(|(current, previous)| {
                current.date() == previous.date() && current >= previous
            }) &&
            message
                .timestamp_ms
                .zip(previous.timestamp_ms)
                .is_some_and(|(current, previous)| {
                    DateTime::from_timestamp_millis(current).is_some() &&
                        DateTime::from_timestamp_millis(previous).is_some() &&
                        current
                            .checked_sub(previous)
                            .is_some_and(|elapsed| (0..=300_000).contains(&elapsed))
                })
    });
    let date = dated
        .filter(|current| previous_date.is_none_or(|previous| previous.date() != current.date()))
        .map(|date| date.format("%b %-d, %Y").to_string());
    let time = dated
        .map(|time| time.format("%H:%M").to_string())
        .unwrap_or_else(|| message.time.clone());
    let sender = if !message.sender.trim().is_empty() {
        message.sender.clone()
    } else if !message.sender_id.is_empty() {
        message.sender_id.clone()
    } else {
        "Unknown sender".into()
    };
    Presentation {
        grouped,
        date,
        own_label: (message.own && !sender.eq_ignore_ascii_case("you")).then_some("you"),
        sender,
        time: if let Some(queue) = &message.send_queue {
            let state = queue_status(queue);
            if time.is_empty() {
                state
            } else {
                format!("{time} · {state}")
            }
        } else if message.pending {
            if time.is_empty() {
                "sending…".into()
            } else {
                format!("{time} · sending…")
            }
        } else {
            time
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(time: &str) -> MessageItem {
        MessageItem {
            sender: "Alice".into(),
            sender_id: "@alice:example.org".into(),
            time: time.into(),
            timestamp_ms: NaiveDateTime::parse_from_str(time, "%Y-%m-%d %H:%M")
                .ok()
                .map(|date| date.and_utc().timestamp_millis()),
            groupable: true,
            ..Default::default()
        }
    }

    #[test]
    fn only_adjacent_known_messages_inside_the_same_day_and_five_minute_window_group() {
        let first = message("2026-11-18 09:40");
        let second = message("2026-11-18 09:45");
        let presentation = present(1, &second, Some((0, &first)));
        assert!(presentation.grouped);
        assert_eq!(presentation.time, "09:45");
        assert!(presentation.date.is_none());
        assert!(
            !present(2, &second, Some((0, &first))).grouped,
            "hidden search context must break grouping"
        );
        assert!(!present(1, &message("2026-11-18 09:46"), Some((0, &first))).grouped);
        assert!(!present(1, &message("2026-11-18 09:39"), Some((0, &first))).grouped);
        let next_day =
            present(1, &message("2026-11-19 00:00"), Some((0, &message("2026-11-18 23:59"))));
        assert!(!next_day.grouped);
        assert_eq!(next_day.date.as_deref(), Some("Nov 19, 2026"));
    }

    #[test]
    fn display_names_do_not_merge_distinct_senders_or_unknown_system_events() {
        let first = message("2026-11-18 09:40");
        let mut second = message("2026-11-18 09:41");
        second.sender_id = "@different:example.org".into();
        assert!(!present(1, &second, Some((0, &first))).grouped);
        second.sender_id = first.sender_id.clone();
        second.groupable = false;
        assert!(!present(1, &second, Some((0, &first))).grouped);
        assert!(!present(1, &first, Some((0, &second))).grouped);
        second.groupable = true;
        second.sender_id = "Alice".into();
        assert!(!present(1, &second, Some((0, &first))).grouped);
    }

    #[test]
    fn ambiguous_or_missing_time_stays_visible_and_never_groups() {
        let first = message("2026-11-18 09:40");
        let mut second = message("2026-11-18 09:41");
        second.timestamp_ms = None;
        assert!(!present(1, &second, Some((0, &first))).grouped);
        second.timestamp_ms = first.timestamp_ms;
        second.time = "09:41".into();
        let presentation = present(1, &second, Some((0, &first)));
        assert!(!presentation.grouped);
        assert_eq!(presentation.time, "09:41");
        assert!(presentation.date.is_none());
        second.time = "unknown time".into();
        assert_eq!(present(1, &second, Some((0, &first))).time, "unknown time");
    }

    #[test]
    fn pending_messages_keep_status_and_own_identity_is_quiet() {
        let mut item = message("2026-11-18 09:40");
        item.own = true;
        item.pending = true;
        let presentation = present(0, &item, None);
        assert_eq!(presentation.sender, "Alice");
        assert_eq!(presentation.own_label, Some("you"));
        assert_eq!(presentation.time, "09:40 · sending…");
        item.sender = "You".into();
        assert_eq!(present(0, &item, None).own_label, None);
    }
}

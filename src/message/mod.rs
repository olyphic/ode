// Modified for ode in 2026; derived from iamb. See NOTICE for attribution.
//! Matrix message data, relations, edits and plain-text fallbacks.
use chrono::{DateTime, Local as LocalTz};
use matrix_sdk::ruma::OwnedTransactionId;
use matrix_sdk::ruma::events::poll::start::RedactedPollStartEvent;
use matrix_sdk::ruma::events::poll::unstable_start::RedactedUnstablePollStartEvent;
use matrix_sdk::ruma::events::room::encrypted::{
    OriginalRoomEncryptedEvent,
    RedactedRoomEncryptedEvent,
    RoomEncryptedEvent,
};
use matrix_sdk::ruma::events::room::message::sanitize::remove_plain_reply_fallback;
use matrix_sdk::ruma::events::room::message::{
    RedactedRoomMessageEvent,
    RoomMessageEvent,
    RoomMessageEventContentWithoutRelation,
};
use matrix_sdk::ruma::events::room::redaction::SyncRoomRedactionEvent;
use matrix_sdk::ruma::events::sticker::{OriginalStickerEvent, RedactedStickerEvent, StickerEvent};
use matrix_sdk::ruma::events::{AnyRedactionEvent, MessageLikeEvent, RedactedUnsigned};
use matrix_sdk::send_queue::SendHandle;

use crate::base::MessageEdits;
use crate::message::poll::{Poll, UnstablePoll};
use crate::message::state::body_cow_state;
use crate::prelude::*;
mod compose;
pub mod poll;
mod state;
pub use self::compose::text_to_message;

/// The key used for uniquely identifying messages within a room and its threads.
///
/// SDK timeline position sorts remote messages. Timestamps remain display data;
/// relation keys use order zero so edit/poll precedence keeps its protocol semantics.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub struct MessageKey {
    pub order: i64,
    pub ts: MessageTimeStamp,
    pub id: MessageId,
}

#[derive(Default)]
pub struct Messages(BTreeMap<MessageKey, Message>);

impl Deref for Messages {
    type Target = BTreeMap<MessageKey, Message>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Messages {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Messages {
    pub fn into_entries(self) -> BTreeMap<MessageKey, Message> {
        self.0
    }
    #[cfg(test)]
    pub fn main() -> Self {
        Self::default()
    }

    pub fn insert_message(&mut self, key: MessageKey, msg: impl Into<Message>) {
        let msg = msg.into();

        match self.0.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(msg);
            },
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                // A room key may arrive after the event. Preserve existing decoded messages and
                // their edits, but let that event's decrypted content replace its UTD placeholder.
                let redacted = matches!(
                    &msg.event,
                    MessageEvent::Redacted(..) | MessageEvent::EncryptedRedacted(_)
                ) || matches!(&msg.event, MessageEvent::State(event) if event.is_redacted());
                if redacted ||
                    (matches!(
                        entry.get().event,
                        MessageEvent::EncryptedOriginal(_) | MessageEvent::ContentFallback(_)
                    ) && !matches!(msg.event, MessageEvent::EncryptedOriginal(_)))
                {
                    entry.insert(msg);
                }
            },
        }
    }
}

/// Macro rule extraction the text caption of a File / Image / Audio / Video
macro_rules! display_file_to_text {
    ( $msgtype:ident, $content:expr ) => {{
        if $content
            .filename
            .as_ref()
            .is_none_or(|filename| *filename == $content.body)
        {
            return Cow::Borrowed("");
        }
        $content.body.as_str()
    }};
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Hash)]
pub enum MessageId {
    Origin(OwnedEventId),
    Local(OwnedTransactionId),
}

impl Display for MessageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MessageId::Origin(id) => write!(f, "{}", id),
            MessageId::Local(id) => write!(f, "{}", id),
        }
    }
}

impl From<OwnedEventId> for MessageId {
    fn from(value: OwnedEventId) -> Self {
        Self::Origin(value)
    }
}

impl From<OwnedTransactionId> for MessageId {
    fn from(value: OwnedTransactionId) -> Self {
        Self::Local(value)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub struct MessageTimeStamp(pub MilliSecondsSinceUnixEpoch);
impl MessageTimeStamp {
    pub(crate) fn as_datetime(self) -> DateTime<LocalTz> {
        let time = i64::from(self.0.0) / 1000;
        let time = DateTime::from_timestamp(time, 0).unwrap_or_default();
        time.into()
    }

    pub fn show_datetime(self) -> String {
        self.as_datetime().format("%Y-%m-%d %H:%M").to_string()
    }
}
impl From<MilliSecondsSinceUnixEpoch> for MessageTimeStamp {
    fn from(millis: MilliSecondsSinceUnixEpoch) -> Self {
        Self(millis)
    }
}

fn redaction_reason_event(ev: SyncRoomRedactionEvent) -> Option<String> {
    let SyncRoomRedactionEvent::Original(ev) = ev else {
        return None;
    };

    ev.content.reason
}

fn has_reply_fallback(relation: Option<&Relation<RoomMessageEventContentWithoutRelation>>) -> bool {
    matches!(
        relation,
        Some(Relation::Reply(_) | Relation::Thread(Thread { in_reply_to: Some(_), .. }))
    )
}

pub fn strip_reply_fallback(msgtype: &mut MessageType) {
    let body = remove_plain_reply_fallback(msgtype.body());
    if body == msgtype.body() {
        return;
    }
    // Reconstruct through Ruma so custom msgtypes and every typed media field survive.
    if let Ok(normalized) =
        MessageType::new(msgtype.msgtype(), body.to_owned(), msgtype.data().into_owned())
    {
        *msgtype = normalized;
    }
}

/// A presentation placeholder for a real SDK event whose content we cannot decode/render.
/// It deliberately retains no content payload, parser error, or attachment fields.
#[derive(Clone, Debug)]
pub struct ContentFallback {
    pub event_id: OwnedEventId,
    pub event_type: String,
    pub message_type: Option<String>,
    pub invalid: bool,
}

#[derive(Clone, Debug)]
pub enum MessageEvent {
    ContentFallback(Box<ContentFallback>),
    EncryptedOriginal(Box<OriginalRoomEncryptedEvent>),
    EncryptedRedacted(Box<RedactedRoomEncryptedEvent>),
    Original(Box<OriginalRoomMessageEvent>, MessageEdits),
    Redacted(OwnedEventId, Option<String>),
    State(Box<AnySyncStateEvent>),
    Sticker(Box<OriginalStickerEvent>),
    Local(OwnedTransactionId, SendHandle, Box<RoomMessageEventContent>),
    Poll(Box<Poll>),
    UnstablePoll(Box<UnstablePoll>),
}

impl MessageEvent {
    pub fn local_transaction_id(&self) -> Option<&matrix_sdk::ruma::TransactionId> {
        match self {
            Self::Local(transaction, _, _) => Some(transaction),
            _ => None,
        }
    }

    pub fn local_send_handle(&self) -> Option<&SendHandle> {
        match self {
            Self::Local(_, handle, _) => Some(handle),
            _ => None,
        }
    }

    pub fn event_id(&self) -> Option<&EventId> {
        let event_id = match self {
            MessageEvent::ContentFallback(event) => event.event_id.as_ref(),
            MessageEvent::EncryptedOriginal(ev) => ev.event_id.as_ref(),
            MessageEvent::EncryptedRedacted(ev) => ev.event_id.as_ref(),
            MessageEvent::Original(ev, _) => ev.event_id.as_ref(),
            MessageEvent::Redacted(event_id, _) => event_id.as_ref(),
            MessageEvent::State(ev) => ev.event_id(),
            MessageEvent::Local(..) => return None,
            MessageEvent::Sticker(ev, ..) => ev.event_id.as_ref(),
            MessageEvent::Poll(ev) => ev.event_id(),
            MessageEvent::UnstablePoll(ev) => ev.event_id(),
        };

        Some(event_id)
    }

    pub fn msgtype(&self) -> Option<&MessageType> {
        match self {
            MessageEvent::Original(ev, edits) => {
                edits
                    .last_key_value()
                    .map(|(_, ev)| &ev.msgtype)
                    .or(Some(&ev.content.msgtype))
            },
            MessageEvent::Local(_, _, content) => Some(&content.msgtype),
            MessageEvent::ContentFallback(..) |
            MessageEvent::EncryptedOriginal(..) |
            MessageEvent::EncryptedRedacted(..) |
            MessageEvent::Redacted(..) |
            MessageEvent::State(..) |
            MessageEvent::Sticker(..) |
            MessageEvent::Poll(..) |
            MessageEvent::UnstablePoll(..) => None,
        }
    }

    pub fn body(&self) -> Cow<'_, str> {
        match self {
            MessageEvent::ContentFallback(_) => "".into(),
            MessageEvent::EncryptedOriginal(_) => "[Unable to decrypt message]".into(),
            MessageEvent::Original(ev, edits) => {
                let msgtype = edits
                    .last_key_value()
                    .map(|(_, ev)| &ev.msgtype)
                    .unwrap_or(&ev.content.msgtype);
                body_cow_content(msgtype)
            },
            MessageEvent::EncryptedRedacted(ev) => {
                body_cow_reason(redaction_reason_unsigned(&ev.unsigned).as_deref())
            },
            MessageEvent::Redacted(_, reason) => body_cow_reason(reason.as_deref()),
            MessageEvent::Sticker(ev, ..) => body_cow_sticker(ev),
            MessageEvent::State(ev) => body_cow_state(ev),
            MessageEvent::Local(_, _, content) => body_cow_content(&content.msgtype),
            MessageEvent::Poll(poll) => poll.body_cow(),
            MessageEvent::UnstablePoll(poll) => poll.body_cow(),
        }
    }

    fn redact(&mut self, redaction: SyncRoomRedactionEvent) {
        match self {
            MessageEvent::ContentFallback(event) => {
                *self = MessageEvent::Redacted(
                    event.event_id.clone(),
                    redaction_reason_event(redaction),
                );
            },
            MessageEvent::EncryptedOriginal(event) => {
                *self = MessageEvent::Redacted(
                    event.event_id.clone(),
                    redaction_reason_event(redaction),
                );
            },
            MessageEvent::EncryptedRedacted(_) => return,
            MessageEvent::Redacted(_, _) => return,
            MessageEvent::State(event) => {
                *self = MessageEvent::Redacted(
                    event.event_id().to_owned(),
                    redaction_reason_event(redaction),
                );
            },
            MessageEvent::Sticker(ev, ..) => {
                let event_id = ev.event_id.to_owned();
                let reason = redaction_reason_event(redaction);
                *self = MessageEvent::Redacted(event_id, reason);
            },
            MessageEvent::Local(..) => return,
            MessageEvent::Original(ev, _) => {
                let event_id = ev.event_id.to_owned();
                let reason = redaction_reason_event(redaction);
                *self = MessageEvent::Redacted(event_id, reason);
            },
            MessageEvent::Poll(ev) => {
                let event_id = ev.event_id().to_owned();
                let reason = redaction_reason_event(redaction);
                *self = MessageEvent::Redacted(event_id, reason);
            },
            MessageEvent::UnstablePoll(ev) => {
                let event_id = ev.event_id().to_owned();
                let reason = redaction_reason_event(redaction);
                *self = MessageEvent::Redacted(event_id, reason);
            },
        }
    }
}

fn body_cow_content(msgtype: &MessageType) -> Cow<'_, str> {
    let s = match msgtype {
        MessageType::Text(content) => content.body.as_str(),
        MessageType::VerificationRequest(_) => "[Verification Request]",
        MessageType::Emote(content) => content.body.as_ref(),
        MessageType::Notice(content) => content.body.as_str(),
        MessageType::ServerNotice(content) => content.body.as_str(),

        MessageType::Audio(content) => {
            display_file_to_text!(Audio, content)
        },
        MessageType::File(content) => {
            display_file_to_text!(File, content)
        },
        MessageType::Image(content) => {
            display_file_to_text!(Image, content)
        },
        MessageType::Video(content) => {
            display_file_to_text!(Video, content)
        },
        _ => msgtype.body(),
    };

    Cow::Borrowed(s)
}

fn body_cow_sticker(sticker: &OriginalStickerEvent) -> Cow<'_, str> {
    Cow::Owned(format!("* sent a sticker: {}", sticker.content.body))
}

fn redaction_reason_unsigned(unsigned: &RedactedUnsigned) -> Option<String> {
    let ev = unsigned.redacted_because.deserialize().ok()?;

    let AnyRedactionEvent::RoomRedaction(ev) = ev else {
        return None;
    };

    ev.content.reason
}

fn body_cow_reason(reason: Option<&str>) -> Cow<'static, str> {
    if let Some(r) = reason {
        Cow::Owned(format!("[Redacted: {r:?}]"))
    } else {
        Cow::Borrowed("[Redacted]")
    }
}

pub struct Message {
    pub event: MessageEvent,
    pub sender: OwnedUserId,
    pub timestamp: MessageTimeStamp,
    /// SDK decryption provenance, never inferred from server-controlled JSON.
    pub was_encrypted: bool,
}
impl Message {
    pub fn new(mut event: MessageEvent, sender: OwnedUserId, timestamp: MessageTimeStamp) -> Self {
        // Normalize once when entering the domain model. Re-inserting/cloning a model
        // message must not strip a second, user-authored quote from its actual body.
        match &mut event {
            MessageEvent::Original(event, _)
                if has_reply_fallback(event.content.relates_to.as_ref()) =>
            {
                strip_reply_fallback(&mut event.content.msgtype)
            },
            MessageEvent::Local(_, _, content)
                if has_reply_fallback(content.relates_to.as_ref()) =>
            {
                strip_reply_fallback(&mut content.msgtype)
            },
            _ => {},
        }
        Self { event, sender, timestamp, was_encrypted: false }
    }
    pub fn redact(&mut self, redaction: SyncRoomRedactionEvent) {
        self.event.redact(redaction);
    }
    pub fn set_edits(&mut self, new_edits: MessageEdits) {
        if let MessageEvent::Original(event, edits) = &mut self.event {
            *edits = new_edits;
            if has_reply_fallback(event.content.relates_to.as_ref()) {
                for edit in edits.values_mut() {
                    strip_reply_fallback(&mut edit.msgtype);
                }
            }
        }
    }
    pub fn insert_edit(
        &mut self,
        key: MessageKey,
        mut edit: RoomMessageEventContentWithoutRelation,
    ) {
        if let MessageEvent::Original(event, edits) = &mut self.event {
            if has_reply_fallback(event.content.relates_to.as_ref()) {
                strip_reply_fallback(&mut edit.msgtype);
            }
            edits.insert(key, edit);
        }
    }
    pub fn remove_edit(&mut self, key: &MessageKey) {
        if let MessageEvent::Original(_, edits) = &mut self.event {
            edits.remove(key);
        }
    }
}
impl From<RoomEncryptedEvent> for Message {
    fn from(event: RoomEncryptedEvent) -> Self {
        let timestamp = event.origin_server_ts().into();
        let user_id = event.sender().to_owned();
        let content = match event {
            RoomEncryptedEvent::Original(ev) => MessageEvent::EncryptedOriginal(ev.into()),
            RoomEncryptedEvent::Redacted(ev) => MessageEvent::EncryptedRedacted(ev.into()),
        };

        Message::new(content, user_id, timestamp)
    }
}

impl From<OriginalRoomMessageEvent> for Message {
    fn from(event: OriginalRoomMessageEvent) -> Self {
        let timestamp = event.origin_server_ts.into();
        let user_id = event.sender.clone();
        let content = MessageEvent::Original(event.into(), Default::default());

        Message::new(content, user_id, timestamp)
    }
}

impl From<RedactedRoomMessageEvent> for Message {
    fn from(event: RedactedRoomMessageEvent) -> Self {
        let timestamp = event.origin_server_ts.into();
        let user_id = event.sender.clone();

        let event_id = event.event_id;
        let reason = redaction_reason_unsigned(&event.unsigned);
        let content = MessageEvent::Redacted(event_id, reason);

        Message::new(content, user_id, timestamp)
    }
}

impl From<RoomMessageEvent> for Message {
    fn from(event: RoomMessageEvent) -> Self {
        match event {
            RoomMessageEvent::Original(ev) => ev.into(),
            RoomMessageEvent::Redacted(ev) => ev.into(),
        }
    }
}

impl From<RedactedPollStartEvent> for Message {
    fn from(event: RedactedPollStartEvent) -> Self {
        let timestamp = event.origin_server_ts.into();
        let user_id = event.sender.clone();

        let event_id = event.event_id;
        let reason = redaction_reason_unsigned(&event.unsigned);
        let content = MessageEvent::Redacted(event_id, reason);

        Message::new(content, user_id, timestamp)
    }
}

impl From<RedactedUnstablePollStartEvent> for Message {
    fn from(event: RedactedUnstablePollStartEvent) -> Self {
        let timestamp = event.origin_server_ts.into();
        let user_id = event.sender.clone();

        let event_id = event.event_id;
        let reason = redaction_reason_unsigned(&event.unsigned);
        let content = MessageEvent::Redacted(event_id, reason);

        Message::new(content, user_id, timestamp)
    }
}

impl From<AnySyncStateEvent> for Message {
    fn from(event: AnySyncStateEvent) -> Self {
        let timestamp = event.origin_server_ts().into();
        let user_id = event.sender().to_owned();
        let event = MessageEvent::State(event.into());

        Message::new(event, user_id, timestamp)
    }
}

impl From<OriginalStickerEvent> for Message {
    fn from(event: OriginalStickerEvent) -> Self {
        let timestamp = event.origin_server_ts.into();
        let sender = event.sender.clone();
        Self::new(MessageEvent::Sticker(event.into()), sender, timestamp)
    }
}
impl From<RedactedStickerEvent> for Message {
    fn from(event: RedactedStickerEvent) -> Self {
        let timestamp = event.origin_server_ts.into();
        let user_id = event.sender.clone();

        let event_id = event.event_id;
        let reason = redaction_reason_unsigned(&event.unsigned);
        let content = MessageEvent::Redacted(event_id, reason);

        Message::new(content, user_id, timestamp)
    }
}

impl From<StickerEvent> for Message {
    fn from(event: StickerEvent) -> Self {
        match event {
            MessageLikeEvent::Original(ev) => ev.into(),
            MessageLikeEvent::Redacted(ev) => ev.into(),
        }
    }
}

impl Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", self.event.body())
    }
}

#[cfg(test)]
mod tests {
    use matrix_sdk::ruma::events::relation::Reply;
    use matrix_sdk::ruma::events::room::message::TextMessageEventContent;

    use super::*;
    use crate::tests::*;
    #[test]
    fn decrypted_content_upgrades_only_its_encrypted_placeholder_and_preserves_later_edits() {
        let original = mock_message1();
        let MessageEvent::Original(event, _) = &original.event else {
            unreachable!()
        };
        let encrypted: RoomEncryptedEvent = serde_json::from_value(serde_json::json!({
            "type":"m.room.encrypted", "room_id":event.room_id, "event_id":event.event_id,
            "sender":event.sender, "origin_server_ts":event.origin_server_ts,
            "content":{"algorithm":"m.megolm.v1.aes-sha2","ciphertext":"synthetic","sender_key":"synthetic","device_id":"TEST","session_id":"synthetic"}
        })).unwrap();
        let mut messages = Messages::main();
        messages.insert_message(MSG1_KEY.clone(), encrypted.clone());
        assert!(matches!(
            messages.get(&*MSG1_KEY).unwrap().event,
            MessageEvent::EncryptedOriginal(_)
        ));
        messages.insert_message(MSG1_KEY.clone(), mock_message1());
        assert_eq!(messages.get(&*MSG1_KEY).unwrap().event.body(), original.event.body());
        let mut edited = mock_message1();
        if let MessageEvent::Original(_, edits) = &mut edited.event {
            edits.insert(
                MSG2_KEY.clone(),
                serde_json::from_value(
                    serde_json::json!({"msgtype":"m.text","body":"edited after delivery"}),
                )
                .unwrap(),
            );
        }
        *messages.get_mut(&*MSG1_KEY).unwrap() = edited;
        messages.insert_message(MSG1_KEY.clone(), original);
        messages.insert_message(MSG1_KEY.clone(), encrypted);
        assert_eq!(messages.get(&*MSG1_KEY).unwrap().event.body(), "edited after delivery");
        assert_eq!(messages.len(), 1);
    }

    #[test]
    fn test_has_reply_fallback() {
        let root = OwnedEventId::try_from("$root:example.org").unwrap();
        let target = OwnedEventId::try_from("$target:example.org").unwrap();

        let reply: Relation<RoomMessageEventContentWithoutRelation> =
            Relation::Reply(Reply::with_event_id(target.clone()));
        assert!(has_reply_fallback(Some(&reply)));

        let thread_reply: Relation<RoomMessageEventContentWithoutRelation> =
            Relation::Thread(Thread::reply(root.clone(), target.clone()));
        assert!(has_reply_fallback(Some(&thread_reply)));

        let thread_fallback: Relation<RoomMessageEventContentWithoutRelation> =
            Relation::Thread(Thread::plain(root.clone(), target));
        assert!(has_reply_fallback(Some(&thread_fallback)));

        let thread_without_fallback: Relation<RoomMessageEventContentWithoutRelation> =
            Relation::Thread(Thread::without_fallback(root));
        assert!(!has_reply_fallback(Some(&thread_without_fallback)));
        assert!(!has_reply_fallback(None));
    }

    #[test]
    fn test_strip_reply_fallback() {
        let body = "> <@user:example.org> quoted text\n> more quoted text\n\nreply";
        let mut msgtype = MessageType::Text(TextMessageEventContent::plain(body));

        strip_reply_fallback(&mut msgtype);
        assert_eq!(msgtype.body(), "reply");
    }

    #[test]
    fn reply_fallback_is_normalized_once_for_text_notice_custom_and_media() {
        for kind in ["m.text", "m.notice", "vendor.custom", "m.image"] {
            let content=serde_json::from_value(serde_json::json!({"msgtype":kind,"body":"> <@user:example.org> ancestor\n\n> <@quoted:example.org> authored quote\n\nActual answer","url":"mxc://example.org/image","vendor.extra":7,"m.relates_to":{"m.in_reply_to":{"event_id":"$ancestor"}}})).unwrap();
            let message = mock_room1_message(content, TEST_USER1.clone(), MSG1_KEY.clone());
            let expected = "> <@quoted:example.org> authored quote\n\nActual answer";
            assert_eq!(message.event.msgtype().unwrap().body(), expected, "{kind}");
            let mut messages = Messages::default();
            messages.insert_message(MSG1_KEY.clone(), message);
            assert_eq!(
                messages[&*MSG1_KEY].event.msgtype().unwrap().body(),
                expected,
                "insertion must not normalize {kind} twice"
            );
            if kind == "vendor.custom" {
                assert_eq!(messages[&*MSG1_KEY].event.msgtype().unwrap().data()["vendor.extra"], 7);
            }
        }
    }

    #[test]
    fn ordinary_edited_quotes_are_not_misidentified_as_reply_fallback() {
        let mut message = mock_message1();
        let body = "> <@quoted:example.org> user-authored quote\n\nComment";
        message.insert_edit(
            MSG2_KEY.clone(),
            serde_json::from_value(serde_json::json!({"msgtype":"m.text","body":body})).unwrap(),
        );
        assert_eq!(message.event.body(), body);
        let mut messages = Messages::default();
        messages.insert_message(MSG1_KEY.clone(), message);
        assert_eq!(messages[&*MSG1_KEY].event.body(), body);
    }

    #[test]
    fn raw_formatted_content_and_plain_bodies_survive_edit_replacement_and_removal() {
        let original = mock_room1_message(
            RoomMessageEventContent::new(MessageType::Text(TextMessageEventContent::html(
                "literal **original**",
                "<strong>original</strong>",
            ))),
            TEST_USER1.clone(),
            MSG1_KEY.clone(),
        );
        let mut message = original;
        message.insert_edit(
            MSG2_KEY.clone(),
            serde_json::from_value(serde_json::json!({
                "msgtype":"m.text", "body":"edited plain text", "format":"org.matrix.custom.html",
                "formatted_body":"<em>edited</em>"
            }))
            .unwrap(),
        );
        assert_eq!(message.event.body(), "edited plain text");
        let Some(MessageType::Text(content)) = message.event.msgtype() else {
            panic!("text edit")
        };
        assert_eq!(content.formatted.as_ref().unwrap().body, "<em>edited</em>");
        message.remove_edit(&MSG2_KEY);
        assert_eq!(message.event.body(), "literal **original**");
        let Some(MessageType::Text(content)) = message.event.msgtype() else {
            panic!("original text")
        };
        assert_eq!(content.formatted.as_ref().unwrap().body, "<strong>original</strong>");
    }

    #[test]
    fn state_events_keep_plain_descriptions_without_a_render_tree() {
        let event: AnySyncStateEvent = serde_json::from_value(serde_json::json!({
            "type":"m.room.topic", "state_key":"", "event_id":"$topic",
            "sender":"@sender:example.org", "origin_server_ts":123,
            "content":{"topic":"A useful topic"}
        }))
        .unwrap();
        let message = Message::from(event);
        assert_eq!(message.event.event_id().unwrap().as_str(), "$topic");
        assert!(message.event.body().contains("A useful topic"));
    }
}

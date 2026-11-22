// Modified for ode in 2026; derived from iamb. See NOTICE for attribution.
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use indexmap::IndexMap;
use matrix_sdk::ruma::events::poll::end::{OriginalPollEndEvent, PollEndEventContent};
use matrix_sdk::ruma::events::poll::response::OriginalPollResponseEvent;
use matrix_sdk::ruma::events::poll::start::{
    PollContentBlock,
    PollKind,
    PollStartEventContent,
    PollStartEventContentWithoutRelation,
};
use matrix_sdk::ruma::events::poll::unstable_end::{
    OriginalUnstablePollEndEvent,
    UnstablePollEndEventContent,
};
use matrix_sdk::ruma::events::poll::unstable_response::OriginalUnstablePollResponseEvent;
use matrix_sdk::ruma::events::poll::unstable_start::{
    NewUnstablePollStartEventContent,
    ReplacementUnstablePollStartEventContent,
    UnstablePollStartContentBlock,
};
use matrix_sdk::ruma::events::{OriginalMessageLikeEvent, poll};
use matrix_sdk::ruma::{
    EventId,
    MilliSecondsSinceUnixEpoch,
    OwnedEventId,
    OwnedRoomId,
    OwnedUserId,
    UserId,
};

use crate::message::{MessageKey, MessageTimeStamp};

const PLAINTEXT_FALLBACK: &str = "(Answer is missing plain text description)";

/// Indicates where an [EventId] lives in the poll.
#[derive(Clone, Debug)]
pub enum PollEventLocation {
    /// The [EventId] belongs to a replacement and has key [MessageKey].
    Replacement(MessageKey),
    /// The [EventId] belongs to a response and has key [MessageKey].
    Response(MessageKey),
    /// The [EventId] belongs to the end event.
    End(MessageKey),
}

/// Provenance comes from the SDK envelope, never a JSON field supplied by the server.
#[derive(Debug, Clone)]
pub(crate) struct PollIdentity {
    pub sender: OwnedUserId,
    pub room: OwnedRoomId,
    pub was_encrypted: bool,
}

impl PollIdentity {
    fn same_context(&self, other: &Self) -> bool {
        self.room == other.room && (!self.was_encrypted || other.was_encrypted)
    }

    fn accepts_edit(&self, other: &Self) -> bool {
        self.sender == other.sender && self.same_context(other)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PendingPollEdit<C> {
    pub identity: PollIdentity,
    pub content: C,
}

#[derive(Debug, Clone)]
struct PendingPollEnd<E> {
    identity: PollIdentity,
    can_redact: bool,
    event: E,
}

impl<E> PendingPollEnd<E> {
    fn applies_to(&self, original: &PollIdentity) -> bool {
        original.same_context(&self.identity) &&
            (original.sender == self.identity.sender || self.can_redact)
    }
}

/// The first entry in the tuples produced by the iterators is the answer id.
fn body_cow<'a>(
    kind: &'a PollKind,
    own_user_id: &'a UserId,
    question: &'a str,
    answers: impl IntoIterator<Item = (&'a str, &'a str)>,
    results: impl IntoIterator<Item = (&'a str, BTreeSet<&'a UserId>)>,
    ended: Option<MilliSecondsSinceUnixEpoch>,
) -> String {
    // map answer id to answer text and the char `'X'` if the user has selected this option or `' '`
    // otherwise
    let mut answers: IndexMap<_, _> = answers.into_iter().map(|(k, v)| (k, (v, ' '))).collect();

    let mut text = "Poll: ".to_string();
    text.push_str(question);

    let show_user_count = ended.is_some() || *kind == PollKind::Disclosed;
    for (id, users) in results {
        let Some((answer_text, selection_char)) = answers.get_mut(id) else {
            continue;
        };

        if users.contains(own_user_id) {
            *selection_char = 'X';
        }

        if show_user_count {
            write!(&mut text, "\n[{selection_char}] ({}) {answer_text}", users.len())
                .expect("writing to a String cannot return an error");
        }
    }

    if !show_user_count {
        for (answer_text, selection_char) in answers.values() {
            write!(&mut text, "\n[{selection_char}] {answer_text}")
                .expect("writing to a String cannot return an error");
        }
    }

    if let Some(ended_ts) = ended {
        let ended_time = MessageTimeStamp(ended_ts).as_datetime();

        write!(&mut text, "\nEnded: {}", ended_time.format("%c"))
            .expect("writing to a String cannot return an error");
    }

    text
}

/// All data related to a poll in an unsupported room version.
#[derive(Debug, Clone)]
pub struct Poll {
    identity: PollIdentity,
    event_id: OwnedEventId,
    own_user_id: OwnedUserId,
    pub start: PollStartEventContent,
    pub(crate) replacements:
        BTreeMap<MessageKey, PendingPollEdit<PollStartEventContentWithoutRelation>>,

    pub responses: BTreeMap<MessageKey, OriginalPollResponseEvent>,

    ends: BTreeMap<MessageKey, PendingPollEnd<OriginalMessageLikeEvent<PollEndEventContent>>>,
}

impl Poll {
    pub(crate) fn new(
        event_id: OwnedEventId,
        own_user_id: OwnedUserId,
        start: PollStartEventContent,
        mut unloaded: UnloadedPoll,
        identity: PollIdentity,
    ) -> Self {
        unloaded
            .replacements
            .retain(|_, edit| identity.accepts_edit(&edit.identity));
        unloaded.responses.retain(|_, response| response.room_id == identity.room);
        unloaded.ends.retain(|_, end| end.applies_to(&identity));
        Self {
            identity,
            event_id,
            own_user_id,
            start,
            replacements: unloaded.replacements,
            responses: unloaded.responses,
            ends: unloaded.ends,
        }
    }

    fn content(&self) -> &PollContentBlock {
        self.replacements
            .iter()
            .rev()
            .map(|(_, v)| &v.content.poll)
            .next()
            .unwrap_or(&self.start.poll)
    }

    fn results(&self) -> impl IntoIterator<Item = (&str, BTreeSet<&UserId>)> {
        let poll = self.content();
        let responses = self.responses.values().map(OriginalPollResponseEvent::data);
        let end_timestamp = self.ends.first_key_value().map(|(_, end)| end.event.origin_server_ts);

        poll::compile_poll_results(poll, responses, end_timestamp)
    }

    pub fn event_id(&self) -> &EventId {
        self.event_id.as_ref()
    }

    pub fn redact(&mut self, loc: &PollEventLocation) {
        match loc {
            PollEventLocation::Replacement(key) => {
                self.replacements.remove(key);
            },
            PollEventLocation::Response(key) => {
                self.responses.remove(key);
            },
            PollEventLocation::End(key) => {
                self.ends.remove(key);
            },
        }
    }

    pub(crate) fn insert_replacement(
        &mut self,
        key: MessageKey,
        edit: PendingPollEdit<PollStartEventContentWithoutRelation>,
    ) -> bool {
        if !self.identity.accepts_edit(&edit.identity) {
            return false;
        }
        self.replacements.insert(key, edit);
        true
    }

    pub fn insert_relation(
        &mut self,
        value: PollRelation,
        was_encrypted: bool,
        can_redact: bool,
    ) -> Option<PollEventLocation> {
        Some(match value {
            PollRelation::Response(ev) => {
                if ev.room_id != self.identity.room {
                    return None;
                }
                let key = MessageKey {
                    order: 0,
                    ts: ev.origin_server_ts.into(),
                    id: ev.event_id.clone().into(),
                };

                self.responses.insert(key.clone(), ev);

                PollEventLocation::Response(key)
            },
            PollRelation::End(ev) => {
                let end_identity = PollIdentity {
                    sender: ev.sender.clone(),
                    room: ev.room_id.clone(),
                    was_encrypted,
                };
                if !self.identity.same_context(&end_identity) ||
                    (self.identity.sender != ev.sender && !can_redact)
                {
                    return None;
                }
                let key = MessageKey {
                    order: 0,
                    ts: ev.origin_server_ts.into(),
                    id: ev.event_id.clone().into(),
                };
                self.ends.insert(key.clone(), PendingPollEnd {
                    identity: PollIdentity {
                        sender: ev.sender.clone(),
                        room: ev.room_id.clone(),
                        was_encrypted,
                    },
                    can_redact,
                    event: ev,
                });
                PollEventLocation::End(key)
            },
        })
    }

    pub fn body_cow(&self) -> Cow<'_, str> {
        let start = self.content();

        let question = start.question.text.find_plain().unwrap_or("Question not found");
        let answers = start.answers.iter().map(|answer| {
            // Only show the plaintext representation for now:
            (answer.id.as_str(), answer.text.find_plain().unwrap_or(PLAINTEXT_FALLBACK))
        });
        let results = self.results();
        let ended = self.ends.first_key_value().map(|(_, end)| end.event.origin_server_ts);

        body_cow(&start.kind, &self.own_user_id, question, answers, results, ended).into()
    }
}

/// All data accumulated for a [`Poll`] before the start event was loaded.
#[derive(Debug, Clone, Default)]
pub struct UnloadedPoll {
    pub(crate) replacements:
        BTreeMap<MessageKey, PendingPollEdit<PollStartEventContentWithoutRelation>>,

    pub responses: BTreeMap<MessageKey, OriginalPollResponseEvent>,

    ends: BTreeMap<MessageKey, PendingPollEnd<OriginalMessageLikeEvent<PollEndEventContent>>>,
}

impl UnloadedPoll {
    pub fn redact(&mut self, loc: &PollEventLocation) {
        match loc {
            PollEventLocation::Replacement(key) => {
                self.replacements.remove(key);
            },
            PollEventLocation::Response(key) => {
                self.responses.remove(key);
            },
            PollEventLocation::End(key) => {
                self.ends.remove(key);
            },
        }
    }

    pub fn insert_relation(
        &mut self,
        value: PollRelation,
        was_encrypted: bool,
        can_redact: bool,
    ) -> PollEventLocation {
        match value {
            PollRelation::Response(ev) => {
                let key = MessageKey {
                    order: 0,
                    ts: ev.origin_server_ts.into(),
                    id: ev.event_id.clone().into(),
                };

                self.responses.insert(key.clone(), ev);

                PollEventLocation::Response(key)
            },
            PollRelation::End(ev) => {
                let key = MessageKey {
                    order: 0,
                    ts: ev.origin_server_ts.into(),
                    id: ev.event_id.clone().into(),
                };
                self.ends.insert(key.clone(), PendingPollEnd {
                    identity: PollIdentity {
                        sender: ev.sender.clone(),
                        room: ev.room_id.clone(),
                        was_encrypted,
                    },
                    can_redact,
                    event: ev,
                });
                PollEventLocation::End(key)
            },
        }
    }
}

/// A response or end event that is stored with the poll. Used for more unified
/// insertion logic.
pub enum PollRelation {
    Response(OriginalPollResponseEvent),
    End(OriginalPollEndEvent),
}

impl PollRelation {
    pub fn event_id(&self) -> &EventId {
        match self {
            PollRelation::Response(ev) => &ev.event_id,
            PollRelation::End(ev) => &ev.event_id,
        }
    }

    /// The [`EventId`] of the poll start this event relates to.
    pub fn poll_event_id(&self) -> &EventId {
        match self {
            PollRelation::Response(ev) => &ev.content.relates_to.event_id,
            PollRelation::End(ev) => &ev.content.relates_to.event_id,
        }
    }
}

impl From<OriginalPollResponseEvent> for PollRelation {
    fn from(value: OriginalPollResponseEvent) -> Self {
        Self::Response(value)
    }
}
impl From<OriginalPollEndEvent> for PollRelation {
    fn from(value: OriginalPollEndEvent) -> Self {
        Self::End(value)
    }
}

/// All data related to a poll in an unsupported room version.
#[derive(Debug, Clone)]
pub struct UnstablePoll {
    identity: PollIdentity,
    event_id: OwnedEventId,
    own_user_id: OwnedUserId,
    pub start: NewUnstablePollStartEventContent,
    pub(crate) replacements:
        BTreeMap<MessageKey, PendingPollEdit<ReplacementUnstablePollStartEventContent>>,

    pub responses: BTreeMap<MessageKey, OriginalUnstablePollResponseEvent>,

    ends:
        BTreeMap<MessageKey, PendingPollEnd<OriginalMessageLikeEvent<UnstablePollEndEventContent>>>,
}

impl UnstablePoll {
    pub(crate) fn new(
        event_id: OwnedEventId,
        own_user_id: OwnedUserId,
        start: NewUnstablePollStartEventContent,
        mut unloaded: UnloadedUnstablePoll,
        identity: PollIdentity,
    ) -> Self {
        unloaded
            .replacements
            .retain(|_, edit| identity.accepts_edit(&edit.identity));
        unloaded.responses.retain(|_, response| response.room_id == identity.room);
        unloaded.ends.retain(|_, end| end.applies_to(&identity));
        Self {
            identity,
            event_id,
            own_user_id,
            start,
            replacements: unloaded.replacements,
            responses: unloaded.responses,
            ends: unloaded.ends,
        }
    }

    fn content(&self) -> &UnstablePollStartContentBlock {
        self.replacements
            .iter()
            .rev()
            .map(|(_, v)| &v.content.relates_to.new_content.poll_start)
            .next()
            .unwrap_or(&self.start.poll_start)
    }

    fn results(&self) -> impl IntoIterator<Item = (&str, BTreeSet<&UserId>)> {
        let poll = self.content();
        let responses = self.responses.values().map(OriginalUnstablePollResponseEvent::data);
        let end_timestamp = self.ends.first_key_value().map(|(_, end)| end.event.origin_server_ts);

        poll::compile_unstable_poll_results(poll, responses, end_timestamp)
    }

    pub fn event_id(&self) -> &EventId {
        self.event_id.as_ref()
    }

    pub fn redact(&mut self, loc: &PollEventLocation) {
        match loc {
            PollEventLocation::Replacement(key) => {
                self.replacements.remove(key);
            },
            PollEventLocation::Response(key) => {
                self.responses.remove(key);
            },
            PollEventLocation::End(key) => {
                self.ends.remove(key);
            },
        }
    }

    pub(crate) fn insert_replacement(
        &mut self,
        key: MessageKey,
        edit: PendingPollEdit<ReplacementUnstablePollStartEventContent>,
    ) -> bool {
        if !self.identity.accepts_edit(&edit.identity) {
            return false;
        }
        self.replacements.insert(key, edit);
        true
    }

    pub fn insert_relation(
        &mut self,
        value: UnstablePollRelation,
        was_encrypted: bool,
        can_redact: bool,
    ) -> Option<PollEventLocation> {
        Some(match value {
            UnstablePollRelation::Response(ev) => {
                if ev.room_id != self.identity.room {
                    return None;
                }
                let key = MessageKey {
                    order: 0,
                    ts: ev.origin_server_ts.into(),
                    id: ev.event_id.clone().into(),
                };

                self.responses.insert(key.clone(), ev);

                PollEventLocation::Response(key)
            },
            UnstablePollRelation::End(ev) => {
                let end_identity = PollIdentity {
                    sender: ev.sender.clone(),
                    room: ev.room_id.clone(),
                    was_encrypted,
                };
                if !self.identity.same_context(&end_identity) ||
                    (self.identity.sender != ev.sender && !can_redact)
                {
                    return None;
                }
                let key = MessageKey {
                    order: 0,
                    ts: ev.origin_server_ts.into(),
                    id: ev.event_id.clone().into(),
                };
                self.ends.insert(key.clone(), PendingPollEnd {
                    identity: PollIdentity {
                        sender: ev.sender.clone(),
                        room: ev.room_id.clone(),
                        was_encrypted,
                    },
                    can_redact,
                    event: ev,
                });
                PollEventLocation::End(key)
            },
        })
    }

    pub fn body_cow(&self) -> Cow<'_, str> {
        let start = self.content();

        let question = &start.question.text;
        let answers = start
            .answers
            .iter()
            .map(|answer| (answer.id.as_str(), answer.text.as_str()));
        let results = self.results();
        let ended = self.ends.first_key_value().map(|(_, end)| end.event.origin_server_ts);

        body_cow(&start.kind, &self.own_user_id, question, answers, results, ended).into()
    }
}

/// All data accumulated for a [`UnstablePoll`] before the start event was loaded.
#[derive(Debug, Clone, Default)]
pub struct UnloadedUnstablePoll {
    pub(crate) replacements:
        BTreeMap<MessageKey, PendingPollEdit<ReplacementUnstablePollStartEventContent>>,

    pub responses: BTreeMap<MessageKey, OriginalUnstablePollResponseEvent>,

    ends:
        BTreeMap<MessageKey, PendingPollEnd<OriginalMessageLikeEvent<UnstablePollEndEventContent>>>,
}

impl UnloadedUnstablePoll {
    pub fn redact(&mut self, loc: &PollEventLocation) {
        match loc {
            PollEventLocation::Replacement(key) => {
                self.replacements.remove(key);
            },
            PollEventLocation::Response(key) => {
                self.responses.remove(key);
            },
            PollEventLocation::End(key) => {
                self.ends.remove(key);
            },
        }
    }

    pub fn insert_relation(
        &mut self,
        value: UnstablePollRelation,
        was_encrypted: bool,
        can_redact: bool,
    ) -> PollEventLocation {
        match value {
            UnstablePollRelation::Response(ev) => {
                let key = MessageKey {
                    order: 0,
                    ts: ev.origin_server_ts.into(),
                    id: ev.event_id.clone().into(),
                };

                self.responses.insert(key.clone(), ev);

                PollEventLocation::Response(key)
            },
            UnstablePollRelation::End(ev) => {
                let key = MessageKey {
                    order: 0,
                    ts: ev.origin_server_ts.into(),
                    id: ev.event_id.clone().into(),
                };
                self.ends.insert(key.clone(), PendingPollEnd {
                    identity: PollIdentity {
                        sender: ev.sender.clone(),
                        room: ev.room_id.clone(),
                        was_encrypted,
                    },
                    can_redact,
                    event: ev,
                });
                PollEventLocation::End(key)
            },
        }
    }
}

/// A response or end event that is stored with the poll. Used for more unified
/// insertion logic.
pub enum UnstablePollRelation {
    Response(OriginalUnstablePollResponseEvent),
    End(OriginalUnstablePollEndEvent),
}

impl UnstablePollRelation {
    pub fn event_id(&self) -> &EventId {
        match self {
            UnstablePollRelation::Response(ev) => &ev.event_id,
            UnstablePollRelation::End(ev) => &ev.event_id,
        }
    }

    /// The [`EventId`] of the poll start this event relates to.
    pub fn poll_event_id(&self) -> &EventId {
        match self {
            UnstablePollRelation::Response(ev) => &ev.content.relates_to.event_id,
            UnstablePollRelation::End(ev) => &ev.content.relates_to.event_id,
        }
    }
}

impl From<OriginalUnstablePollResponseEvent> for UnstablePollRelation {
    fn from(value: OriginalUnstablePollResponseEvent) -> Self {
        Self::Response(value)
    }
}
impl From<OriginalUnstablePollEndEvent> for UnstablePollRelation {
    fn from(value: OriginalUnstablePollEndEvent) -> Self {
        Self::End(value)
    }
}

#[cfg(test)]
mod tests {
    use matrix_sdk::ruma::events::message::{TextContentBlock, TextRepresentation};
    use matrix_sdk::ruma::events::poll::start::{PollAnswer, PollAnswers};
    use matrix_sdk::ruma::{owned_event_id, owned_user_id};

    use super::*;

    fn poll_from(answers: Vec<PollAnswer>) -> Poll {
        let answers = PollAnswers::try_from(answers).unwrap();
        let block = PollContentBlock::new(TextContentBlock::plain("Pick one"), answers);
        let start = PollStartEventContent::new(TextContentBlock::plain("Pick one"), block);

        Poll::new(
            owned_event_id!("$poll:example.com"),
            owned_user_id!("@user:example.com"),
            start,
            UnloadedPoll::default(),
            PollIdentity {
                sender: owned_user_id!("@user:example.com"),
                room: "!room:example.com".try_into().unwrap(),
                was_encrypted: false,
            },
        )
    }

    #[test]
    fn test_body_cow_answer_html() {
        let html_only = TextContentBlock::from(vec![TextRepresentation::html("<b>Yes</b>")]);
        let answer1 = PollAnswer::new("a1".to_owned(), html_only);
        let answer2 = PollAnswer::new("a2".to_owned(), TextContentBlock::plain("No"));
        let poll = poll_from(vec![answer1, answer2]);

        // Verify that we show a fallback message when we don't show HTML answers:
        let body = poll.body_cow();
        assert!(body.contains("Poll: Pick one"), "{body:?}");
        assert!(body.contains(PLAINTEXT_FALLBACK), "{body:?}");
        assert!(body.contains("No"), "{body:?}");
        assert!(!body.contains("Yes"), "{body:?}");
        assert_eq!(body.lines().count(), 3, "{body:?}");
    }

    #[test]
    fn test_body_cow_answer_plaintext_only() {
        let answer1 = PollAnswer::new("a1".to_owned(), TextContentBlock::plain("Yes"));
        let answer2 = PollAnswer::new("a2".to_owned(), TextContentBlock::plain("No"));
        let poll = poll_from(vec![answer1, answer2]);

        let body = poll.body_cow();
        assert!(body.contains("Poll: Pick one"), "{body:?}");
        assert!(body.contains("Yes"), "{body:?}");
        assert!(body.contains("No"), "{body:?}");
        assert!(!body.contains(PLAINTEXT_FALLBACK), "{body:?}");
    }
}

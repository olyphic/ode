//! Poll authorship, cached moderation authority, and closure reconciliation regressions.
use serde_json::{Value, json};

use super::*;

const AUTHOR: &str = "@author:example.org";
const OTHER: &str = "@other:example.org";
const MODERATOR: &str = "@moderator:example.org";
const ROOM: &str = "!poll:example.org";

#[derive(Clone, Copy, Debug)]
enum Protocol {
    Stable,
    Unstable,
}

impl Protocol {
    fn event_type(self, suffix: &str) -> String {
        format!("{}.poll.{suffix}", match self {
            Self::Stable => "m",
            Self::Unstable => "org.matrix.msc3381",
        })
    }

    fn start_content(self, question: &str) -> Value {
        match self {
            Self::Stable => {
                json!({
                    "m.text":[{"body":question}],
                    "m.poll":{"question":{"m.text":[{"body":question}]},"kind":"m.disclosed",
                        "answers":[{"m.id":"a","m.text":[{"body":"Yes"}]},{"m.id":"b","m.text":[{"body":"No"}]}]}
                })
            },
            Self::Unstable => {
                json!({
                    "org.matrix.msc1767.text":question,
                    "org.matrix.msc3381.poll.start":{"question":{"org.matrix.msc1767.text":question},
                        "kind":"org.matrix.msc3381.poll.disclosed",
                        "answers":[{"id":"a","org.matrix.msc1767.text":"Yes"},{"id":"b","org.matrix.msc1767.text":"No"}]}
                })
            },
        }
    }

    fn envelope(
        self,
        suffix: &str,
        id: &str,
        sender: &str,
        room: &str,
        timestamp: u64,
        content: Value,
    ) -> Value {
        json!({"type":self.event_type(suffix), "event_id":id,"sender":sender,"room_id":room,
            "origin_server_ts":timestamp,"content":content})
    }

    fn start(self, info: &mut RoomInfo, encrypted: bool) {
        let event =
            self.envelope("start", "$poll", AUTHOR, ROOM, 1, self.start_content("Original"));
        self.insert_start(info, event, encrypted);
    }

    fn insert_start(self, info: &mut RoomInfo, event: Value, encrypted: bool) {
        let own: OwnedUserId = OTHER.try_into().unwrap();
        match self {
            Self::Stable => {
                info.insert_poll_start_with_encryption(
                    serde_json::from_value(event).unwrap(),
                    &own,
                    encrypted,
                )
            },
            Self::Unstable => {
                info.insert_unstable_poll_start_with_encryption(
                    serde_json::from_value(event).unwrap(),
                    &own,
                    encrypted,
                )
            },
        }
    }

    fn edit(self, info: &mut RoomInfo, sender: &str, room: &str, encrypted: bool) {
        let mut content = self.start_content("Edited");
        content["m.new_content"] = self.start_content("Edited");
        content["m.relates_to"] = json!({"rel_type":"m.replace","event_id":"$poll"});
        let event = self.envelope("start", "$edit", sender, room, 2, content);
        self.insert_start(info, event, encrypted);
    }

    fn end(
        self,
        info: &mut RoomInfo,
        id: &str,
        sender: &str,
        timestamp: u64,
        encrypted: bool,
        moderator: bool,
    ) {
        let mut content = match self {
            Self::Stable => json!({"m.text":[{"body":"Ended"}]}),
            Self::Unstable => json!({"org.matrix.msc1767.text":"Ended"}),
        };
        content["m.relates_to"] = json!({"rel_type":"m.reference","event_id":"$poll"});
        let event = self.envelope("end", id, sender, ROOM, timestamp, content);
        match self {
            Self::Stable => {
                info.insert_poll_relation_with_provenance(
                    PollRelation::End(serde_json::from_value(event).unwrap()),
                    encrypted,
                    moderator,
                )
            },
            Self::Unstable => {
                info.insert_unstable_poll_relation_with_provenance(
                    UnstablePollRelation::End(serde_json::from_value(event).unwrap()),
                    encrypted,
                    moderator,
                )
            },
        }
    }

    fn response(self, info: &mut RoomInfo, timestamp: u64) {
        let mut content = match self {
            Self::Stable => json!({"m.selections":["a"]}),
            Self::Unstable => json!({"org.matrix.msc3381.poll.response":{"answers":["a"]}}),
        };
        content["m.relates_to"] = json!({"rel_type":"m.reference","event_id":"$poll"});
        let event = self.envelope("response", "$vote", OTHER, ROOM, timestamp, content);
        match self {
            Self::Stable => {
                info.insert_poll_relation_with_provenance(
                    PollRelation::Response(serde_json::from_value(event).unwrap()),
                    true,
                    false,
                )
            },
            Self::Unstable => {
                info.insert_unstable_poll_relation_with_provenance(
                    UnstablePollRelation::Response(serde_json::from_value(event).unwrap()),
                    true,
                    false,
                )
            },
        }
    }
}

fn body(info: &RoomInfo) -> String {
    let id: &EventId = "$poll".try_into().unwrap();
    info.get_event(id).unwrap().event.body().into_owned()
}

fn redact(info: &mut RoomInfo, target: &str) {
    info.redact(
        serde_json::from_value(json!({
            "type":"m.room.redaction","event_id":format!("$redact-{target}"),
            "sender":AUTHOR,"origin_server_ts":100,"redacts":target,"content":{}
        }))
        .unwrap(),
    );
}

#[test]
fn poll_edits_require_author_room_and_sdk_encryption_in_both_arrival_orders() {
    for protocol in [Protocol::Stable, Protocol::Unstable] {
        for edit_first in [false, true] {
            for (sender, room, original_encrypted, edit_encrypted, accepted) in [
                (OTHER, ROOM, false, false, false),
                (AUTHOR, "!another:example.org", false, false, false),
                (AUTHOR, ROOM, true, false, false),
                (AUTHOR, ROOM, true, true, true),
                (AUTHOR, ROOM, false, false, true),
            ] {
                let mut info = RoomInfo::default();
                if !edit_first {
                    protocol.start(&mut info, original_encrypted);
                }
                protocol.edit(&mut info, sender, room, edit_encrypted);
                if edit_first {
                    protocol.start(&mut info, original_encrypted);
                }
                assert!(
                    body(&info).contains(if accepted { "Edited" } else { "Original" }),
                    "{protocol:?}, edit_first={edit_first}, accepted={accepted}"
                );
                redact(&mut info, "$edit");
                assert!(body(&info).contains("Original"));
            }
        }
    }
}

#[test]
fn poll_closure_accepts_creator_or_cached_moderator_and_rejects_plaintext_forgery() {
    for protocol in [Protocol::Stable, Protocol::Unstable] {
        for end_first in [false, true] {
            for (sender, encrypted, moderator, accepted) in [
                (AUTHOR, true, false, true),
                (MODERATOR, true, true, true),
                (OTHER, true, false, false),
                (AUTHOR, false, false, false),
                (MODERATOR, false, true, false),
            ] {
                let mut info = RoomInfo::default();
                if !end_first {
                    protocol.start(&mut info, true);
                }
                protocol.end(&mut info, "$end", sender, 10, encrypted, moderator);
                if end_first {
                    protocol.start(&mut info, true);
                }
                assert_eq!(
                    body(&info).contains("Ended:"),
                    accepted,
                    "{protocol:?}, end_first={end_first}, sender={sender}"
                );
                redact(&mut info, "$end");
                assert!(!body(&info).contains("Ended:"));
            }
        }
    }
}

#[test]
fn earliest_valid_poll_closure_controls_votes_and_redaction_falls_back_to_next_valid_end() {
    for protocol in [Protocol::Stable, Protocol::Unstable] {
        for end_first in [false, true] {
            let mut info = RoomInfo::default();
            if !end_first {
                protocol.start(&mut info, true);
            }
            // Deliberately receive a later valid close before the earlier one.
            protocol.end(&mut info, "$late", MODERATOR, 30, true, true);
            protocol.end(&mut info, "$invalid", OTHER, 5, true, false);
            protocol.end(&mut info, "$early", AUTHOR, 10, true, false);
            protocol.response(&mut info, 20);
            if end_first {
                protocol.start(&mut info, true);
            }
            assert!(body(&info).contains("(0) Yes"), "{protocol:?} ignored earliest cutoff");
            // Removing a redundant valid end must not reopen or change the active cutoff.
            redact(&mut info, "$late");
            redact(&mut info, "$invalid");
            assert!(body(&info).contains("(0) Yes"));
            assert!(body(&info).contains("Ended:"));
            protocol.end(&mut info, "$later", MODERATOR, 30, true, true);
            redact(&mut info, "$early");
            assert!(body(&info).contains("(1) Yes"), "{protocol:?} lost later valid close");
            assert!(body(&info).contains("Ended:"));
            redact(&mut info, "$later");
            assert!(!body(&info).contains("Ended:"));
        }
    }
}

#[test]
fn redacting_deferred_poll_relations_does_not_resurrect_them_on_backfill() {
    for protocol in [Protocol::Stable, Protocol::Unstable] {
        let mut info = RoomInfo::default();
        protocol.edit(&mut info, AUTHOR, ROOM, true);
        protocol.end(&mut info, "$end", AUTHOR, 10, true, false);
        redact(&mut info, "$edit");
        redact(&mut info, "$end");
        protocol.start(&mut info, true);
        assert!(body(&info).contains("Original"));
        assert!(!body(&info).contains("Ended:"));
    }
}

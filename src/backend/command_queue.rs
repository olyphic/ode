//! Bounded UI admission with latest-value view/focus/typing and ordered per-view read receipts.
use tokio::sync::{mpsc, watch};

use super::model::{
    BackendEvent,
    Intent,
    QueueAction,
    ReadObservation,
    ReadOutcome,
    RecoveryStatus,
    ViewKey,
};

pub(crate) const CAPACITY: usize = 128;
pub(crate) const BUSY: &str = "Too many requests are pending. Try again in a moment.";
pub(crate) const CLOSED: &str = "The Matrix worker stopped. Restart ode to reconnect.";

#[derive(Clone)]
pub(crate) struct IntentSender(Sender);

#[derive(Clone)]
enum Sender {
    Bounded {
        commands: mpsc::Sender<Intent>,
        view: watch::Sender<Option<ViewKey>>,
        focus: watch::Sender<Option<bool>>,
        read: mpsc::Sender<ReadObservation>,
        typing: watch::Sender<Option<ViewKey>>,
        audio_stop: watch::Sender<u64>,
    },
    #[cfg(test)]
    Observer(mpsc::UnboundedSender<Intent>),
}

#[derive(Debug)]
pub(crate) struct Rejected {
    pub intent: Intent,
    pub reason: &'static str,
}

pub(crate) struct IntentReceiver {
    commands: mpsc::Receiver<Intent>,
    view: watch::Receiver<Option<ViewKey>>,
    focus: watch::Receiver<Option<bool>>,
    read: mpsc::Receiver<ReadObservation>,
    typing: watch::Receiver<Option<ViewKey>>,
    audio_stop: watch::Receiver<u64>,
    open: [bool; 6],
    prefer_read: bool,
}

pub(crate) fn channel() -> (IntentSender, IntentReceiver) {
    let (commands, receiver) = mpsc::channel(CAPACITY);
    let (view, view_rx) = watch::channel(None);
    let (focus, focus_rx) = watch::channel(None);
    let (read, read_rx) = mpsc::channel(CAPACITY);
    let (typing, typing_rx) = watch::channel(None);
    let (audio_stop, audio_stop_rx) = watch::channel(0);
    (
        IntentSender(Sender::Bounded { commands, view, focus, read, typing, audio_stop }),
        IntentReceiver {
            commands: receiver,
            view: view_rx,
            focus: focus_rx,
            read: read_rx,
            typing: typing_rx,
            audio_stop: audio_stop_rx,
            open: [true; 6],
            prefer_read: true,
        },
    )
}

impl IntentSender {
    pub fn send(&self, intent: Intent) -> Result<(), Rejected> {
        match &self.0 {
            #[cfg(test)]
            Sender::Observer(tx) => {
                tx.send(intent)
                    .map_err(|error| Rejected { intent: error.0, reason: CLOSED })
            },
            Sender::Bounded { commands, view, focus, read, typing, audio_stop } => {
                match intent {
                    Intent::StopAudio { owner } => {
                        if audio_stop.receiver_count() == 0 {
                            return Err(Rejected {
                                intent: Intent::StopAudio { owner },
                                reason: CLOSED,
                            });
                        }
                        audio_stop.send_if_modified(|frontier| {
                            if owner > *frontier {
                                *frontier = owner;
                                true
                            } else {
                                false
                            }
                        });
                        Ok(())
                    },
                    Intent::View(value) => {
                        view.send(Some(value)).map_err(|error| {
                            Rejected {
                                intent: Intent::View(error.0.unwrap()),
                                reason: CLOSED,
                            }
                        })
                    },
                    Intent::Focus(value) => {
                        focus.send(Some(value)).map_err(|error| {
                            Rejected {
                                intent: Intent::Focus(error.0.unwrap()),
                                reason: CLOSED,
                            }
                        })
                    },
                    Intent::Read(value) => {
                        read.try_send(value).map_err(|error| {
                            let reason = if matches!(error, mpsc::error::TrySendError::Full(_)) {
                                BUSY
                            } else {
                                CLOSED
                            };
                            Rejected { intent: Intent::Read(error.into_inner()), reason }
                        })
                    },
                    Intent::Typing(value) => {
                        typing.send(Some(value)).map_err(|error| {
                            Rejected {
                                intent: Intent::Typing(error.0.unwrap()),
                                reason: CLOSED,
                            }
                        })
                    },
                    intent => {
                        commands.try_send(intent).map_err(|error| {
                            let reason = if matches!(error, mpsc::error::TrySendError::Full(_)) {
                                BUSY
                            } else {
                                CLOSED
                            };
                            Rejected { intent: error.into_inner(), reason }
                        })
                    },
                }
            },
        }
    }
}

// Synthetic UI tests observe every emitted intent without a running backend. Production has only
// bounded admission; the observation adapter must never be available in an application build.
#[cfg(test)]
impl From<mpsc::UnboundedSender<Intent>> for IntentSender {
    fn from(value: mpsc::UnboundedSender<Intent>) -> Self {
        Self(Sender::Observer(value))
    }
}

impl IntentReceiver {
    pub async fn recv(&mut self) -> Option<Intent> {
        loop {
            if !self.open[2] && !self.open[4] {
                return None;
            }
            tokio::select! {
                biased;
                value=self.audio_stop.changed(),if self.open[5]=>match value {
                    Ok(())=>return Some(Intent::StopAudio{owner:*self.audio_stop.borrow_and_update()}),
                    Err(_)=>self.open[5]=false,
                },
                value = self.view.changed(), if self.open[0] => match value {
                    Ok(()) => return self.view.borrow_and_update().clone().map(Intent::View),
                    Err(_) => self.open[0] = false,
                },
                value = self.focus.changed(), if self.open[1] => match value {
                    Ok(()) => return (*self.focus.borrow_and_update()).map(Intent::Focus),
                    Err(_) => self.open[1] = false,
                },
                value = self.typing.changed(), if self.open[3] => match value {
                    Ok(()) => return self.typing.borrow_and_update().clone().map(Intent::Typing),
                    Err(_) => self.open[3] = false,
                },
                // Keep navigation state current, then alternate read and durable-command priority.
                // A continuously replenished receipt lane must never starve accepted sends.
                value = async {
                    if self.prefer_read {
                        tokio::select! {
                            biased;
                            value = self.read.recv(), if self.open[2] => value.map(Intent::Read).ok_or(2),
                            value = self.commands.recv(), if self.open[4] => value.ok_or(4),
                        }
                    } else {
                        tokio::select! {
                            biased;
                            value = self.commands.recv(), if self.open[4] => value.ok_or(4),
                            value = self.read.recv(), if self.open[2] => value.map(Intent::Read).ok_or(2),
                        }
                    }
                } => match value {
                    Ok(intent) => {
                        self.prefer_read = !matches!(intent, Intent::Read(_));
                        return Some(intent);
                    },
                    Err(lane) => self.open[lane] = false,
                },
            }
        }
    }
}

/// Rejections use the same completion events as executed commands so pending drafts and controls
/// become usable again. Callers must never strand state by reducing every error to a notice.
pub(crate) fn rejection(intent: Intent, reason: &str) -> BackendEvent {
    let error = reason.to_owned();
    match intent {
        Intent::HistoryPins { view, request, .. } => {
            BackendEvent::HistoryPinsUpdated { view, request, messages: Vec::new() }
        },
        Intent::HistoryEdge { view, direction, boundary, request } => {
            BackendEvent::HistoryEdgeAcknowledged {
                view,
                direction,
                boundary,
                request,
                generation: None,
            }
        },
        Intent::ResolveReply { view, source, target, request } => {
            BackendEvent::ReplyResolved {
                view,
                source,
                request,
                context: super::model::ReplyContext::unavailable(
                    target,
                    super::model::ReplyAvailability::Unavailable,
                ),
            }
        },
        Intent::FocusEvent { view, event, request } => {
            BackendEvent::EventFocused { view, event, request, result: Err(error) }
        },
        Intent::Read(observation) => {
            BackendEvent::ReadFinished {
                observation,
                outcome: if reason == BUSY {
                    ReadOutcome::Full
                } else {
                    ReadOutcome::Closed
                },
            }
        },
        Intent::Send { nonce, .. } => BackendEvent::Sent { nonce, result: Err(error) },
        Intent::ToggleReaction { view, event, emoji } => {
            BackendEvent::ReactionToggled { view, event, emoji, result: Err(error) }
        },
        Intent::CheckUploadLimit { owner } => {
            BackendEvent::UploadLimit { owner, result: Err(error) }
        },
        Intent::Upload { owner, .. } => BackendEvent::UploadPrepared { owner, result: Err(error) },
        Intent::RetryQueued { view, transaction_id } => {
            BackendEvent::QueueActionFinished {
                view,
                transaction_id,
                action: QueueAction::Retry,
                result: Err(error),
            }
        },
        Intent::CancelQueued { view, transaction_id } => {
            BackendEvent::QueueActionFinished {
                view,
                transaction_id,
                action: QueueAction::Cancel,
                result: Err(error),
            }
        },
        Intent::OpenVideoExternally { target, owner, .. } => {
            BackendEvent::VideoExternalOpened { target, owner, result: Err(error) }
        },
        Intent::PlayAudio { target, audio, .. } | Intent::ControlAudio { target, audio, .. } => {
            BackendEvent::Audio {
                target,
                audio,
                update: super::audio::AudioUpdate::Failed(error),
            }
        },
        Intent::ExportAttachment { target, attachment, open } => {
            BackendEvent::AttachmentExported { target, attachment, open, result: Err(error) }
        },
        Intent::LoadVideo { target, video } => {
            BackendEvent::VideoLoaded { target, video, result: Err(error) }
        },
        Intent::LoadVideoPoster { target, video, .. } => {
            BackendEvent::VideoPosterLoaded { target, video, result: Err(error) }
        },
        Intent::LoadImage { target, image } => {
            BackendEvent::ImageLoaded { target, image, result: Err(error) }
        },
        Intent::LoadFullImage { target, image } => {
            BackendEvent::FullImageLoaded { target, image, result: Err(error) }
        },
        Intent::LoadAvatar { uri } => BackendEvent::AvatarLoaded { uri, result: Err(error) },
        Intent::StartDirectMessage { request, .. } => {
            BackendEvent::DirectMessageOpened { request, result: Err(error) }
        },
        Intent::CheckRecovery => BackendEvent::RecoveryStatus(RecoveryStatus::Unavailable(error)),
        Intent::Recover(_) => BackendEvent::RecoveryFinished(Err(error)),
        Intent::Logout => BackendEvent::LogoutFailed,
        _ => BackendEvent::Notice(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_history_pins_release_unvalidated_presentation_payloads() {
        let origin = view(1);
        let event = rejection(
            Intent::HistoryPins {
                view: origin.clone(),
                request: 23,
                events: vec!["$pin".into()],
            },
            BUSY,
        );
        assert!(matches!(event, BackendEvent::HistoryPinsUpdated {
            view, request: 23, messages,
        } if view == origin && messages.is_empty()));
    }

    #[test]
    fn rejected_history_edge_releases_its_exact_pending_scroll() {
        let origin = view(1);
        let event = rejection(
            Intent::HistoryEdge {
                view: origin.clone(),
                direction: super::super::model::HistoryDirection::Older,
                boundary: Some("$edge".into()),
                request: 17,
            },
            BUSY,
        );
        assert!(matches!(event, BackendEvent::HistoryEdgeAcknowledged {
            view, direction: super::super::model::HistoryDirection::Older,
            boundary: Some(boundary), request: 17, generation: None,
        } if view == origin && boundary == "$edge"));
    }

    #[test]
    fn rejected_reference_requests_complete_the_exact_pending_operation() {
        let origin = view(1);
        let event = rejection(
            Intent::ResolveReply {
                view: origin.clone(),
                source: "$reply".into(),
                target: "$original".into(),
                request: 42,
            },
            BUSY,
        );
        let BackendEvent::ReplyResolved { view, source, request, context } = event else {
            panic!("missing resolution completion")
        };
        assert_eq!(view, origin);
        assert_eq!(source, "$reply");
        assert_eq!(request, 42);
        assert_eq!(context.event, "$original");
        assert_eq!(context.availability, super::super::model::ReplyAvailability::Unavailable);
        let event = rejection(
            Intent::FocusEvent {
                view: origin.clone(),
                event: "$original".into(),
                request: 43,
            },
            CLOSED,
        );
        let BackendEvent::EventFocused { view, event, request, result } = event else {
            panic!("missing focus completion")
        };
        assert_eq!(view, origin);
        assert_eq!(event, "$original");
        assert_eq!(request, 43);
        assert_eq!(result, Err(CLOSED.to_owned()));
    }

    fn view(index: usize) -> ViewKey {
        ViewKey {
            room: format!("!room-{index}:example.org"),
            thread: None,
        }
    }

    fn observation(view: ViewKey) -> ReadObservation {
        ReadObservation {
            target: super::super::model::ReadTarget {
                view,
                local_event: "$visible".into(),
                remote_event: Some("$visible".into()),
            },
            sequence: 1,
        }
    }

    #[tokio::test]
    async fn admission_preserves_accepted_commands_and_returns_the_rejected_send() {
        let (tx, mut rx) = channel();
        for index in 0..CAPACITY {
            tx.send(Intent::Join(index.to_string())).unwrap();
        }
        let rejected = tx
            .send(Intent::Send {
                view: view(0),
                text: "keep my draft".into(),
                reply: Some("$reply".into()),
                edit: None,
                nonce: 71,
            })
            .unwrap_err();
        assert_eq!(rejected.reason, BUSY);
        assert!(matches!(rejected.intent, Intent::Send { nonce: 71, ref text, ref reply, .. }
            if text == "keep my draft" && reply.as_deref() == Some("$reply")));
        for index in 0..CAPACITY {
            assert!(
                matches!(rx.recv().await, Some(Intent::Join(value)) if value == index.to_string())
            );
        }
        tx.send(Intent::Join("after draining".into())).unwrap();
        assert!(matches!(rx.recv().await, Some(Intent::Join(value)) if value == "after draining"));
    }

    #[tokio::test]
    async fn audio_stop_preempts_a_full_mailbox_and_keeps_the_newest_owner() {
        let (tx, mut rx) = channel();
        for _ in 0..CAPACITY {
            tx.send(Intent::Join("queued".into())).unwrap();
        }
        tx.send(Intent::View(view(1))).unwrap();
        tx.send(Intent::StopAudio { owner: 7 }).unwrap();
        tx.send(Intent::StopAudio { owner: 12 }).unwrap();
        tx.send(Intent::StopAudio { owner: 4 }).unwrap();
        assert!(matches!(rx.recv().await, Some(Intent::StopAudio { owner: 12 })));
        assert!(matches!(rx.recv().await, Some(Intent::View(_))));
        assert!(matches!(rx.recv().await, Some(Intent::Join(_))));
        // A late close from an older viewer must not move the cancellation frontier back.
        tx.send(Intent::StopAudio { owner: 8 }).unwrap();
        assert!(matches!(rx.recv().await, Some(Intent::Join(_))));
        tx.send(Intent::StopAudio { owner: 13 }).unwrap();
        assert!(matches!(rx.recv().await, Some(Intent::StopAudio { owner: 13 })));
    }

    #[tokio::test]
    async fn disposable_updates_coalesce_and_navigation_survives_a_full_command_mailbox() {
        let (tx, mut rx) = channel();
        for _ in 0..CAPACITY {
            tx.send(Intent::Join("queued".into())).unwrap();
        }
        for index in 0..1000 {
            tx.send(Intent::View(view(index))).unwrap();
            tx.send(Intent::Focus(index % 2 == 1)).unwrap();
            tx.send(Intent::Typing(view(index))).unwrap();
        }
        assert!(matches!(rx.recv().await, Some(Intent::View(value)) if value == view(999)));
        assert!(matches!(rx.recv().await, Some(Intent::Focus(true))));
        assert!(matches!(rx.recv().await, Some(Intent::Typing(value)) if value == view(999)));
        assert!(matches!(rx.recv().await, Some(Intent::Join(_))));
    }

    #[tokio::test]
    async fn reads_preserve_distinct_rooms_threads_and_repeated_same_view_updates() {
        let (tx, mut rx) = channel();
        // Reads must stay deliverable even while durable command admission is saturated.
        for _ in 0..CAPACITY {
            tx.send(Intent::Join("queued".into())).unwrap();
        }
        let a = view(0);
        let b = view(1);
        let first_thread = ViewKey {
            room: a.room.clone(),
            thread: Some("$first".into()),
        };
        let second_thread = ViewKey {
            room: a.room.clone(),
            thread: Some("$second".into()),
        };
        let reads = [a.clone(), b, first_thread, second_thread, a.clone(), a].map(observation);
        for value in &reads {
            tx.send(Intent::Read(value.clone())).unwrap();
        }
        let mut observed = Vec::new();
        while observed.len() < reads.len() {
            match rx.recv().await {
                Some(Intent::Read(value)) => observed.push(value),
                Some(Intent::Join(_)) => {},
                other => panic!("unexpected read delivery: {other:?}"),
            }
        }
        assert_eq!(observed, reads);
    }

    #[tokio::test]
    async fn read_admission_is_bounded_and_returns_the_unaccepted_view_for_retry() {
        let (tx, mut rx) = channel();
        for _ in 0..CAPACITY {
            tx.send(Intent::Read(observation(view(0)))).unwrap();
        }
        let rejected = tx.send(Intent::Read(observation(view(1)))).unwrap_err();
        assert_eq!(rejected.reason, BUSY);
        assert!(matches!(rejected.intent, Intent::Read(value) if value == observation(view(1))));
        // Filling the independent read lane cannot consume durable-command capacity.
        tx.send(Intent::Join("unrelated command".into())).unwrap();
        let mut reads = 0;
        let mut commands = 0;
        for _ in 0..CAPACITY + 1 {
            match rx.recv().await {
                Some(Intent::Read(value)) => {
                    assert_eq!(value, observation(view(0)));
                    reads += 1;
                },
                Some(Intent::Join(value)) => {
                    assert_eq!(value, "unrelated command");
                    commands += 1;
                },
                other => panic!("unexpected bounded delivery: {other:?}"),
            }
        }
        assert_eq!(reads, CAPACITY);
        assert_eq!(commands, 1);
        tx.send(Intent::Read(observation(view(1)))).unwrap();
        assert!(
            matches!(rx.recv().await, Some(Intent::Read(value)) if value == observation(view(1)))
        );
    }

    #[tokio::test]
    async fn continuously_replenished_reads_alternate_with_waiting_commands() {
        let (tx, mut rx) = channel();
        for index in 0..CAPACITY {
            tx.send(Intent::Read(observation(view(index)))).unwrap();
            tx.send(Intent::Join(index.to_string())).unwrap();
        }
        for index in 0..CAPACITY {
            assert!(matches!(rx.recv().await, Some(Intent::Read(_))));
            tx.send(Intent::Read(observation(view(CAPACITY + index)))).unwrap();
            assert!(
                matches!(rx.recv().await, Some(Intent::Join(value)) if value == index.to_string())
            );
        }
    }

    #[tokio::test]
    async fn closing_producers_drains_both_lanes_before_reporting_completion() {
        let (tx, mut rx) = channel();
        tx.send(Intent::Read(observation(view(0)))).unwrap();
        tx.send(Intent::Read(observation(view(1)))).unwrap();
        tx.send(Intent::Join("last command".into())).unwrap();
        drop(tx);
        assert!(
            matches!(rx.recv().await, Some(Intent::Read(value)) if value == observation(view(0)))
        );
        assert!(matches!(rx.recv().await, Some(Intent::Join(value)) if value == "last command"));
        assert!(
            matches!(rx.recv().await, Some(Intent::Read(value)) if value == observation(view(1)))
        );
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn closing_the_backend_rejects_commands_and_disposable_updates() {
        let (tx, rx) = channel();
        drop(rx);
        for intent in [
            Intent::Join("room".into()),
            Intent::View(view(0)),
            Intent::Focus(true),
            Intent::Read(observation(view(0))),
            Intent::Typing(view(0)),
        ] {
            assert_eq!(tx.send(intent).unwrap_err().reason, CLOSED);
        }
        let (tx, mut rx) = channel();
        drop(tx);
        assert!(rx.recv().await.is_none());
    }

    #[test]
    fn overload_retains_completion_identity_for_pending_controls() {
        assert!(matches!(
            rejection(
                Intent::Send {
                    view: view(0),
                    text: "draft".into(),
                    reply: None,
                    edit: None,
                    nonce: 9,
                },
                BUSY
            ),
            BackendEvent::Sent { nonce: 9, result: Err(_) }
        ));
        assert!(matches!(rejection(Intent::ToggleReaction {
            view: view(0), event: "$message".into(), emoji: "🎉".into(),
        }, BUSY), BackendEvent::ReactionToggled { event, emoji, result: Err(_), .. }
            if event == "$message" && emoji == "🎉"));
        assert!(matches!(
            rejection(Intent::CheckUploadLimit { owner: 24 }, BUSY),
            BackendEvent::UploadLimit { owner: 24, result: Err(_) }
        ));
        assert!(matches!(rejection(Intent::CancelQueued {
            view: view(0), transaction_id: "queued".into(),
        }, BUSY), BackendEvent::QueueActionFinished { transaction_id, action: QueueAction::Cancel, result: Err(_), .. }
            if transaction_id == "queued"));
    }
}

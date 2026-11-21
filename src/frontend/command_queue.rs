//! Bounded UI admission with latest-value delivery for disposable view/focus/read/typing updates.
use tokio::sync::{mpsc, watch};

use super::model::{BackendEvent, Intent, QueueAction, RecoveryStatus, ViewKey};

pub(super) const CAPACITY: usize = 128;
pub(super) const BUSY: &str = "Too many requests are pending. Try again in a moment.";
pub(super) const CLOSED: &str = "The Matrix worker stopped. Restart ode to reconnect.";

#[derive(Clone)]
pub(super) struct IntentSender(Sender);

#[derive(Clone)]
enum Sender {
    Bounded {
        commands: mpsc::Sender<Intent>,
        view: watch::Sender<Option<ViewKey>>,
        focus: watch::Sender<Option<bool>>,
        read: watch::Sender<Option<ViewKey>>,
        typing: watch::Sender<Option<ViewKey>>,
    },
    #[cfg(test)]
    Observer(mpsc::UnboundedSender<Intent>),
}

#[derive(Debug)]
pub(super) struct Rejected {
    pub intent: Intent,
    pub reason: &'static str,
}

pub(super) struct IntentReceiver {
    commands: mpsc::Receiver<Intent>,
    view: watch::Receiver<Option<ViewKey>>,
    focus: watch::Receiver<Option<bool>>,
    read: watch::Receiver<Option<ViewKey>>,
    typing: watch::Receiver<Option<ViewKey>>,
    open: [bool; 4],
}

pub(super) fn channel() -> (IntentSender, IntentReceiver) {
    let (commands, receiver) = mpsc::channel(CAPACITY);
    let (view, view_rx) = watch::channel(None);
    let (focus, focus_rx) = watch::channel(None);
    let (read, read_rx) = watch::channel(None);
    let (typing, typing_rx) = watch::channel(None);
    (IntentSender(Sender::Bounded { commands, view, focus, read, typing }), IntentReceiver {
        commands: receiver,
        view: view_rx,
        focus: focus_rx,
        read: read_rx,
        typing: typing_rx,
        open: [true; 4],
    })
}

impl IntentSender {
    pub fn send(&self, intent: Intent) -> Result<(), Rejected> {
        match &self.0 {
            #[cfg(test)]
            Sender::Observer(tx) => {
                tx.send(intent)
                    .map_err(|error| Rejected { intent: error.0, reason: CLOSED })
            },
            Sender::Bounded { commands, view, focus, read, typing } => {
                match intent {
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
                        read.send(Some(value)).map_err(|error| {
                            Rejected {
                                intent: Intent::Read(error.0.unwrap()),
                                reason: CLOSED,
                            }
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
            tokio::select! {
                biased;
                value = self.view.changed(), if self.open[0] => match value {
                    Ok(()) => return self.view.borrow_and_update().clone().map(Intent::View),
                    Err(_) => self.open[0] = false,
                },
                value = self.focus.changed(), if self.open[1] => match value {
                    Ok(()) => return (*self.focus.borrow_and_update()).map(Intent::Focus),
                    Err(_) => self.open[1] = false,
                },
                value = self.read.changed(), if self.open[2] => match value {
                    Ok(()) => return self.read.borrow_and_update().clone().map(Intent::Read),
                    Err(_) => self.open[2] = false,
                },
                value = self.typing.changed(), if self.open[3] => match value {
                    Ok(()) => return self.typing.borrow_and_update().clone().map(Intent::Typing),
                    Err(_) => self.open[3] = false,
                },
                value = self.commands.recv() => return value,
            }
        }
    }
}

/// Rejections use the same completion events as executed commands so pending drafts and controls
/// become usable again. Callers must never strand state by reducing every error to a notice.
pub(super) fn rejection(intent: Intent, reason: &str) -> BackendEvent {
    let error = reason.to_owned();
    match intent {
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
        Intent::OpenVideoExternally { room, event, owner, .. } => {
            BackendEvent::VideoExternalOpened { room, event, owner, result: Err(error) }
        },
        Intent::LoadVideo { room, event, video } => {
            BackendEvent::VideoLoaded { room, event, video, result: Err(error) }
        },
        Intent::LoadVideoPoster { room, event, video, .. } => {
            BackendEvent::VideoPosterLoaded { room, event, video, result: Err(error) }
        },
        Intent::LoadImage { room, event, image } => {
            BackendEvent::ImageLoaded { room, event, image, result: Err(error) }
        },
        Intent::LoadFullImage { room, event, image } => {
            BackendEvent::FullImageLoaded { room, event, image, result: Err(error) }
        },
        Intent::LoadAvatar { uri } => BackendEvent::AvatarLoaded { uri, result: Err(error) },
        Intent::CheckRecovery => BackendEvent::RecoveryStatus(RecoveryStatus::Unavailable(error)),
        Intent::Recover(_) => BackendEvent::RecoveryFinished(Err(error)),
        Intent::Logout => BackendEvent::LogoutFailed,
        _ => BackendEvent::Notice(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(index: usize) -> ViewKey {
        ViewKey {
            room: format!("!room-{index}:example.org"),
            thread: None,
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
    async fn disposable_updates_coalesce_and_navigation_survives_a_full_command_mailbox() {
        let (tx, mut rx) = channel();
        for _ in 0..CAPACITY {
            tx.send(Intent::Join("queued".into())).unwrap();
        }
        for index in 0..1000 {
            tx.send(Intent::View(view(index))).unwrap();
            tx.send(Intent::Focus(index % 2 == 1)).unwrap();
            tx.send(Intent::Read(view(index))).unwrap();
            tx.send(Intent::Typing(view(index))).unwrap();
        }
        assert!(matches!(rx.recv().await, Some(Intent::View(value)) if value == view(999)));
        assert!(matches!(rx.recv().await, Some(Intent::Focus(true))));
        assert!(matches!(rx.recv().await, Some(Intent::Read(value)) if value == view(999)));
        assert!(matches!(rx.recv().await, Some(Intent::Typing(value)) if value == view(999)));
        assert!(matches!(rx.recv().await, Some(Intent::Join(_))));
    }

    #[tokio::test]
    async fn closing_the_backend_rejects_commands_and_disposable_updates() {
        let (tx, rx) = channel();
        drop(rx);
        for intent in [
            Intent::Join("room".into()),
            Intent::View(view(0)),
            Intent::Focus(true),
            Intent::Read(view(0)),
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

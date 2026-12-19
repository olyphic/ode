//! Renderer-neutral publication into the consumer's existing bounded mailbox.
use std::sync::Arc;
use std::time::Duration;

use super::model::BackendEvent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PublishError {
    Full,
    Closed,
}

/// Adapters publish directly: no additional queue or background forwarding task is required.
pub(crate) trait EventSink: Send + Sync {
    fn try_send(&self, event: BackendEvent) -> Result<(), PublishError>;

    /// The caller decides whether a bell is best effort; adapters preserve mailbox failures.
    fn bell(&self) -> Result<(), PublishError>;

    /// Unsupported sinks reject directly; terminal intents never get a forwarding queue.
    fn terminal(
        &self,
        _: crate::terminal_notifications::TerminalNotification,
    ) -> Result<(), PublishError> {
        Err(PublishError::Closed)
    }
}

#[derive(Clone)]
pub(crate) struct Publisher(Arc<dyn EventSink>);

impl Publisher {
    pub(crate) fn new(sink: impl EventSink + 'static) -> Self {
        Self(Arc::new(sink))
    }

    pub(crate) fn send(&self, event: BackendEvent) -> Result<(), PublishError> {
        self.0.try_send(event)
    }

    pub(crate) fn terminal(
        &self,
        intent: crate::terminal_notifications::TerminalNotification,
    ) -> Result<(), PublishError> {
        self.0.terminal(intent)
    }

    pub(crate) fn bell(&self) -> Result<(), PublishError> {
        self.0.bell()
    }
}

/// Keep command outcomes until accepted or closed; dropping this future cancels its retry.
pub(crate) async fn deliver(publisher: &Publisher, event: BackendEvent) -> bool {
    loop {
        match publisher.send(event.clone()) {
            Ok(()) => return true,
            Err(PublishError::Closed) => return false,
            Err(PublishError::Full) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::sync::{Notify, mpsc};
    use tokio::time::timeout;

    use super::*;

    struct BoundedSink {
        events: mpsc::Sender<BackendEvent>,
        full_attempts: Arc<Notify>,
    }

    impl EventSink for BoundedSink {
        fn try_send(&self, event: BackendEvent) -> Result<(), PublishError> {
            let result = self.events.try_send(event).map_err(|error| {
                match error {
                    mpsc::error::TrySendError::Full(_) => PublishError::Full,
                    mpsc::error::TrySendError::Closed(_) => PublishError::Closed,
                }
            });
            if result == Err(PublishError::Full) {
                self.full_attempts.notify_one();
            }
            result
        }

        fn bell(&self) -> Result<(), PublishError> {
            unreachable!("event-only test sink")
        }
    }

    struct Fixture {
        publisher: Publisher,
        receiver: mpsc::Receiver<BackendEvent>,
        full_attempts: Arc<Notify>,
    }

    impl Fixture {
        fn new() -> Self {
            let (events, receiver) = mpsc::channel(1);
            let full_attempts = Arc::new(Notify::new());
            let publisher =
                Publisher::new(BoundedSink { events, full_attempts: full_attempts.clone() });
            Self { publisher, receiver, full_attempts }
        }

        fn fill(&self) {
            self.publisher
                .send(BackendEvent::Notice("occupies the only slot".into()))
                .unwrap();
        }

        async fn wait_for_full_attempt(&self) {
            timeout(Duration::from_secs(1), self.full_attempts.notified())
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn clones_share_the_consumers_bound_and_preserve_full_and_closed() {
        let mut fixture = Fixture::new();
        fixture.fill();
        let clone = fixture.publisher.clone();
        assert_eq!(
            clone.send(BackendEvent::Notice("must not queue elsewhere".into())),
            Err(PublishError::Full)
        );
        assert!(matches!(fixture.receiver.recv().await, Some(BackendEvent::Notice(_))));
        clone.send(BackendEvent::Notice("next accepted event".into())).unwrap();
        assert!(
            matches!(fixture.receiver.recv().await, Some(BackendEvent::Notice(text)) if text == "next accepted event")
        );
        fixture.receiver.close();
        assert_eq!(
            fixture.publisher.send(BackendEvent::Notice("closed".into())),
            Err(PublishError::Closed)
        );
    }

    #[tokio::test]
    async fn delivery_retains_the_send_outcome_until_capacity_is_available() {
        let mut fixture = Fixture::new();
        fixture.fill();
        let publisher = fixture.publisher.clone();
        let task = tokio::spawn(async move {
            deliver(&publisher, BackendEvent::Sent { nonce: 42, result: Err("retry me".into()) })
                .await
        });
        fixture.wait_for_full_attempt().await;
        assert!(!task.is_finished(), "a full mailbox must not discard the outcome");
        fixture.receiver.recv().await.unwrap();
        assert!(timeout(Duration::from_secs(1), task).await.unwrap().unwrap());
        assert!(
            matches!(fixture.receiver.recv().await, Some(BackendEvent::Sent { nonce: 42, result: Err(error) }) if error == "retry me")
        );
        assert!(matches!(fixture.receiver.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
    }

    #[tokio::test]
    async fn closing_a_full_consumer_stops_delivery() {
        let mut fixture = Fixture::new();
        fixture.fill();
        let publisher = fixture.publisher.clone();
        let task = tokio::spawn(async move {
            deliver(&publisher, BackendEvent::Notice("pending".into())).await
        });
        fixture.wait_for_full_attempt().await;
        fixture.receiver.close();
        assert!(!timeout(Duration::from_secs(1), task).await.unwrap().unwrap());
    }

    #[tokio::test]
    async fn cancelling_blocked_delivery_leaves_no_forwarding_task() {
        let mut fixture = Fixture::new();
        fixture.fill();
        let publisher = fixture.publisher.clone();
        let task = tokio::spawn(async move {
            deliver(&publisher, BackendEvent::Notice("cancelled".into())).await
        });
        fixture.wait_for_full_attempt().await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        fixture.receiver.recv().await.unwrap();
        assert!(timeout(Duration::from_millis(50), fixture.receiver.recv()).await.is_err());
    }

    #[test]
    fn terminal_intents_share_the_consumers_bound_without_retry_or_fallback() {
        use crate::terminal_notifications::TerminalNotification;
        struct TerminalSink(mpsc::Sender<TerminalNotification>);
        impl EventSink for TerminalSink {
            fn try_send(&self, _: BackendEvent) -> Result<(), PublishError> {
                unreachable!("terminal-only fixture")
            }
            fn bell(&self) -> Result<(), PublishError> {
                panic!("terminal must not add an implicit bell")
            }
            fn terminal(&self, intent: TerminalNotification) -> Result<(), PublishError> {
                self.0.try_send(intent).map_err(|error| {
                    match error {
                        mpsc::error::TrySendError::Full(_) => PublishError::Full,
                        mpsc::error::TrySendError::Closed(_) => PublishError::Closed,
                    }
                })
            }
        }
        let owner = crate::desktop_notifications::service().producer(
            crate::desktop_notifications::AccountIdentity {
                registry: "/synthetic/terminal-mailbox".into(),
                account_id: "mailbox".into(),
            },
        );
        let intent = || {
            TerminalNotification::new(
                "title",
                None,
                crate::config::Notifications::default(),
                owner.publication_permit(),
            )
        };
        let (tx, mut rx) = mpsc::channel(1);
        let publisher = Publisher::new(TerminalSink(tx));
        assert_eq!(publisher.terminal(intent()), Ok(()));
        assert_eq!(publisher.clone().terminal(intent()), Err(PublishError::Full));
        assert!(rx.try_recv().is_ok());
        assert!(rx.try_recv().is_err());
        rx.close();
        assert_eq!(publisher.terminal(intent()), Err(PublishError::Closed));
    }

    #[test]
    fn bells_use_the_same_sink_and_preserve_failure_outcomes() {
        struct Bells(Arc<AtomicUsize>);

        impl EventSink for Bells {
            fn try_send(&self, _: BackendEvent) -> Result<(), PublishError> {
                unreachable!("bells must not become queued events")
            }

            fn bell(&self) -> Result<(), PublishError> {
                match self.0.fetch_add(1, Ordering::SeqCst) {
                    0 => Ok(()),
                    1 => Err(PublishError::Full),
                    _ => Err(PublishError::Closed),
                }
            }
        }

        let count = Arc::new(AtomicUsize::new(0));
        let publisher = Publisher::new(Bells(count.clone()));
        assert_eq!(publisher.bell(), Ok(()));
        assert_eq!(publisher.clone().bell(), Err(PublishError::Full));
        assert_eq!(publisher.bell(), Err(PublishError::Closed));
        assert_eq!(count.load(Ordering::SeqCst), 3);
    }
}

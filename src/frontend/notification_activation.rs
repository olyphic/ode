//! Application-owned notification navigation across chat and unlock screens.
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::desktop_notifications::{self, ActivationRequest};
use crate::terminal_activation::TerminalActivation;

static FOREGROUND_RESULT: Mutex<Option<(u64, String)>> = Mutex::new(None);

fn foreground_requests() -> &'static tokio::sync::watch::Sender<Option<ActivationRequest>> {
    static REQUESTS: OnceLock<tokio::sync::watch::Sender<Option<ActivationRequest>>> =
        OnceLock::new();
    REQUESTS.get_or_init(|| tokio::sync::watch::channel(None).0)
}

pub(super) fn request_foreground(request: &ActivationRequest) {
    foreground_requests().send_if_modified(|current| {
        if current
            .as_ref()
            .is_some_and(|current| current.generation == request.generation)
        {
            false
        } else {
            *current = Some(request.clone());
            true
        }
    });
}

pub(super) struct Coordinator {
    task: tokio::task::JoinHandle<()>,
}

pub(super) struct ChatBinding {
    pub location: crate::config::ConfigLocation,
    pub account: crate::desktop_notifications::AccountIdentity,
}

impl Coordinator {
    pub(super) fn start() -> Self {
        let terminal = TerminalActivation::capture();
        let service = desktop_notifications::service();
        let mut service_changes = service.subscribe();
        let mut revisions = foreground_requests().subscribe();
        let task = tokio::spawn(async move {
            let mut previous = 0;
            loop {
                let latest = revisions
                    .borrow_and_update()
                    .clone()
                    .into_iter()
                    .chain(service.peek_pending())
                    .max_by_key(|request| request.generation);
                let Some(request) = latest.filter(|request| request.generation != previous) else {
                    tokio::select! {
                        changed = revisions.changed() => if changed.is_err() { return; },
                        changed = service_changes.changed() => if changed.is_err() { return; },
                    }
                    continue;
                };
                previous = request.generation;
                let activate = terminal.request(request.activation_token.as_deref());
                tokio::pin!(activate);
                loop {
                    tokio::select! {
                        outcome = &mut activate => {
                            tracing::info!(?outcome, generation = request.generation, "Notification terminal activation outcome");
                            if matches!(outcome, crate::terminal_activation::Outcome::Unsupported(_) |
                                crate::terminal_activation::Outcome::Denied(_) | crate::terminal_activation::Outcome::Failed(_)) {
                                *FOREGROUND_RESULT.lock().expect("terminal activation outcome") = Some((request.generation, outcome.to_string()));
                            }
                            break;
                        },
                        changed = revisions.changed() => {
                            if changed.is_err() { return; }
                            // Acknowledging UI navigation must not cancel an in-flight OS request.
                            if revisions.borrow().as_ref().is_some_and(|new| new.generation != previous) { break; }
                        },
                        changed = service_changes.changed() => {
                            if changed.is_err() { return; }
                            if service.peek_pending().is_some_and(|new| new.generation != previous) { break; }
                        },
                    }
                }
            }
        });
        Self { task }
    }
}

impl Drop for Coordinator {
    fn drop(&mut self) {
        self.task.abort();
        foreground_requests().send_replace(None);
        *FOREGROUND_RESULT.lock().expect("terminal activation outcome") = None;
    }
}

pub(super) fn pending() -> Option<ActivationRequest> {
    desktop_notifications::service().peek_pending()
}

pub(super) fn discard(request: &ActivationRequest) {
    desktop_notifications::service().ack(&request.notification_id, request.generation);
}

/// A timer belongs to its App and cannot keep an obsolete AppProxy alive. The pending
/// latch remains application-owned while apps and their bounded mailboxes are replaced.
pub(super) fn bind_chat(
    app: &opentui::App,
    ui: super::ui::ClientUi,
    binding: ChatBinding,
    client: matrix_sdk::Client,
) {
    let ChatBinding { location, account } = binding;
    let last = std::rc::Rc::new(std::cell::Cell::new(0));
    let reported = std::rc::Rc::new(std::cell::Cell::new(0));
    app.set_interval(Duration::from_millis(80), move |app| {
        if let Some((generation, message)) =
            FOREGROUND_RESULT.lock().expect("terminal activation outcome").clone() &&
            generation == last.get() &&
            reported.get() != generation &&
            ui.notification_navigation_allowed()
        {
            ui.notification_notice(message);
            reported.set(generation);
        }
        let Some(request) = pending() else {
            return;
        };
        request_foreground(&request);
        if request.generation == last.get() || !ui.notification_navigation_allowed() {
            return;
        }
        let profile = super::accounts::Accounts::for_notifications(&location)
            .and_then(|accounts| accounts.notification_profile(&request.target.account));
        if let Err(error) = profile {
            discard(&request);
            ui.notification_notice(error);
            return;
        }
        if request.target.account != account {
            // Draft saving and account retirement use the ordinary chat exit path.
            if app.proxy().send(super::ui::Navigation::Notification).is_ok() {
                last.set(request.generation);
            }
            return;
        }
        let room = client.get_room(&request.target.room);
        if room.is_none_or(|room| room.state() != matrix_sdk::RoomState::Joined) {
            discard(&request);
            ui.notification_notice("The notification conversation is no longer joined.".into());
            return;
        }
        last.set(request.generation);
        discard(&request);
        ui.open_notification(app, &request);
    });
}

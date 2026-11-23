//! Local failed sends remain identifiable and keyboard-accessible without pretending to be events.
use super::*;

impl ClientUi {
    pub(super) fn refresh_message_hint(&self) {
        let (failed, queued) = {
            let model = self.model.borrow();
            let queue = model
                .selected_message
                .and_then(|index| model.snapshot.messages.get(index))
                .and_then(|message| message.send_queue.as_ref());
            (queue.is_some_and(|queue| queue.error.is_some()), queue.is_some())
        };
        self.set_status(if failed {
            message_interaction::FAILED_HINT
        } else if queued {
            message_interaction::QUEUED_HINT
        } else {
            message_interaction::KEYBOARD_HINT
        });
    }

    pub(super) fn queue_message_action(
        &self,
        app: &App,
        view: &ViewKey,
        message: &MessageItem,
        retry: bool,
    ) {
        let Some(queue) = message.send_queue.as_ref().filter(|queue| queue.error.is_some()) else {
            return;
        };
        let key = (view.room.clone(), queue.transaction_id.clone());
        if !self.model.borrow_mut().pending_queue_actions.insert(key) {
            return;
        }
        self.set_status(if retry {
            "Retrying send…"
        } else {
            "Cancelling queued send…"
        });
        self.emit(
            app,
            if retry {
                Intent::RetryQueued {
                    view: view.clone(),
                    transaction_id: queue.transaction_id.clone(),
                }
            } else {
                Intent::CancelQueued {
                    view: view.clone(),
                    transaction_id: queue.transaction_id.clone(),
                }
            },
        );
    }

    pub(super) fn receive_queue_action(
        &self,
        app: &App,
        view: ViewKey,
        transaction_id: String,
        action: QueueAction,
        result: Result<(), String>,
    ) {
        if !self
            .model
            .borrow_mut()
            .pending_queue_actions
            .remove(&(view.room.clone(), transaction_id.clone()))
        {
            return;
        }
        let mut model = self.model.borrow_mut();
        if model.view.as_ref().is_some_and(|current| current.room == view.room) && result.is_ok() {
            match action {
                QueueAction::Cancel => {
                    model.snapshot.messages.retain(|message| {
                        message
                            .send_queue
                            .as_ref()
                            .is_none_or(|queue| queue.transaction_id != transaction_id)
                    });
                    model.selected_message = None;
                },
                // An acknowledgement can arrive after a fast retry has already failed.
                // Snapshots own delivery state; clearing this here could hide that failure forever.
                QueueAction::Retry => {},
            }
        }
        drop(model);
        self.render_timeline(app);
        self.set_status(match result {
            Ok(()) if action == QueueAction::Cancel => "Queued send cancelled".into(),
            Ok(()) => "Retry requested".into(),
            Err(error) => error,
        });
    }
}

#[cfg(test)]
#[path = "send_queue_ui_tests.rs"]
mod tests;

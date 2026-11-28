//! Bounded receipt retry ownership: one captured observation and one armed timer.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use opentui::app::TimerId;

use super::*;

const RETRY_DELAY: Duration = Duration::from_millis(250);
// A UI may be rebuilt while its account worker survives (for example Accounts -> Back).
// Keep producer order above that worker's existing watermarks without persisting account data.
static OBSERVATION_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub(super) struct ReadAdmissionUi {
    pub(super) observation: Option<ReadObservation>,
    pub(super) retry: bool,
    pub(super) timer: Option<TimerId>,
    pub(super) closed: bool,
    #[cfg(test)]
    pub(super) attempts: usize,
    #[cfg(test)]
    pub(super) callback_liveness: Option<std::rc::Weak<()>>,
}

impl ClientUi {
    fn visible_read_target(&self) -> Option<ReadTarget> {
        let model = self.model.borrow();
        if !model.focused ||
            self.history_read_blocked() ||
            model.dialog.is_some() ||
            self.search_browsing() ||
            model.snapshot.history_is_historical ||
            model.connection_status == ConnectionStatus::SessionExpired
        {
            return None;
        }
        let (_, y) = self.timeline.scroll_position();
        let content = self.timeline.content_view().rect().height;
        let height = self.timeline.rect().height;
        if y + f64::from(height) + 1.0 < f64::from(content) {
            return None;
        }
        model.snapshot.read_target.clone().filter(|target| {
            model.view.as_ref() == Some(&target.view) &&
                model.snapshot.view.as_ref() == Some(&target.view)
        })
    }

    pub(super) fn cancel_read_observation(&self, app: &App) {
        let timer = {
            let mut state = self.read_admission.borrow_mut();
            state.observation = None;
            state.retry = false;
            state.timer.take()
        };
        if let Some(timer) = timer {
            app.cancel_timer(timer);
        }
    }

    pub(super) fn stop_read_admission(&self, app: &App) {
        self.cancel_read_observation(app);
        self.read_admission.borrow_mut().closed = true;
    }

    pub(super) fn mark_read(&self, app: &App) {
        let Some(target) = self.visible_read_target() else {
            self.cancel_read_observation(app);
            return;
        };
        {
            let state = self.read_admission.borrow();
            if state.closed ||
                state.observation.as_ref().is_some_and(|current| current.target == target)
            {
                return;
            }
        }
        self.cancel_read_observation(app);
        let observation = {
            let mut state = self.read_admission.borrow_mut();
            let Ok(previous) =
                OBSERVATION_SEQUENCE.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                    value.checked_add(1)
                })
            else {
                state.closed = true;
                return;
            };
            let observation = ReadObservation { target, sequence: previous + 1 };
            state.observation = Some(observation.clone());
            observation
        };
        self.send_read_observation(app, observation);
    }

    pub(super) fn send_read_observation(&self, app: &App, observation: ReadObservation) {
        let unavailable = {
            let state = self.read_admission.borrow();
            state.closed || (state.retry && state.timer.is_some())
        };
        if unavailable {
            return;
        }
        #[cfg(test)]
        {
            self.read_admission.borrow_mut().attempts += 1;
        }
        let result = self.tx.as_ref().map(|tx| tx.send(Intent::Read(observation.clone())));
        match result {
            Some(Err(rejected)) => {
                // Unlike generic command errors, overload never queues one deferred callback
                // per attempt. Retry ownership is coalesced synchronously after model borrows end.
                let outcome = if rejected.reason == super::super::command_queue::BUSY {
                    ReadOutcome::Full
                } else {
                    ReadOutcome::Closed
                };
                self.read_finished(app, observation, outcome);
            },
            None => self.read_finished(app, observation, ReadOutcome::Accepted),
            Some(Ok(())) => {},
        }
    }

    pub(super) fn read_finished(
        &self,
        app: &App,
        observation: ReadObservation,
        outcome: ReadOutcome,
    ) {
        if self.read_admission.borrow().observation.as_ref() != Some(&observation) {
            return;
        }
        let valid = self.visible_read_target().as_ref() == Some(&observation.target);
        if !valid {
            self.cancel_read_observation(app);
            return;
        }
        match outcome {
            ReadOutcome::Full => {
                let mut state = self.read_admission.borrow_mut();
                state.retry = true;
                if state.timer.is_some() {
                    return;
                }
                let ui = self.clone();
                #[cfg(test)]
                let callback_liveness = Rc::new(());
                #[cfg(test)]
                {
                    state.callback_liveness = Some(Rc::downgrade(&callback_liveness));
                }
                state.timer = Some(app.set_timeout(RETRY_DELAY, move |cx| {
                    #[cfg(test)]
                    let _keep_callback_liveness = &callback_liveness;
                    let current = {
                        let mut state = ui.read_admission.borrow_mut();
                        if state.observation.as_ref() != Some(&observation) || state.closed {
                            return;
                        }
                        state.timer = None;
                        state.retry = false;
                        state.observation.clone()
                    };
                    if ui.visible_read_target().as_ref() != Some(&observation.target) {
                        ui.cancel_read_observation(cx);
                    } else if let Some(current) = current {
                        ui.send_read_observation(cx, current);
                    }
                }));
            },
            ReadOutcome::Accepted | ReadOutcome::Stale => {
                let timer = {
                    let mut state = self.read_admission.borrow_mut();
                    state.retry = false;
                    state.timer.take()
                };
                if let Some(timer) = timer {
                    app.cancel_timer(timer);
                }
            },
            ReadOutcome::Closed => self.stop_read_admission(app),
        }
    }
}

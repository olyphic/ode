//! Gesture-driven, bidirectional history loading over the bounded SDK window.
use std::sync::atomic::{AtomicU64, Ordering};

use opentui::input::{Modifiers, MouseButton, MouseEventKind};
use opentui::widget::{ScrollCause, ScrollEvent};

use super::*;

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Edge {
    pub(super) direction: HistoryDirection,
    boundary: Option<String>,
}

pub(super) struct Pending {
    request: u64,
    view: ViewKey,
    edge: Edge,
    generation: Option<u64>,
}

struct AnchorRestore {
    epoch: u64,
    targets: Vec<(message_interaction::Target, f64)>,
    correction: Option<(f64, f64)>,
    correction_reported: bool,
    recorded_user_delta: f64,
}

#[cfg(test)]
type AnchorSettleHook = Box<dyn FnOnce(&App)>;

#[derive(Default)]
pub(super) struct State {
    pub(super) pending: Option<Pending>,
    pub(super) fenced: Vec<Edge>,
    pub(super) armed: Option<HistoryDirection>,
    armed_frame: u64,
    bridge: Vec<MessageItem>,
    bridge_direction: Option<HistoryDirection>,
    bridge_order: Vec<message_interaction::Target>,
    pin_ids: Vec<String>,
    pin_request: Option<u64>,
    applying_pin_refresh: bool,
    presentation_epoch: u64,
    pub(super) preserve_render: bool,
    pub(super) explicit_latest: bool,
    live_read_barrier: Option<u64>,
    anchor_restore: Option<AnchorRestore>,
    #[cfg(test)]
    anchor_settle_hook: Option<AnchorSettleHook>,
}

impl ClientUi {
    pub(super) fn bind_history_scroll(&self, app: &App) {
        let ui = self.clone();
        self.timeline.on_scroll(move |cx, event| {
            ui.refresh_latest_bar();
            ui.mark_read(cx);
            ui.history_scrolled(cx, event);
        });
        let ui = self.clone();
        self.timeline.on_mouse(move |cx, event| {
            if event.modifiers.contains(Modifiers::SHIFT) {
                return;
            }
            let direction = match event.kind {
                MouseEventKind::ScrollUp => HistoryDirection::Older,
                MouseEventKind::ScrollDown => HistoryDirection::Newer,
                MouseEventKind::Down(MouseButton::Left) |
                MouseEventKind::Drag(MouseButton::Left) |
                MouseEventKind::Up(MouseButton::Left) => {
                    // Mouse capture/selection settles at the end of this real
                    // event. A scrollbar release or body click at the painted
                    // live bottom is also an explicit read confirmation.
                    let ui = ui.clone();
                    cx.defer(move |cx| ui.confirm_history_read_bottom(cx));
                    return;
                },
                _ => return,
            };
            // A wheel at a clamped edge generates no ScrollEvent. The attempt
            // itself still needs to fetch history for short windows.
            ui.arm_history_scroll(cx, direction);
        });
        let ui = self.clone();
        components::activate(&self.history_older, move |cx| ui.load_earlier_messages(cx));
        let ui = self.clone();
        components::activate(&self.history_newer, move |cx| {
            if ui.model.borrow().snapshot.history.loading ||
                ui.history_scroll.borrow().pending.is_some()
            {
                return;
            }
            if let Some(view) = ui.model.borrow().view.clone() {
                ui.history_scroll
                    .borrow_mut()
                    .fenced
                    .retain(|edge| edge.direction != HistoryDirection::Newer);
                ui.emit(cx, Intent::LoadNewer(view));
            }
        });
        self.refresh_history_affordances(app);
    }

    pub(super) fn reset_history_scroll(&self, app: &App) {
        let clear = !self.history_scroll.borrow().pin_ids.is_empty();
        let view = self.model.borrow().view.clone();
        *self.history_scroll.borrow_mut() = State {
            presentation_epoch: NEXT_REQUEST.fetch_add(1, Ordering::Relaxed),
            ..Default::default()
        };
        if clear && let Some(view) = view {
            self.emit(app, Intent::HistoryPins {
                view,
                request: NEXT_REQUEST.fetch_add(1, Ordering::Relaxed),
                events: Vec::new(),
            });
        }
    }

    /// Called only by actual navigation commands, never by focus or restoration.
    pub(super) fn arm_history_scroll(&self, app: &App, direction: HistoryDirection) {
        {
            let mut state = self.history_scroll.borrow_mut();
            state.armed = Some(direction);
            state.armed_frame = app.frame_number();
        }
        if direction == HistoryDirection::Newer {
            self.confirm_history_read_bottom(app);
        }
        self.maybe_load_history_edge(app, direction);
    }

    fn history_scrolled(&self, app: &App, event: &ScrollEvent) {
        let previous = self.history_scroll_position.replace(event.position.1);
        let armed = {
            let mut state = self.history_scroll.borrow_mut();
            state
                .armed
                .take()
                .filter(|_| app.frame_number() <= state.armed_frame.saturating_add(1))
        };
        {
            let mut state = self.history_scroll.borrow_mut();
            if let Some(restore) = state.anchor_restore.as_mut() {
                let correction = if restore.correction_reported {
                    0.0
                } else {
                    restore.correction.map_or(0.0, |(from, to)| to - from)
                };
                if restore.correction.is_some() {
                    restore.correction_reported = true;
                }
                if matches!(event.cause, ScrollCause::Wheel | ScrollCause::Pointer) {
                    let delta =
                        event.position.1 - previous - correction - restore.recorded_user_delta;
                    for (_, offset) in &mut restore.targets {
                        *offset -= delta;
                    }
                    if let Some((from, to)) = restore.correction.as_mut() {
                        *from += delta;
                        *to += delta;
                    }
                }
                restore.recorded_user_delta = 0.0;
            }
        }
        self.schedule_history_anchor_check(app);
        self.expire_history_bridge(app);
        let direction = match event.cause {
            ScrollCause::Layout => return,
            ScrollCause::Program => {
                match armed {
                    Some(direction) => direction,
                    None => return,
                }
            },
            ScrollCause::Wheel | ScrollCause::Key | ScrollCause::Pointer => {
                if event.position.1 < previous {
                    HistoryDirection::Older
                } else {
                    HistoryDirection::Newer
                }
            },
        };
        self.history_scroll_position.set(event.position.1);
        if armed == Some(HistoryDirection::Newer) {
            self.confirm_history_read_bottom(app);
        }
        self.maybe_load_history_edge(app, direction);
    }

    /// A historical -> live replacement can still have the old window's bottom
    /// geometry until native layout and anchor correction finish. No receipt path
    /// may mistake that intermediate geometry for having drawn the new live tail.
    pub(super) fn prepare_history_read_handoff(&self, app: &App, snapshot: &Snapshot) {
        let model = self.model.borrow();
        if snapshot.view != model.view ||
            !model.snapshot.history_is_historical ||
            snapshot.history_is_historical
        {
            return;
        }
        let viewport = self.timeline.viewport_rect();
        let content = self.timeline.content_view().rect();
        let bottom = (f64::from(content.height) - f64::from(viewport.height)).max(0.0);
        let already_seen = app.frame_number() > 0 &&
            bottom - self.timeline.scroll_position().1 <= 1.0 &&
            snapshot.read_target.as_ref().is_some_and(|read| {
                model.view.as_ref() == Some(&read.view) &&
                    self.message_cards.borrow().iter().any(|(target, weak)| {
                        target.view == read.view &&
                            target.transaction_id.is_none() &&
                            target.event == read.local_event &&
                            weak.upgrade().is_some_and(|card| {
                                let rect = card.rect();
                                rect.width > 1.0 &&
                                    rect.screen_y <
                                        viewport.screen_y + f64::from(viewport.height) &&
                                    rect.screen_y + f64::from(rect.height) > viewport.screen_y
                            })
                    })
            });
        let mut state = self.history_scroll.borrow_mut();
        if state.explicit_latest {
            return;
        }
        // A no-new-tail handoff may immediately resume normal live following:
        // its read boundary is already a painted stable event at the old bottom.
        // Unknown/absent boundaries keep the conservative confirmation barrier.
        state.live_read_barrier = if already_seen {
            None
        } else {
            Some(app.frame_number())
        };
        state.armed = None;
        drop(state);
        drop(model);
        self.cancel_read_observation(app);
    }

    pub(super) fn history_read_blocked(&self) -> bool {
        self.history_scroll.borrow().live_read_barrier.is_some()
    }

    fn confirm_history_read_bottom(&self, app: &App) {
        let Some(frame) = self.history_scroll.borrow().live_read_barrier else {
            return;
        };
        if app.frame_number() <= frame ||
            self.history_scroll.borrow().anchor_restore.is_some() ||
            self.model.borrow().snapshot.history_is_historical ||
            self.model.borrow().dialog.is_some() ||
            app.is_selecting() ||
            app.selected_text().is_some() ||
            self.rich_messages.borrow().restoring ||
            self.navigation_switching()
        {
            return;
        }
        let viewport = self.timeline.viewport_rect();
        let content = self.timeline.content_view().rect();
        let bottom = (f64::from(content.height) - f64::from(viewport.height)).max(0.0);
        if bottom - self.timeline.scroll_position().1 > 1.0 {
            return;
        }
        self.history_scroll.borrow_mut().live_read_barrier = None;
        self.mark_read(app);
    }

    fn maybe_load_history_edge(&self, app: &App, mut direction: HistoryDirection) {
        if app.is_selecting() ||
            app.selected_text().is_some() ||
            self.model.borrow().dialog.is_some() ||
            self.navigation_switching() ||
            self.rich_messages.borrow().restoring
        {
            return;
        }
        let viewport = self.timeline.viewport_rect();
        let content = self.timeline.content_view().rect();
        let y = self.timeline.scroll_position().1;
        let bottom = (f64::from(content.height) - f64::from(viewport.height)).max(0.0);
        let remaining = (bottom - y).max(0.0);
        let threshold = f64::from(viewport.height).max(1.0);
        let mut state = self.history_scroll.borrow_mut();
        // Leaving an edge is a deliberate rearm, including after a failure or
        // no-progress page. Layout alone never calls this method.
        state.fenced.retain(|edge| {
            match edge.direction {
                HistoryDirection::Older => y <= threshold,
                HistoryDirection::Newer => remaining <= threshold,
                HistoryDirection::Latest => remaining <= 1.0,
            }
        });
        let model = self.model.borrow();
        let Some(view) = model.view.clone() else {
            return;
        };
        let snapshot = &model.snapshot;
        if state.pending.is_some() || snapshot.history.loading {
            return;
        }
        let boundary = match direction {
            HistoryDirection::Older if snapshot.can_load_more && y <= threshold => {
                snapshot.history.first_event.clone()
            },
            HistoryDirection::Newer if snapshot.history_is_historical && remaining <= threshold => {
                if !snapshot.history_has_newer {
                    if remaining > 1.0 {
                        return;
                    }
                    direction = HistoryDirection::Latest;
                }
                snapshot.history.last_event.clone()
            },
            _ => return,
        };
        let edge = Edge { direction, boundary: boundary.clone() };
        if state.fenced.contains(&edge) {
            return;
        }
        let request = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        state.fenced.retain(|previous| previous.direction != direction);
        state.fenced.push(edge.clone());
        state.pending = Some(Pending {
            request,
            view: view.clone(),
            edge,
            generation: None,
        });
        state.armed = None;
        state.explicit_latest = false;
        drop(model);
        drop(state);
        self.refresh_history_affordances(app);
        self.emit(app, Intent::HistoryEdge { request, view, direction, boundary });
    }

    pub(super) fn acknowledge_history_edge(
        &self,
        app: &App,
        request: u64,
        view: ViewKey,
        direction: HistoryDirection,
        boundary: Option<String>,
        generation: Option<u64>,
    ) {
        if self.model.borrow().view.as_ref() != Some(&view) {
            return;
        }
        let mut state = self.history_scroll.borrow_mut();
        let Some(pending) = state.pending.as_mut() else {
            return;
        };
        if pending.request != request ||
            pending.view != view ||
            pending.edge != (Edge { direction, boundary })
        {
            return;
        }
        if let Some(generation) = generation {
            pending.generation = Some(generation);
        } else {
            state.pending = None;
        }
        drop(state);
        self.observe_history_snapshot();
        self.refresh_history_affordances(app);
    }

    pub(super) fn observe_history_snapshot(&self) {
        let model = self.model.borrow();
        let history = &model.snapshot.history;
        let mut state = self.history_scroll.borrow_mut();
        state.armed = None;
        if state.pending.as_ref().is_some_and(|pending| {
            pending
                .generation
                .is_some_and(|generation| history.generation >= generation && !history.loading)
        }) {
            state.pending = None;
        }
        self.history_scroll_position.set(self.timeline.scroll_position().1);
    }

    pub(super) fn refresh_history_affordances(&self, app: &App) {
        let model = self.model.borrow();
        let history = &model.snapshot.history;
        let pending = self.history_scroll.borrow();
        let direction = pending
            .pending
            .as_ref()
            .map(|pending| pending.edge.direction)
            .or(history.direction);
        let loading = pending.pending.is_some() || history.loading;
        for (control, edge, idle, busy, failed) in [
            (
                &self.history_older,
                HistoryDirection::Older,
                "↑ Load earlier messages",
                "↑ Loading earlier messages…",
                "↑ Could not load earlier · Retry",
            ),
            (
                &self.history_newer,
                HistoryDirection::Newer,
                if model.snapshot.history_has_newer {
                    "↓ Newer messages"
                } else {
                    "↓ Continue to live messages"
                },
                "↓ Loading newer messages…",
                "↓ Could not load newer · Retry",
            ),
        ] {
            let active = direction == Some(edge) ||
                edge == HistoryDirection::Newer && direction == Some(HistoryDirection::Latest);
            control.set_text(if active && loading {
                busy
            } else if active && history.failed {
                failed
            } else {
                idle
            });
            components::set_action_enabled(app, control, ActionRole::Secondary, !loading);
        }
    }

    /// Preserve only the visible corridor if a sparse raw page drops every
    /// visible event. These bounded presentation pins never become SDK history.
    pub(super) fn bridge_history_snapshot(&self, snapshot: &mut Snapshot) {
        const MAX_PINS: usize = 128;
        if snapshot.view != self.model.borrow().view {
            return;
        }
        if self.history_scroll.borrow().applying_pin_refresh {
            let mut state = self.history_scroll.borrow_mut();
            state.presentation_epoch = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
            state.preserve_render = true;
            return;
        }
        {
            let mut state = self.history_scroll.borrow_mut();
            if let Some(pending) = state.pending.as_mut() &&
                snapshot.history.automatic_request == Some(pending.request)
            {
                pending.generation = Some(snapshot.history.generation);
            }
            state.presentation_epoch = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
            state.preserve_render = false;
            if snapshot.history.failed {
                state.explicit_latest = false;
            }
        }
        let model = self.model.borrow();
        if self.history_scroll.borrow().explicit_latest {
            self.history_scroll.borrow_mut().bridge.clear();
            return;
        }
        let Some(view) = model.view.as_ref() else {
            return;
        };
        let viewport = self.timeline.viewport_rect();
        let margin = f64::from(viewport.height);
        let cards = self.message_cards.borrow();
        let mut near: HashSet<_> = cards
            .iter()
            .filter_map(|(target, weak)| {
                let rect = weak.upgrade()?.rect();
                (rect.screen_y < viewport.screen_y + margin * 2.0 &&
                    rect.screen_y + f64::from(rect.height) > viewport.screen_y - margin)
                    .then(|| target.clone())
            })
            .collect();
        if let Some(restore) = &self.history_scroll.borrow().anchor_restore {
            near.extend(restore.targets.iter().map(|(target, _)| target.clone()));
            near.extend(
                self.history_scroll
                    .borrow()
                    .bridge
                    .iter()
                    .filter_map(|message| message_interaction::Target::new(view, message)),
            );
        }
        let visible = self.history_viewport_anchors();
        let incoming: HashSet<_> = snapshot
            .messages
            .iter()
            .filter_map(|message| message_interaction::Target::new(view, message))
            .collect();
        let mut state = self.history_scroll.borrow_mut();
        let automatic_direction = state
            .pending
            .as_ref()
            .filter(|pending| {
                snapshot.view.as_ref() == Some(&pending.view) &&
                    pending.generation.is_some_and(|generation| {
                        snapshot.history.committed_generation == Some(generation)
                    })
            })
            .map(|pending| pending.edge.direction);
        state.preserve_render =
            automatic_direction.is_some() && !snapshot.history.loading && !snapshot.history.failed;
        let disjoint = matches!(
            automatic_direction,
            Some(HistoryDirection::Older | HistoryDirection::Newer | HistoryDirection::Latest)
        ) && !snapshot.history.loading &&
            !snapshot.history.failed &&
            !visible.is_empty() &&
            visible.iter().all(|(target, _)| !incoming.contains(target));
        if disjoint {
            // Preserve an actual visible anchor before spending the pin budget
            // on overscan. A very tall terminal can have >128 margin messages.
            let mut pinned: HashSet<_> =
                visible.iter().map(|(target, _)| target.clone()).take(MAX_PINS).collect();
            for message in &model.snapshot.messages {
                if pinned.len() >= MAX_PINS {
                    break;
                }
                if let Some(target) = message_interaction::Target::new(view, message) &&
                    near.contains(&target) &&
                    !incoming.contains(&target)
                {
                    pinned.insert(target);
                }
            }
            state.bridge = model
                .snapshot
                .messages
                .iter()
                .filter(|message| {
                    message_interaction::Target::new(view, message).is_some_and(|target| {
                        pinned.contains(&target) && !incoming.contains(&target)
                    })
                })
                .take(MAX_PINS)
                .cloned()
                .collect();
            state.bridge_direction = automatic_direction;
            state.bridge_order = state
                .bridge
                .iter()
                .filter_map(|message| message_interaction::Target::new(view, message))
                .collect();
        } else {
            state.bridge.retain(|message| {
                message_interaction::Target::new(view, message)
                    .is_some_and(|target| near.contains(&target) && !incoming.contains(&target))
            });
        }
        merge_bridge_messages(snapshot, &mut state);
    }

    /// Change the local-only pin subscription only when its bounded ID set changes.
    pub(super) fn sync_history_pins(&self, app: &App) {
        let Some(view) = self.model.borrow().view.clone() else {
            return;
        };
        let mut state = self.history_scroll.borrow_mut();
        let mut events: Vec<_> =
            state.bridge.iter().filter_map(|message| message.id.clone()).collect();
        events.sort();
        events.dedup();
        if events == state.pin_ids {
            return;
        }
        state.pin_ids = events.clone();
        let request = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        state.pin_request = Some(request);
        drop(state);
        self.emit(app, Intent::HistoryPins { view, request, events });
    }

    pub(super) fn history_pins_updated(
        &self,
        app: &App,
        view: ViewKey,
        request: u64,
        messages: Vec<MessageItem>,
    ) {
        if self.model.borrow().view.as_ref() != Some(&view) ||
            self.history_scroll.borrow().pin_request != Some(request)
        {
            return;
        }
        let mut snapshot = self.model.borrow().snapshot.clone();
        let mut state = self.history_scroll.borrow_mut();
        let previous: HashSet<_> =
            state.bridge.iter().filter_map(|message| message.id.clone()).collect();
        // The service projects only requested local SDK events. Missing entries
        // are unavailable and may not keep displaying their old cached body.
        state.bridge = messages
            .into_iter()
            .filter(|message| message.id.as_ref().is_some_and(|id| previous.contains(id)))
            .collect();
        snapshot
            .messages
            .retain(|message| message.id.as_ref().is_none_or(|id| !previous.contains(id)));
        merge_bridge_messages(&mut snapshot, &mut state);
        state.applying_pin_refresh = true;
        drop(state);
        self.receive(app, BackendEvent::Snapshot(snapshot));
        self.history_scroll.borrow_mut().applying_pin_refresh = false;
        self.sync_history_pins(app);
    }

    fn expire_history_bridge(&self, app: &App) {
        if self.history_scroll.borrow().bridge.is_empty() {
            return;
        }
        let epoch = self.history_scroll.borrow().presentation_epoch;
        let view = self.model.borrow().view.clone();
        let ui = self.clone();
        // Scroll reports can run during parent layout, before child card rects
        // reflect the new offset. Measure only after that frame has settled.
        app.defer(move |cx| {
            if ui.model.borrow().view != view ||
                ui.history_scroll.borrow().presentation_epoch != epoch
            {
                return;
            }
            ui.expire_history_bridge_measured(cx);
        });
    }

    fn expire_history_bridge_measured(&self, app: &App) {
        if self.history_scroll.borrow().anchor_restore.is_some() {
            return;
        }
        if self.history_scroll.borrow().bridge.is_empty() {
            return;
        }
        let viewport = self.timeline.viewport_rect();
        let margin = f64::from(viewport.height);
        let model = self.model.borrow();
        let Some(view) = model.view.as_ref() else {
            return;
        };
        let mut state = self.history_scroll.borrow_mut();
        let mut expired = HashSet::new();
        state.bridge.retain(|message| {
            let Some(target) = message_interaction::Target::new(view, message) else {
                return false;
            };
            let keep = self
                .message_cards
                .borrow()
                .get(&target)
                .and_then(WeakWidget::upgrade)
                .is_some_and(|card| {
                    let rect = card.rect();
                    rect.screen_y < viewport.screen_y + margin * 2.0 &&
                        rect.screen_y + f64::from(rect.height) > viewport.screen_y - margin
                });
            if !keep {
                expired.insert(target);
            }
            keep
        });
        if expired.is_empty() {
            return;
        }
        let view = view.clone();
        let epoch = state.presentation_epoch;
        drop(state);
        drop(model);
        let ui = self.clone();
        app.defer(move |cx| {
            if ui.model.borrow().view.as_ref() != Some(&view) ||
                ui.history_scroll.borrow().presentation_epoch != epoch
            {
                return;
            }
            ui.model.borrow_mut().snapshot.messages.retain(|message| {
                message_interaction::Target::new(&view, message)
                    .is_none_or(|target| !expired.contains(&target))
            });
            ui.render_timeline(cx);
            ui.sync_history_pins(cx);
        });
    }

    pub(super) fn record_history_scroll_delta(&self, delta: f64) {
        if let Some(restore) = self.history_scroll.borrow_mut().anchor_restore.as_mut() {
            for (_, offset) in &mut restore.targets {
                *offset -= delta;
            }
            restore.recorded_user_delta += delta;
            if let Some((from, to)) = restore.correction.as_mut() {
                *from += delta;
                *to += delta;
            }
        }
    }

    /// Insert an input/publication turn between a real native correction and its
    /// deferred settle check, without mutating the widget tree during layout.
    #[cfg(test)]
    pub(super) fn before_history_anchor_settle_for_test(
        &self,
        action: impl FnOnce(&App) + 'static,
    ) {
        self.history_scroll.borrow_mut().anchor_settle_hook = Some(Box::new(action));
    }

    #[cfg(test)]
    pub(super) fn pending_history_anchor_for_test(&self) -> Option<bool> {
        self.history_scroll
            .borrow()
            .anchor_restore
            .as_ref()
            .map(|restore| restore.correction.is_some())
    }

    pub(super) fn cancel_history_anchor_restore(&self) {
        self.history_scroll.borrow_mut().anchor_restore = None;
    }

    /// Keep one last measured viewport through any number of content updates
    /// before layout. Each rebuilt tree gets a new epoch; detached callbacks may
    /// neither consume the anchors nor apply an old correction.
    pub(super) fn install_history_anchor_restore(
        &self,
        app: &App,
        targets: Vec<(message_interaction::Target, f64)>,
    ) {
        let first = targets.iter().find_map(|(target, _)| {
            self.message_cards.borrow().get(target).and_then(WeakWidget::upgrade)
        });
        let Some(first) = first else {
            self.cancel_history_anchor_restore();
            return;
        };
        let epoch = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        {
            let mut state = self.history_scroll.borrow_mut();
            if let Some(restore) = state.anchor_restore.as_mut() {
                restore.epoch = epoch;
                restore.targets = targets;
            } else {
                state.anchor_restore = Some(AnchorRestore {
                    epoch,
                    targets,
                    correction: None,
                    correction_reported: false,
                    recorded_user_delta: 0.0,
                });
            }
        }
        let ui = self.clone();
        first.on_resize(move |cx, _| ui.apply_history_anchor_restore(cx, epoch));
        self.schedule_history_anchor_check(app);
    }

    fn apply_history_anchor_restore(&self, app: &App, epoch: u64) {
        let anchor = {
            let state = self.history_scroll.borrow();
            let Some(restore) =
                state.anchor_restore.as_ref().filter(|restore| restore.epoch == epoch)
            else {
                return;
            };
            if restore.correction.is_some() {
                return;
            }
            restore.targets.iter().find_map(|(target, offset)| {
                self.message_cards
                    .borrow()
                    .get(target)
                    .and_then(WeakWidget::upgrade)
                    .map(|card| (card, *offset))
            })
        };
        let Some((card, offset)) = anchor else {
            self.cancel_history_anchor_restore();
            return;
        };
        let rect = card.rect();
        if rect.width <= 1.0 {
            return;
        }
        let delta = rect.screen_y - self.timeline.viewport_rect().screen_y - offset;
        if delta.abs() > 0.5 {
            let from = self.timeline.scroll_position().1;
            if let Some(restore) = self
                .history_scroll
                .borrow_mut()
                .anchor_restore
                .as_mut()
                .filter(|restore| restore.epoch == epoch)
            {
                restore.correction = Some((from, from + delta));
                restore.correction_reported = false;
            }
            self.message_paging.set(true);
            self.timeline.scroll_by(0.0, delta);
            #[cfg(test)]
            {
                let hook = self.history_scroll.borrow_mut().anchor_settle_hook.take();
                if let Some(hook) = hook {
                    app.defer(move |cx| hook(cx));
                }
            }
        }
        self.schedule_history_anchor_check(app);
    }

    fn schedule_history_anchor_check(&self, app: &App) {
        #[cfg(test)]
        if self.history_scroll.borrow().anchor_settle_hook.is_some() {
            return;
        }
        let Some(epoch) = self
            .history_scroll
            .borrow()
            .anchor_restore
            .as_ref()
            .map(|restore| restore.epoch)
        else {
            return;
        };
        let ui = self.clone();
        app.defer(move |cx| ui.settle_history_anchor_restore(cx, epoch));
    }

    fn settle_history_anchor_restore(&self, app: &App, epoch: u64) {
        #[cfg(test)]
        if self.history_scroll.borrow().anchor_settle_hook.is_some() {
            return;
        }
        let anchor = {
            let state = self.history_scroll.borrow();
            let Some(restore) =
                state.anchor_restore.as_ref().filter(|restore| restore.epoch == epoch)
            else {
                return;
            };
            restore.targets.iter().find_map(|(target, offset)| {
                self.message_cards
                    .borrow()
                    .get(target)
                    .and_then(WeakWidget::upgrade)
                    .map(|card| (card, *offset, restore.correction))
            })
        };
        let Some((card, offset, correction)) = anchor else {
            self.cancel_history_anchor_restore();
            return;
        };
        let rect = card.rect();
        if rect.width <= 1.0 {
            return;
        }
        let viewport = self.timeline.viewport_rect();
        let delta = rect.screen_y - viewport.screen_y - offset;
        let y = self.timeline.scroll_position().1;
        let max = (f64::from(self.timeline.content_view().rect().height) -
            f64::from(viewport.height))
        .max(0.0);
        if delta.abs() <= 0.5 || delta < 0.0 && y <= 0.5 || delta > 0.0 && y >= max - 0.5 {
            self.cancel_history_anchor_restore();
            self.expire_history_bridge(app);
            return;
        }
        if let Some((_, to)) = correction &&
            (y - to.clamp(0.0, max)).abs() > 0.5
        {
            return;
        }
        if let Some(restore) = self
            .history_scroll
            .borrow_mut()
            .anchor_restore
            .as_mut()
            .filter(|restore| restore.epoch == epoch)
        {
            restore.correction = None;
            restore.correction_reported = false;
        }
        self.apply_history_anchor_restore(app, epoch);
    }

    /// Record every visible event, so trimming the opposite edge can choose a
    /// surviving anchor rather than falling back to an obsolete absolute offset.
    pub(super) fn history_viewport_anchors(&self) -> Vec<(message_interaction::Target, f64)> {
        if self.rich_messages.borrow().restoring || self.history_scroll.borrow().explicit_latest {
            return Vec::new();
        }
        if let Some(restore) = &self.history_scroll.borrow().anchor_restore {
            return restore.targets.clone();
        }
        let model = self.model.borrow();
        let viewport = self.timeline.viewport_rect();
        let content = self.timeline.content_view().rect();
        let at_bottom = self.timeline.scroll_position().1 >=
            (f64::from(content.height) - f64::from(viewport.height)).max(0.0) - 1.0;
        if !model.snapshot.history_is_historical &&
            at_bottom &&
            !self.history_scroll.borrow().preserve_render
        {
            return Vec::new();
        }
        let mut anchors: Vec<_> = self
            .message_cards
            .borrow()
            .iter()
            .filter_map(|(target, weak)| {
                if model.view.as_ref() != Some(&target.view) {
                    return None;
                }
                let rect = weak.upgrade()?.rect();
                (rect.width > 1.0 &&
                    rect.screen_y < viewport.screen_y + f64::from(viewport.height) &&
                    rect.screen_y + f64::from(rect.height) > viewport.screen_y)
                    .then(|| (target.clone(), rect.screen_y - viewport.screen_y))
            })
            .collect();
        anchors.sort_by(|a, b| a.1.total_cmp(&b.1));
        anchors
    }
}

/// Stable union of two corridors aligned by shared event identities. The SDK
/// order is authoritative; old pins are never used to reverse common anchors.
fn merge_bridge_messages(snapshot: &mut Snapshot, state: &mut State) {
    let Some(view) = snapshot.view.as_ref() else {
        return;
    };
    if state.bridge.is_empty() {
        state.bridge_order.clear();
        return;
    }
    let incoming: HashSet<_> = snapshot
        .messages
        .iter()
        .filter_map(|message| message_interaction::Target::new(view, message))
        .collect();
    let pins: HashMap<_, _> = state
        .bridge
        .iter()
        .filter_map(|message| {
            message_interaction::Target::new(view, message).map(|target| (target, message.clone()))
        })
        .collect();
    state
        .bridge_order
        .retain(|target| incoming.contains(target) || pins.contains_key(target));
    let shared: Vec<_> = state
        .bridge_order
        .iter()
        .filter(|target| incoming.contains(*target))
        .cloned()
        .collect();
    let shared_set: HashSet<_> = shared.iter().cloned().collect();
    let incoming_shared: Vec<_> = snapshot
        .messages
        .iter()
        .filter_map(|message| message_interaction::Target::new(view, message))
        .filter(|target| shared_set.contains(target))
        .collect();
    if shared != incoming_shared {
        state.bridge.clear();
        state.bridge_order.clear();
        return;
    }
    let older = state.bridge_direction == Some(HistoryDirection::Older);
    let mut candidates: VecDeque<_> = std::mem::take(&mut snapshot.messages).into();
    let mut old: VecDeque<_> = state.bridge_order.iter().cloned().collect();
    let mut output = Vec::with_capacity(candidates.len() + pins.len());
    for anchor in shared {
        let mut new_segment = Vec::new();
        while candidates.front().is_some_and(|message| {
            message_interaction::Target::new(view, message).as_ref() != Some(&anchor)
        }) {
            new_segment.push(candidates.pop_front().unwrap());
        }
        let mut old_segment = Vec::new();
        while old.front().is_some_and(|target| target != &anchor) {
            if let Some(message) = pins.get(&old.pop_front().unwrap()) {
                old_segment.push(message.clone());
            }
        }
        if older {
            output.extend(new_segment);
            output.extend(old_segment);
        } else {
            output.extend(old_segment);
            output.extend(new_segment);
        }
        if let Some(message) = candidates.pop_front() {
            output.push(message);
        }
        old.pop_front();
    }
    let old_segment = old.into_iter().filter_map(|target| pins.get(&target).cloned());
    if older {
        output.extend(candidates);
        output.extend(old_segment);
    } else {
        output.extend(old_segment);
        output.extend(candidates);
    }
    snapshot.messages = output;
}

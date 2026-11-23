//! Bounded conversation selection and explicit historical navigation requests.
use std::collections::VecDeque;

use super::*;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryView {
    pub room: OwnedRoomId,
    pub thread: Option<OwnedEventId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HistoryAction {
    Latest,
    /// Explicit event context without paging away from its anchor.
    Focus(OwnedEventId),
    Older(Option<OwnedEventId>),
    Newer,
}

#[derive(Clone, Debug)]
pub struct HistoryRequest {
    pub view: HistoryView,
    pub action: HistoryAction,
    pub generation: u64,
}

#[derive(Default)]
pub struct HistoryRetention {
    pub request: Option<HistoryRequest>,
    pub recent: VecDeque<OwnedRoomId>,
    pub generation: u64,
    /// The source currently installed; a failed replacement leaves this observer alive.
    pub committed_generation: Option<u64>,
    /// Failed preparation leaves the committed observer and view intact.
    pub failed_generation: Option<u64>,
    notify: Arc<Notify>,
}

impl HistoryRetention {
    pub fn notifier(&self) -> Arc<Notify> {
        self.notify.clone()
    }

    fn request(&mut self, view: HistoryView, action: HistoryAction) {
        self.generation = self.generation.wrapping_add(1);
        self.failed_generation = None;
        self.recent.retain(|room| room != &view.room);
        self.recent.push_back(view.room.clone());
        self.request = Some(HistoryRequest { view, action, generation: self.generation });
        self.notify.notify_one();
    }
}

impl ChatStore {
    pub fn history_window_limit(&self) -> usize {
        self.settings.tunables.history.window_events
    }

    pub fn select_history_view(&mut self, room: OwnedRoomId, thread: Option<OwnedEventId>) {
        let view = HistoryView { room, thread };
        if self.history.request.as_ref().is_some_and(|request| request.view == view) {
            return;
        }
        self.history.request(view, HistoryAction::Latest);
    }

    pub fn request_older_history(
        &mut self,
        room: OwnedRoomId,
        thread: Option<OwnedEventId>,
        anchor: Option<OwnedEventId>,
    ) {
        self.history
            .request(HistoryView { room, thread }, HistoryAction::Older(anchor));
    }

    pub fn focus_history_event(
        &mut self,
        room: OwnedRoomId,
        thread: Option<OwnedEventId>,
        anchor: OwnedEventId,
    ) -> u64 {
        self.history
            .request(HistoryView { room, thread }, HistoryAction::Focus(anchor));
        self.history.generation
    }

    pub fn restore_failed_focus(&mut self, generation: u64, previous: Option<HistoryRequest>) {
        if self
            .history
            .request
            .as_ref()
            .is_some_and(|request| request.generation == generation) &&
            self.history.committed_generation != Some(generation)
        {
            self.history.request = previous;
            self.history.notify.notify_one();
        }
    }

    pub fn request_newer_history(&mut self, room: OwnedRoomId, thread: Option<OwnedEventId>) {
        self.history.request(HistoryView { room, thread }, HistoryAction::Newer);
    }

    pub fn return_to_latest_history(&mut self, room: OwnedRoomId, thread: Option<OwnedEventId>) {
        self.history.request(HistoryView { room, thread }, HistoryAction::Latest);
    }
}

impl RoomInfo {
    /// Move a dormant room's payload out of the store while preserving local queue identity.
    /// The returned payload is destroyed by the worker after it releases the UI lock.
    pub fn release_history(&mut self) -> Self {
        let mut old = std::mem::take(self);
        self.name = old.name.take();
        self.tags = old.tags.take();
        self.flags = old.flags;
        self.pinned_events = std::mem::take(&mut old.pinned_events);
        self.local_send = std::mem::take(&mut old.local_send);
        self.acknowledged_echoes = std::mem::take(&mut old.acknowledged_echoes);
        for (transaction, location) in std::mem::take(&mut old.echo_keys) {
            if matches!(location, EchoLocation::Message(..)) ||
                self.acknowledged_echoes.contains_key(&transaction)
            {
                self.echo_keys.insert(transaction, location);
            }
        }
        for (key, message) in std::mem::take(&mut old.messages).into_entries() {
            if matches!(key.id, MessageId::Local(_)) {
                self.messages.insert(key, message);
            } else {
                old.messages.insert(key, message);
            }
        }
        for (root, messages) in std::mem::take(&mut old.threads) {
            for (key, message) in messages.into_entries() {
                if matches!(key.id, MessageId::Local(_)) {
                    self.threads.entry(root.clone()).or_default().insert(key, message);
                } else {
                    old.threads.entry(root.clone()).or_default().insert(key, message);
                }
            }
        }
        old
    }
}

impl ChatStore {
    /// Full member/receipt lists are retained for cached conversations; dormant
    /// rooms retain only sidebar metadata and explicitly pending local queue state.
    pub fn release_dormant_history(&mut self) -> Vec<RoomInfo> {
        let mut released = Vec::new();
        while self.history.recent.len() > self.settings.tunables.history.cached_rooms {
            let Some(room) = self.history.recent.pop_front() else {
                break;
            };
            if let Some(info) = self.rooms.get_mut(&room) {
                released.push(info.release_history());
            }
        }
        let retained = self.history.recent.iter().collect::<HashSet<_>>();
        let users = self
            .rooms
            .iter()
            .filter(|(room, _)| retained.contains(room))
            .flat_map(|(_, room)| room.memberships.keys().chain(room.display_names.by_ids.keys()))
            .cloned()
            .collect::<HashSet<_>>();
        self.presences.retain(|user, _| users.contains(user));
        released
    }
}

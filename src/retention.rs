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
    notify: Arc<Notify>,
}

impl HistoryRetention {
    pub fn notifier(&self) -> Arc<Notify> {
        self.notify.clone()
    }

    fn request(&mut self, view: HistoryView, action: HistoryAction) {
        self.generation = self.generation.wrapping_add(1);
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

    pub fn request_newer_history(&mut self, room: OwnedRoomId, thread: Option<OwnedEventId>) {
        self.history.request(HistoryView { room, thread }, HistoryAction::Newer);
    }

    pub fn return_to_latest_history(&mut self, room: OwnedRoomId, thread: Option<OwnedEventId>) {
        self.history.request(HistoryView { room, thread }, HistoryAction::Latest);
    }
}

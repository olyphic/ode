//! Inline silent posters and one explicit video playback overlay.
use std::sync::Arc;

use opentui::native::ImageFit;
use opentui::widget::VideoView;

use super::super::video::{self, VideoAttachment, VideoFile};
use super::*;

type Key = (ViewKey, String, Option<usize>);

#[derive(Clone)]
enum Loaded {
    Loading,
    Ready(Arc<VideoFile>),
    Failed,
}

struct Entry {
    video: VideoAttachment,
    loaded: Loaded,
    poster: Option<VideoView>,
    poster_failed: bool,
}

enum Poster {
    Loading { download: bool },
    Ready(ImageView),
    Missing { download: bool },
}

struct PosterEntry {
    video: VideoAttachment,
    state: Poster,
    bytes: usize,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Target {
    view: ViewKey,
    room: String,
    event: String,
    item: Option<usize>,
    pub(super) video: VideoAttachment,
}

impl Target {
    fn identity(&self) -> crate::backend::audio::Target {
        crate::backend::audio::Target {
            view: self.view.clone(),
            event: self.event.clone(),
            item: self.item,
            owner: 0,
        }
    }
    fn key(&self) -> Key {
        (self.view.clone(), self.event.clone(), self.item)
    }
}

#[derive(Default)]
pub(super) struct VideoUi {
    entries: HashMap<Key, Entry>,
    order: VecDeque<Key>,
    inline: Vec<(VideoView, Arc<VideoFile>)>,
    posters: HashMap<Key, PosterEntry>,
    poster_order: VecDeque<Key>,
    inline_posters: Vec<ImageView>,
    target: Option<Target>,
    viewer_file: Option<Arc<VideoFile>>,
    external_busy: bool,
    device_permit: Option<crate::backend::audio::VideoDevicePermit>,
}

pub(super) fn automatic_poster(video: &VideoAttachment) -> bool {
    video.thumbnail.is_none() && video.size.is_some_and(|size| size > 0 && size <= 32 * 1024 * 1024)
}

fn duration(milliseconds: Option<u64>) -> String {
    milliseconds.map_or(String::new(), |ms| {
        let seconds = ms / 1000;
        format!(" · {}:{:02}", seconds / 60, seconds % 60)
    })
}

impl VideoUi {
    fn trim_posters(&mut self) {
        while self.posters.len() > media::MAX_CACHE_ITEMS ||
            self.posters.values().map(|entry| entry.bytes).sum::<usize>() >
                media::MAX_CACHE_BYTES
        {
            let Some(old) = self.poster_order.pop_front() else {
                break;
            };
            self.posters.remove(&old);
        }
    }

    fn trim(&mut self) {
        while self.entries.len() > video::MAX_CACHE_FILES ||
            self.entries
                .values()
                .map(|entry| {
                    match &entry.loaded {
                        Loaded::Ready(file) => file.len(),
                        _ => 0,
                    }
                })
                .sum::<usize>() >
                video::MAX_CACHE_BYTES
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(entry) = self.entries.remove(&oldest) &&
                let Some(poster) = entry.poster
            {
                poster.pause();
                poster.close();
            }
        }
    }
}

impl ClientUi {
    pub(super) fn reconcile_video_viewer(&self, app: &App) {
        if self.model.borrow().dialog != Some(Dialog::Video) {
            return;
        }
        let target = self.videos.borrow().target.clone();
        if let Some(target) = target &&
            self.video_item_target(&target.view, &target.event, target.item).as_ref() !=
                Some(&target)
        {
            self.close_dialog(app);
            self.set_status("That video is no longer available.");
        }
    }

    pub(super) fn video_external_opened(
        &self,
        app: &App,
        identity: &crate::backend::audio::Target,
        owner: u64,
        result: Result<(), String>,
    ) {
        if self.model.borrow().dialog == Some(Dialog::Video) &&
            self.model.borrow().dialog_epoch == owner &&
            self.videos
                .borrow()
                .target
                .as_ref()
                .is_some_and(|target| target.identity() == *identity) &&
            let Some(viewer) = self.video_viewer.borrow().as_ref()
        {
            self.videos.borrow_mut().external_busy = false;
            viewer.set_external_enabled(app, true);
            viewer.set_status(match &result {
                Ok(()) => "Opened externally",
                Err(error) => error,
            });
        }
    }

    pub(crate) fn release_videos(&self, app: &App) {
        self.reset_audio_viewer(app);
        self.stop_read_admission(app);
        self.reset_video_viewer(app);
        let mut state = self.videos.borrow_mut();
        for entry in state.entries.values() {
            if let Some(poster) = &entry.poster {
                poster.pause();
                poster.close();
            }
        }
        state.inline.clear();
        state.entries.clear();
        state.order.clear();
        state.posters.clear();
        state.poster_order.clear();
        state.inline_posters.clear();
    }

    pub(super) fn clear_inline_videos(&self) {
        let mut state = self.videos.borrow_mut();
        state.inline.clear();
        state.inline_posters.clear();
    }

    pub(super) fn sync_video_opacity(&self, opacity: f32) {
        for (poster, _) in &self.videos.borrow().inline {
            poster.opacity(opacity);
        }
        for poster in &self.videos.borrow().inline_posters {
            poster.opacity(opacity);
        }
    }

    pub(super) fn resize_video_posters(&self, app: &App) {
        let available = app.size().0.saturating_sub(35).clamp(8, 40);
        for (poster, _) in &self.videos.borrow().inline {
            poster.width(available);
        }
        for poster in &self.videos.borrow().inline_posters {
            poster.width(available);
        }
    }

    fn video_target(&self, room: &str, event: &str) -> Option<Target> {
        let view = self.model.borrow().view.clone()?;
        if view.room != room {
            return None;
        }
        self.video_item_target(&view, event, None)
    }
    pub(super) fn video_item_target(
        &self,
        view: &ViewKey,
        event: &str,
        item: Option<usize>,
    ) -> Option<Target> {
        let probe = crate::backend::audio::Target {
            view: view.clone(),
            event: event.into(),
            item,
            owner: 0,
        };
        let message = self.audio_message(&probe)?;
        let video = match item {
            None => message.video,
            Some(index) => message.gallery.iter().find(|entry| entry.index == index)?.video.clone(),
        }?;
        Some(Target {
            view: view.clone(),
            room: view.room.clone(),
            event: event.into(),
            item,
            video,
        })
    }

    fn request_video(&self, app: &App, target: &Target, retry: bool) {
        let key = target.key();
        let mut state = self.videos.borrow_mut();
        state.order.retain(|existing| existing != &key);
        state.order.push_back(key.clone());
        if let Some(entry) = state.entries.get(&key) &&
            entry.video == target.video &&
            (!retry || !matches!(entry.loaded, Loaded::Failed))
        {
            return;
        }
        if let Some(old) = state.entries.remove(&key) &&
            let Some(poster) = old.poster
        {
            poster.pause();
            poster.close();
        }
        state.entries.insert(key, Entry {
            video: target.video.clone(),
            loaded: Loaded::Loading,
            poster: None,
            poster_failed: false,
        });
        state.trim();
        drop(state);
        self.emit(app, Intent::LoadVideo {
            target: target.identity(),
            video: target.video.clone(),
        });
    }

    fn request_video_poster(&self, app: &App, target: &Target, allow_download: bool) {
        let key = target.key();
        let mut state = self.videos.borrow_mut();
        if let Some(existing) = state.posters.get(&key).filter(|entry| entry.video == target.video)
        {
            match existing.state {
                Poster::Ready(_) => return,
                Poster::Loading { download } | Poster::Missing { download }
                    if download || !allow_download =>
                {
                    return;
                },
                _ => {},
            }
        }
        state.poster_order.retain(|old| old != &key);
        state.poster_order.push_back(key.clone());
        state.posters.insert(key.clone(), PosterEntry {
            video: target.video.clone(),
            state: Poster::Loading { download: allow_download },
            bytes: 0,
        });
        state.trim_posters();
        drop(state);
        self.emit(app, Intent::LoadVideoPoster {
            target: target.identity(),
            video: target.video.clone(),
            allow_download,
        });
    }

    pub(super) fn receive_video_poster(
        &self,
        app: &App,
        identity: crate::backend::audio::Target,
        video: VideoAttachment,
        result: Result<Option<Arc<Vec<u8>>>, String>,
    ) {
        let room = identity.view.room.clone();
        let event = identity.event.clone();
        let key = (identity.view.clone(), event.clone(), identity.item);
        let current = self.video_item_target(&identity.view, &event, identity.item);
        let state = self.videos.borrow();
        if current.as_ref().is_some_and(|target| target.video != video) ||
            (current.is_none() &&
                state.posters.get(&key).is_none_or(|entry| entry.video != video))
        {
            return;
        }
        if state
            .posters
            .get(&key)
            .is_some_and(|entry| entry.video == video && matches!(entry.state, Poster::Ready(_)))
        {
            return; // A late cache-only miss cannot replace a generated poster.
        }
        let download = state.posters.get(&key).is_some_and(|entry| {
            matches!(
                entry.state,
                Poster::Loading { download: true } | Poster::Missing { download: true }
            )
        });
        drop(state);
        let bytes = result.ok().flatten();
        let size = bytes.as_ref().map_or(0, |bytes| bytes.len());
        let picture = bytes.and_then(|bytes| media::preview(app, &bytes, 40, 10).ok());
        let size = if picture.is_some() { size } else { 0 };
        let focus_picture = picture.clone();
        if let Some(picture) = &picture {
            picture.focusable(true).mouse_pointer(MousePointer::POINTER);
            let ui = self.clone();
            let identity = identity.clone();
            let expected = video.clone();
            components::activate(picture, move |cx| {
                if ui
                    .video_item_target(&identity.view, &identity.event, identity.item)
                    .is_some_and(|current| current.video == expected)
                {
                    ui.open_gallery_video(cx, &identity.view, &identity.event, identity.item);
                }
            });
        }
        let mut state = self.videos.borrow_mut();
        let mut restore_focus = false;
        if picture.is_some() &&
            let Some(native) = state.entries.get_mut(&key).and_then(|entry| entry.poster.take())
        {
            restore_focus = native.is_focused();
            native.pause();
            native.close();
            native.detach();
        }
        state.posters.insert(key.clone(), PosterEntry {
            video,
            state: picture.map_or(Poster::Missing { download }, Poster::Ready),
            bytes: size,
        });
        state.poster_order.retain(|old| old != &key);
        state.poster_order.push_back(key);
        state.trim_posters();
        drop(state);
        if self.model.borrow().view.as_ref().is_some_and(|view| view.room == room) {
            self.render_timeline(app);
            if restore_focus &&
                self.model.borrow().dialog.is_none() &&
                let Some(picture) = focus_picture
            {
                picture.focus();
            }
        }
    }

    pub(super) fn receive_video(
        &self,
        app: &App,
        identity: crate::backend::audio::Target,
        video: VideoAttachment,
        result: Result<Arc<VideoFile>, String>,
    ) {
        let room = identity.view.room.clone();
        let event = identity.event.clone();
        let key = (identity.view.clone(), event.clone(), identity.item);
        let target = Target {
            view: identity.view.clone(),
            room: room.clone(),
            event: event.clone(),
            item: identity.item,
            video: video.clone(),
        };
        let current = self.video_item_target(&identity.view, &event, identity.item);
        {
            let mut state = self.videos.borrow_mut();
            if current.as_ref().is_some_and(|current| current != &target) ||
                (current.is_none() &&
                    state.entries.get(&key).is_none_or(|entry| entry.video != video))
            {
                return;
            }
            let entry = state.entries.entry(key.clone()).or_insert_with(|| {
                Entry {
                    video: video.clone(),
                    loaded: Loaded::Loading,
                    poster: None,
                    poster_failed: false,
                }
            });
            if entry.video != video {
                if let Some(poster) = entry.poster.take() {
                    poster.pause();
                    poster.close();
                }
                entry.video = video;
                entry.poster_failed = false;
            }
            entry.loaded = match result {
                Ok(file) => Loaded::Ready(file),
                Err(_) => Loaded::Failed,
            };
            state.order.retain(|old| old != &key);
            state.order.push_back(key);
            state.trim();
        }
        if self.model.borrow().dialog == Some(Dialog::Video) &&
            self.videos.borrow().target.as_ref() == Some(&target) &&
            self.video_item_target(&identity.view, &event, identity.item).as_ref() ==
                Some(&target)
        {
            self.load_video_viewer(app, &target);
        }
        if self.model.borrow().view.as_ref().is_some_and(|view| view.room == room) {
            self.render_timeline(app);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_video(
        &self,
        app: &App,
        card: &View,
        room: &str,
        event: &str,
        video: &VideoAttachment,
        automatic: bool,
        automatic_thumbnail: bool,
        probe_poster: bool,
    ) {
        let Some(target) = self.video_target(room, event) else {
            return;
        };
        if target.video != *video {
            return;
        }
        let key = target.key();
        if let Some(thumbnail) = &video.thumbnail {
            self.render_image(app, card, room, event, thumbnail, automatic_thumbnail);
        } else {
            if automatic || probe_poster {
                self.request_video_poster(app, &target, automatic);
            }
            let cached = self
                .videos
                .borrow()
                .posters
                .get(&key)
                .filter(|entry| entry.video == *video)
                .and_then(|entry| {
                    if let Poster::Ready(picture) = &entry.state {
                        Some(picture.clone())
                    } else {
                        None
                    }
                });
            if let Some(picture) = cached {
                picture
                    .opacity(self.inline_image_opacity())
                    .width(app.size().0.saturating_sub(35).clamp(8, 40));
                card.add(&picture);
                self.videos.borrow_mut().inline_posters.push(picture);
            } else {
                let loaded = self
                    .videos
                    .borrow()
                    .entries
                    .get(&key)
                    .filter(|entry| entry.video == *video)
                    .map(|entry| (entry.loaded.clone(), entry.poster.clone(), entry.poster_failed));
                match loaded {
                    Some((Loaded::Ready(file), existing, failed)) if !failed => {
                        let poster = existing.or_else(|| {
                            let poster = VideoView::new(app)
                                .audio(false)
                                .autoplay(false)
                                .max_fps(1)
                                .size(40, 10)
                                .shrink(0.0)
                                .fit(ImageFit::Contain)
                                .focusable(true)
                                .mouse_pointer(MousePointer::POINTER);
                            if poster.open(file.path()).is_err() {
                                if let Some(entry) = self.videos.borrow_mut().entries.get_mut(&key)
                                {
                                    entry.poster_failed = true;
                                }
                                return None;
                            }
                            let ui = self.clone();
                            let target = target.clone();
                            components::activate(&poster, move |cx| {
                                ui.open_captured_video(cx, &target)
                            });
                            if let Some(entry) = self.videos.borrow_mut().entries.get_mut(&key) {
                                entry.poster = Some(poster.clone());
                            }
                            Some(poster)
                        });
                        if let Some(poster) = poster {
                            poster
                                .opacity(self.inline_image_opacity())
                                .width(app.size().0.saturating_sub(35).clamp(8, 40));
                            card.add(&poster);
                            self.videos.borrow_mut().inline.push((poster, file));
                        }
                    },
                    Some((Loaded::Loading, _, _)) => {
                        card.add(
                            &Text::new(app, "Loading video preview…")
                                .fg(app.theme().muted)
                                .height(1),
                        );
                    },
                    None if self.videos.borrow().posters.get(&key).is_some_and(|entry| {
                        entry.video == *video &&
                            matches!(entry.state, Poster::Loading { download: true })
                    }) =>
                    {
                        card.add(
                            &Text::new(app, "Loading video preview…")
                                .fg(app.theme().muted)
                                .height(1),
                        );
                    },
                    _ => {},
                }
            }
        }
        let label = format!("▶ Play{}", duration(video.duration_ms));
        card.add(&button(app, &label, {
            let ui = self.clone();
            move |cx| ui.open_captured_video(cx, &target)
        }));
    }

    fn open_captured_video(&self, app: &App, target: &Target) {
        if self.video_item_target(&target.view, &target.event, target.item).as_ref() == Some(target)
        {
            self.open_gallery_video(app, &target.view, &target.event, target.item);
        }
    }
    pub(super) fn open_message_video(&self, app: &App, room: &str, event: &str) {
        let Some(view) = self.model.borrow().view.clone() else {
            return;
        };
        if view.room != room {
            return;
        }
        self.open_gallery_video(app, &view, event, None);
    }
    pub(super) fn open_gallery_video(
        &self,
        app: &App,
        view: &ViewKey,
        event: &str,
        item: Option<usize>,
    ) {
        let Some(target) = self.video_item_target(view, event, item) else {
            return;
        };
        if self.defer_video_for_audio(app, target.identity(), target.video.clone()) {
            return;
        }
        self.reset_video_viewer(app);
        self.videos.borrow_mut().target = Some(target.clone());
        if let Some(viewer) = self.video_viewer.borrow().as_ref() {
            viewer.set_caption(&target.video.filename);
            viewer.set_status("Loading video…");
            viewer.set_external_enabled(app, true);
        }
        self.open_dialog(app, Dialog::Video);
        self.request_video(app, &target, true);
        self.load_video_viewer(app, &target);
    }

    fn load_video_viewer(&self, app: &App, target: &Target) {
        let key = target.key();
        let loaded = self
            .videos
            .borrow()
            .entries
            .get(&key)
            .filter(|entry| entry.video == target.video)
            .map(|entry| entry.loaded.clone());
        let Some(viewer) = self.video_viewer.borrow().as_ref().cloned() else {
            return;
        };
        match loaded {
            Some(Loaded::Ready(file)) => {
                if self
                    .videos
                    .borrow()
                    .viewer_file
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &file))
                {
                    return;
                }
                if self.videos.borrow().device_permit.is_none() {
                    match crate::backend::audio::claim_video_device() {
                        Ok(permit) => self.videos.borrow_mut().device_permit = Some(permit),
                        Err(error) => {
                            viewer.set_status(&error);
                            return;
                        },
                    }
                }
                self.videos.borrow_mut().viewer_file = Some(file.clone());
                if viewer.set_video(app, file.path()).is_err() {
                    self.videos.borrow_mut().device_permit = None;
                    viewer.set_status("This video can’t play here. Open externally to watch it.");
                }
            },
            Some(Loaded::Failed) => {
                viewer.set_status(
                    "Could not load this video. Open externally to download and watch it.",
                )
            },
            _ => {},
        }
    }

    pub(super) fn reset_video_viewer(&self, app: &App) {
        if let Some(viewer) = self.video_viewer.borrow().as_ref() {
            viewer.root.visible(false);
            viewer.reset(app);
        }
        let mut state = self.videos.borrow_mut();
        state.target = None;
        state.viewer_file = None;
        state.device_permit = None;
        state.external_busy = false;
    }

    pub(super) fn open_video_externally(&self, app: &App) {
        if self.videos.borrow().external_busy {
            return;
        }
        let Some(target) = self.videos.borrow().target.clone() else {
            return;
        };
        if self.video_item_target(&target.view, &target.event, target.item).as_ref() !=
            Some(&target)
        {
            return;
        }
        self.videos.borrow_mut().external_busy = true;
        if let Some(viewer) = self.video_viewer.borrow().as_ref() {
            viewer.pause();
            viewer.reset(app);
            self.videos.borrow_mut().device_permit = None;
            viewer.set_external_enabled(app, false);
            viewer.set_status("Opening externally…");
        }
        let file = self.videos.borrow().viewer_file.clone();
        let owner = self.model.borrow().dialog_epoch;
        self.emit(app, Intent::OpenVideoExternally {
            target: target.identity(),
            video: target.video,
            file,
            owner,
        });
    }
}

#[cfg(test)]
#[path = "video_ui_tests.rs"]
mod tests;

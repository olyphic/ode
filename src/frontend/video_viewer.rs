//! Native playback inside a modal; fetching and external launching belong to the parent.
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use opentui::app::TimerId;
use opentui::native::ImageFit;
use opentui::prelude::*;
use opentui::widget::{VideoEvent, VideoView};

use super::components::{self, ActionRole};

const PLAYBACK_ERROR: &str = "This video can’t play here. Open externally to watch it.";
type Action = Rc<dyn Fn(&mut Cx<'_>)>;

#[derive(Default)]
struct State {
    video: Option<VideoView>,
    watchdog: Option<TimerId>,
    muted: bool,
}

#[derive(Clone)]
pub(super) struct VideoViewer {
    pub root: View,
    pub canvas: View,
    pub controls: Vec<AnyWidget>,
    caption: Text,
    status: Text,
    progress: Text,
    hint: Text,
    toolbar: View,
    play: Text,
    external: Text,
    close: Text,
    state: Rc<RefCell<State>>,
    external_enabled: Rc<Cell<bool>>,
    on_external: Action,
}

fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn stop(state: &Rc<RefCell<State>>, app: &App) {
    let (video, timer) = {
        let mut state = state.borrow_mut();
        (state.video.take(), state.watchdog.take())
    };
    if let Some(timer) = timer {
        app.cancel_timer(timer);
    }
    if let Some(video) = video {
        video.pause();
        video.close();
        video.detach();
    }
}

impl VideoViewer {
    pub fn new(
        app: &App,
        on_close: impl Fn(&mut Cx<'_>) + 'static,
        on_external: impl Fn(&mut Cx<'_>) + 'static,
    ) -> Self {
        let theme = app.theme();
        let root = View::new(app)
            .absolute()
            .z_index(11)
            .position(Edge::Left, 1)
            .position(Edge::Right, 1)
            .position(Edge::Top, 1)
            .position(Edge::Bottom, 1)
            .border(BorderStyle::Rounded)
            .border_color(theme.border)
            .padding(1)
            .gap(1)
            .bg(components::surface(&theme))
            .visible(false);
        let canvas = View::new(app).grow(1.0).min_height(1).min_width(0).focusable(true);
        let caption = Text::new(app, "Video").bold().height(1).shrink(0.0);
        let status = Text::new(app, "").fg(theme.muted).max_height(2).shrink(0.0).visible(false);
        let progress = Text::new(app, "").fg(theme.muted).height(1).shrink(0.0).visible(false);
        let hint = Text::new(
            app,
            "Space play/pause · ←→ seek · 0 start · m mute · o external · Esc close",
        )
        .fg(theme.muted)
        .height(1)
        .shrink(0.0);
        let play = components::action_label(app, "Play", ActionRole::Secondary);
        let external = components::action_label(app, "Open externally", ActionRole::Secondary);
        let state = Rc::new(RefCell::new(State::default()));
        let close = components::action_text(app, "Close", ActionRole::Secondary, {
            let state = Rc::downgrade(&state);
            move |cx| {
                if let Some(state) = state.upgrade() {
                    stop(&state, cx);
                }
                on_close(cx);
            }
        });
        let toolbar = View::new(app)
            .row()
            .flex_wrap(Wrap::Wrap)
            .gap(2)
            .shrink(0.0)
            .child(&play)
            .child(&external)
            .child(&close);
        root.add(&caption)
            .add(&status)
            .add(&canvas)
            .add(&progress)
            .add(&toolbar)
            .add(&hint);
        let viewer = Self {
            root,
            canvas,
            caption,
            status,
            progress,
            hint,
            toolbar,
            play,
            external,
            close,
            controls: vec![],
            state,
            external_enabled: Rc::new(Cell::new(true)),
            on_external: Rc::new(on_external),
        };
        components::activate(&viewer.play, {
            let state = Rc::downgrade(&viewer.state);
            move |_| {
                let video = state.upgrade().and_then(|state| state.borrow().video.clone());
                if let Some(video) = video {
                    video.toggle();
                }
            }
        });
        components::activate(&viewer.external, {
            let state = Rc::downgrade(&viewer.state);
            let action = viewer.on_external.clone();
            move |cx| {
                let video = state.upgrade().and_then(|state| state.borrow().video.clone());
                if let Some(video) = video {
                    video.pause();
                }
                action(cx);
            }
        });
        let mut viewer = viewer;
        viewer.controls = vec![
            viewer.canvas.as_any(),
            viewer.play.as_any(),
            viewer.external.as_any(),
            viewer.close.as_any(),
        ];
        components::set_action_enabled(app, &viewer.play, ActionRole::Secondary, false);
        viewer.resize(app);
        viewer
    }

    pub fn set_caption(&self, caption: &str) {
        self.caption.set_text(caption.replace(['\n', '\r', '\t'], " "));
    }

    pub fn set_status(&self, status: &str) {
        self.status.set_text(status).visible(!status.is_empty());
    }

    pub fn set_external_enabled(&self, app: &App, enabled: bool) {
        self.external_enabled.set(enabled);
        components::set_action_enabled(app, &self.external, ActionRole::Secondary, enabled);
    }

    pub fn pause(&self) {
        let video = self.state.borrow().video.clone();
        if let Some(video) = video {
            video.pause();
        }
    }

    pub fn reset(&self, app: &App) {
        stop(&self.state, app);
        self.canvas.clear();
        self.state.borrow_mut().muted = false;
        self.play.set_text("Play");
        components::set_action_enabled(app, &self.play, ActionRole::Secondary, false);
        self.progress.set_text("").visible(false);
        self.set_status("");
    }

    pub fn set_video(&self, app: &App, path: &Path) -> std::result::Result<(), String> {
        self.reset(app);
        let video = VideoView::new(app)
            .width(Length::Percent(100.0))
            .height(Length::Percent(100.0))
            .min_height(0)
            .min_width(0)
            .fit(ImageFit::Contain)
            .max_fps(30);
        let info = match video.open(path) {
            Ok(info) => info,
            Err(_) => {
                video.pause();
                video.close();
                self.set_status(PLAYBACK_ERROR);
                return Err(PLAYBACK_ERROR.into());
            },
        };
        *self.state.borrow_mut() = State { video: Some(video.clone()), ..State::default() };
        video.on_event({
            let state = Rc::downgrade(&self.state);
            let play = self.play.clone();
            let progress = self.progress.clone();
            let status = self.status.clone();
            move |cx, event| {
                let Some(state) = state.upgrade() else { return };
                let player = state.borrow().video.clone();
                let Some(player) = player else { return };
                if matches!(event, VideoEvent::Error(_)) {
                    stop(&state, cx);
                    play.set_text("Play");
                    components::set_action_enabled(cx, &play, ActionRole::Secondary, false);
                    progress.visible(false);
                    status.set_text(PLAYBACK_ERROR).visible(true);
                    return;
                }
                play.set_text(if player.is_playing() { "Pause" } else { "Play" });
                components::restyle_action(cx, &play, ActionRole::Secondary);
                if let VideoEvent::Time(time) | VideoEvent::Seek(time) = event {
                    let muted = if state.borrow().muted {
                        " · muted"
                    } else {
                        ""
                    };
                    progress
                        .set_text(format!("{} / {}{muted}", clock(*time), clock(info.duration)))
                        .visible(true);
                }
            }
        });
        self.canvas.add(&video);
        components::set_action_enabled(app, &self.play, ActionRole::Secondary, true);
        self.progress
            .set_text(format!("0:00 / {}", clock(info.duration)))
            .visible(true);
        if self.root.is_shown() && super::dialog::is_attached(app, &self.root) {
            video.play();
        }
        if self.state.borrow().video.is_none() {
            return Err(PLAYBACK_ERROR.into());
        }
        let timer = app.set_interval(Duration::from_millis(100), {
            let root = self.root.downgrade();
            let state = Rc::downgrade(&self.state);
            let play = self.play.clone();
            let progress = self.progress.clone();
            move |cx| {
                if root
                    .upgrade()
                    .is_some_and(|root| root.is_shown() && super::dialog::is_attached(cx, &root))
                {
                    return;
                }
                if let Some(state) = state.upgrade() {
                    stop(&state, cx);
                    play.set_text("Play");
                    components::set_action_enabled(cx, &play, ActionRole::Secondary, false);
                    progress.visible(false);
                }
            }
        });
        self.state.borrow_mut().watchdog = Some(timer);
        self.resize(app);
        Ok(())
    }

    pub fn resize(&self, app: &App) {
        let (width, height) = app.size();
        self.root
            .padding(if width < 40 || height < 16 { 0 } else { 1 })
            .gap(u16::from(height >= 14));
        self.external.set_text(if width < 54 {
            "Open · o"
        } else {
            "Open externally"
        });
        self.toolbar.gap(if width < 54 { 1 } else { 2 });
        self.hint.visible(width >= 72 && height >= 18);
        self.retheme(app);
    }

    pub fn retheme(&self, app: &App) {
        let theme = app.theme();
        self.root.bg(components::surface(&theme)).border_color(theme.border);
        self.caption.fg(theme.foreground);
        self.status.fg(theme.muted);
        self.progress.fg(theme.muted);
        self.hint.fg(theme.muted);
        for action in [&self.play, &self.external, &self.close] {
            components::restyle_action(app, action, ActionRole::Secondary);
        }
    }

    pub fn key(&self, cx: &mut Cx<'_>, key: &KeyEvent) -> bool {
        if !self.root.is_shown() {
            return false;
        }
        if key.matches("o") {
            if self.external_enabled.get() {
                self.pause();
                (self.on_external)(cx);
            }
            return true;
        }
        let video = self.state.borrow().video.clone();
        if key.matches("space") {
            // Buttons keep normal Space activation; canvas Space controls playback.
            if [&self.play, &self.external, &self.close]
                .iter()
                .any(|control| control.is_focused())
            {
                return false;
            }
            if let Some(video) = video {
                video.toggle();
            }
        } else if key.matches("left") || key.matches("right") {
            if let Some(video) = video {
                let position = video.state().map_or(Duration::ZERO, |state| state.current_time);
                video.seek(if key.matches("left") {
                    position.saturating_sub(Duration::from_secs(5))
                } else {
                    position.saturating_add(Duration::from_secs(5))
                });
            }
        } else if key.matches("home") || key.matches("0") {
            if let Some(video) = video {
                video.seek(Duration::ZERO);
            }
        } else if key.matches("m") {
            if let Some(video) = video {
                let muted = {
                    let mut state = self.state.borrow_mut();
                    state.muted = !state.muted;
                    state.muted
                };
                video.muted(muted);
                if let (Some(position), Some(info)) = (video.state(), video.info()) {
                    self.progress.set_text(format!(
                        "{} / {}{}",
                        clock(position.current_time),
                        clock(info.duration),
                        if muted { " · muted" } else { "" }
                    ));
                }
            }
        } else {
            return false;
        }
        true
    }
}

#[cfg(test)]
#[path = "video_viewer_tests.rs"]
mod tests;

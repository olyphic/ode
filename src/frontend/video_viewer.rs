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
use super::keyboard::{Argument, Interaction, Invocation};
use super::keyboard_surfaces::{BindingSpec, Selection, SurfaceBindings};

#[derive(Clone, Copy)]
pub(super) enum VideoAction {
    External,
    Toggle,
    SeekBack,
    SeekForward,
    Start,
    Mute,
}

fn interaction(app: &App, canvas: u32, identity: String) -> Interaction {
    let canvas_focused = app.focused().is_some_and(|control| control.id() == canvas);
    Interaction {
        path: vec!["app".into(), "dialog".into(), "video".into()],
        instance: app.focus_generation().rotate_left(32) ^
            app.focused().map_or(u64::from(canvas), |control| u64::from(control.id())),
        app_instance: app.instance_id(),
        session: app.instance_id(),
        target: Some(identity.clone()),
        facts: if canvas_focused {
            ["video.canvas".into(), identity].into_iter().collect()
        } else {
            [identity].into_iter().collect()
        },
        ..Default::default()
    }
}

const PLAYBACK_ERROR: &str = "This video can’t play here. Open externally to watch it.";
type Action = Rc<dyn Fn(&mut Cx<'_>)>;
type OriginGuard = Rc<dyn Fn(&Invocation) -> Result<(), String>>;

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
    bindings: SurfaceBindings<VideoAction>,
    generation: Rc<Cell<u64>>,
    origin_guard: Rc<RefCell<OriginGuard>>,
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

/// Pure Rust defaults shared by runtime construction and config validation.
pub(super) fn binding_specs() -> Vec<BindingSpec<VideoAction>> {
    vec![
        BindingSpec::new("video", "video.open_external", "o", VideoAction::External),
        BindingSpec::new("video", "video.toggle", "space", VideoAction::Toggle)
            .when("video.canvas"),
        BindingSpec::new("video", "video.seek_back", "left", VideoAction::SeekBack),
        BindingSpec::new("video", "video.seek_forward", "right", VideoAction::SeekForward),
        BindingSpec::new("video", "video.start", "home", VideoAction::Start),
        BindingSpec::new("video", "video.start", "0", VideoAction::Start),
        BindingSpec::new("video", "video.mute", "m", VideoAction::Mute),
    ]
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
        let hint = Text::new(app, "Video controls").fg(theme.muted).height(1).shrink(0.0);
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
            generation: Rc::new(Cell::new(0)),
            origin_guard: Rc::new(RefCell::new(Rc::new(|_| {
                Err("The originating video interaction is no longer available.".into())
            }))),
            bindings: SurfaceBindings::new(binding_specs()),
        };
        viewer.bindings.set_app_instance(app.instance_id());
        let state = Rc::downgrade(&viewer.state);
        let external_enabled = Rc::downgrade(&viewer.external_enabled);
        let generation = Rc::downgrade(&viewer.generation);
        let origin_guard = Rc::downgrade(&viewer.origin_guard);
        let root = viewer.root.downgrade_typed();
        let root_id = viewer.root.id();
        let owner = app.downgrade();
        viewer.bindings.set_availability(move |operation, invocation| {
            let owner = owner.upgrade().ok_or_else(|| {
                "The originating video application is no longer available.".to_owned()
            })?;
            if invocation.origin.app_instance != owner.instance_id() {
                return Err("The originating video application has changed.".into());
            }
            let root = root
                .upgrade()
                .ok_or_else(|| "The video viewer is no longer available.".to_owned())?;
            if !root.is_shown() || !super::dialog::is_attached(&owner, &root) {
                return Err("The video viewer is no longer open.".into());
            }
            let generation = generation
                .upgrade()
                .ok_or_else(|| "The video target is no longer available.".to_owned())?;
            let identity = format!("video.generation:{root_id}:{}", generation.get());
            if !invocation.origin.facts.contains(&identity) {
                return Err("The original video has been replaced.".into());
            }
            if invocation.origin.target.as_deref() != Some(identity.as_str()) {
                let guard = origin_guard.upgrade().ok_or_else(|| {
                    "The originating video interaction is no longer available.".to_owned()
                })?;
                (guard.borrow())(invocation)?;
            }
            if matches!(operation, VideoAction::External) {
                if external_enabled.upgrade().is_some_and(|enabled| enabled.get()) {
                    Ok(())
                } else {
                    Err("External viewing is unavailable for this attachment.".into())
                }
            } else if state.upgrade().is_some_and(|state| state.borrow().video.is_some()) {
                Ok(())
            } else {
                Err("Video playback is not available yet.".into())
            }
        });
        components::activate(&viewer.play, {
            let state = Rc::downgrade(&viewer.state);
            let status = viewer.status.downgrade_typed();
            let bindings = viewer.bindings.clone();
            let canvas = viewer.canvas.id();
            let root = viewer.root.id();
            let generation = viewer.generation.clone();
            move |cx| {
                match bindings.invoke(
                    "video.toggle",
                    Argument::None,
                    interaction(
                        cx,
                        canvas,
                        format!("video.generation:{root}:{}", generation.get()),
                    ),
                ) {
                    Selection::Action(VideoAction::Toggle) => {
                        if let Some(video) =
                            state.upgrade().and_then(|state| state.borrow().video.clone())
                        {
                            video.toggle();
                        }
                    },
                    Selection::Unavailable(reason) => {
                        if let Some(status) = status.upgrade() {
                            status.set_text(reason).visible(true);
                        }
                    },
                    _ => {},
                }
            }
        });
        components::activate(&viewer.external, {
            let state = Rc::downgrade(&viewer.state);
            let action = viewer.on_external.clone();
            let status = viewer.status.downgrade_typed();
            let bindings = viewer.bindings.clone();
            let canvas = viewer.canvas.id();
            let root = viewer.root.id();
            let generation = viewer.generation.clone();
            move |cx| {
                match bindings.invoke(
                    "video.open_external",
                    Argument::None,
                    interaction(
                        cx,
                        canvas,
                        format!("video.generation:{root}:{}", generation.get()),
                    ),
                ) {
                    Selection::Action(VideoAction::External) => {
                        if let Some(video) =
                            state.upgrade().and_then(|state| state.borrow().video.clone())
                        {
                            video.pause();
                        }
                        action(cx);
                    },
                    Selection::Unavailable(reason) => {
                        if let Some(status) = status.upgrade() {
                            status.set_text(reason).visible(true);
                        }
                    },
                    _ => {},
                }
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

    pub fn set_origin_guard(&self, guard: impl Fn(&Invocation) -> Result<(), String> + 'static) {
        *self.origin_guard.borrow_mut() = Rc::new(guard);
    }

    pub fn binding_identity(&self) -> String {
        format!("video.generation:{}:{}", self.root.id(), self.generation.get())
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
        self.generation.set(self.generation.get().wrapping_add(1));
        self.bindings.cancel_pending();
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
        let hints = super::image_viewer::shortcut_hints(&interaction(
            app,
            self.canvas.id(),
            self.binding_identity(),
        ));
        let key = |action: &str| hints.get(action).cloned().unwrap_or_else(|| "unbound".into());
        self.hint.set_text(format!(
            "{} play/pause · {}/{} seek · {} start · {} mute · {} external · {} close",
            key("video.toggle"),
            key("video.seek_back"),
            key("video.seek_forward"),
            key("video.start"),
            key("video.mute"),
            key("video.open_external"),
            key("interaction.cancel")
        ));
        self.root
            .padding(if width < 40 || height < 16 { 0 } else { 1 })
            .gap(u16::from(height >= 14));
        self.external.set_text(if width < 54 {
            format!("Open · {}", key("video.open_external"))
        } else {
            "Open externally".into()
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
        self.resize(cx);
        let selection = self
            .bindings
            .dispatch(key, interaction(cx, self.canvas.id(), self.binding_identity()));
        let action = match selection {
            Selection::Action(action) => action,
            Selection::Unavailable(reason) => {
                self.set_status(&reason);
                return true;
            },
            Selection::NoMatch => return false,
            _ => return true,
        };
        if matches!(action, VideoAction::External) {
            if self.external_enabled.get() {
                self.pause();
                (self.on_external)(cx);
            } else {
                self.set_status("External viewing is unavailable for this attachment.");
            }
            return true;
        }
        let Some(video) = self.state.borrow().video.clone() else {
            self.set_status("Video playback is not available yet.");
            return true;
        };
        match action {
            VideoAction::Toggle => {
                video.toggle();
            },
            VideoAction::SeekBack | VideoAction::SeekForward => {
                let position = video.state().map_or(Duration::ZERO, |state| state.current_time);
                video.seek(if matches!(action, VideoAction::SeekBack) {
                    position.saturating_sub(Duration::from_secs(5))
                } else {
                    position.saturating_add(Duration::from_secs(5))
                });
            },
            VideoAction::Start => {
                video.seek(Duration::ZERO);
            },
            VideoAction::Mute => {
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
            },
            VideoAction::External => unreachable!(),
        }
        true
    }
}

#[cfg(test)]
#[path = "video_viewer_tests.rs"]
mod tests;

#[cfg(test)]
mod captured_origin_tests {
    use opentui::testing::TestApp;

    use super::*;

    #[test]
    fn captured_video_origin_rejects_reset_and_replacement_without_native_playback() {
        let app = TestApp::new(100, 30);
        let viewer = VideoViewer::new(&app, |_| {}, |_| {});
        app.root().add(&viewer.root);
        viewer.root.visible(true);
        viewer.canvas.focus();
        let captured = interaction(&app, viewer.canvas.id(), viewer.binding_identity());
        assert!(
            viewer
                .bindings
                .availability("video.open_external", captured.clone())
                .is_ok()
        );
        viewer.reset(&app);
        assert!(viewer.bindings.availability("video.open_external", captured).is_err());
        let mut root_origin = interaction(&app, viewer.canvas.id(), viewer.binding_identity());
        root_origin.target = Some("dialog:7".into());
        viewer.set_origin_guard(|_| Err("The originating dialog has been replaced.".into()));
        assert!(
            viewer
                .bindings
                .availability("video.open_external", root_origin.clone())
                .is_err()
        );
        viewer.set_origin_guard(|_| Ok(()));
        assert!(
            viewer
                .bindings
                .availability("video.open_external", root_origin.clone())
                .is_ok()
        );
        let fixture = tempfile::tempdir().unwrap();
        assert!(viewer.set_video(&app, &fixture.path().join("missing.mp4")).is_err());
        assert!(
            viewer.bindings.availability("video.open_external", root_origin).is_err(),
            "local replacement invalidates a root capture even if its dialog epoch remains unchanged"
        );
        assert!(
            viewer
                .bindings
                .availability(
                    "video.open_external",
                    interaction(&app, viewer.canvas.id(), viewer.binding_identity())
                )
                .is_ok()
        );
    }
}

//! Audio controls and supplied waveform presentation; playback belongs to the backend.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use opentui::prelude::*;

use super::components::{self, ActionRole};
use super::keyboard::{Argument, Interaction, Invocation};
use super::keyboard_surfaces::{BindingSpec, Selection, SurfaceBindings};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AudioAction {
    Toggle,
    Stop,
    SeekBack,
    SeekForward,
    Start,
    Mute,
    Save,
    External,
    Close,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum AudioViewerState {
    Loading,
    Ready,
    Playing,
    Paused,
    Seeking,
    Buffering,
    Ended,
    Stopping,
    #[default]
    Stopped,
    Failed,
}

impl AudioViewerState {
    fn prepared(self) -> bool {
        matches!(self, Self::Ready | Self::Playing | Self::Paused | Self::Buffering | Self::Ended)
    }
}

#[derive(Default)]
struct State {
    playback: AudioViewerState,
    position_ms: u64,
    duration_ms: Option<u64>,
    muted: bool,
    seek_enabled: bool,
    save_enabled: bool,
    external_enabled: bool,
    waveform: Vec<u8>,
}

type Action = Rc<dyn Fn(&mut Cx<'_>, AudioAction)>;
type OriginGuard = Rc<dyn Fn(&Invocation) -> Result<(), String>>;

#[derive(Clone)]
pub(super) struct AudioViewer {
    pub root: View,
    pub canvas: View,
    pub controls: Vec<AnyWidget>,
    caption: Text,
    status: Text,
    progress: Text,
    waveform: Text,
    hint: Text,
    toolbar: View,
    palette: Rc<Cell<(Color, Color)>>,
    columns: Rc<Cell<usize>>,
    close_label: Rc<RefCell<String>>,
    actions: Vec<(AudioAction, Text)>,
    state: Rc<RefCell<State>>,
    bindings: SurfaceBindings<AudioAction>,
    generation: Rc<Cell<u64>>,
    origin_guard: Rc<RefCell<OriginGuard>>,
    on_action: Action,
}

fn interaction(app: &App, canvas: u32, identity: String) -> Interaction {
    let canvas_focused = app.focused().is_some_and(|control| control.id() == canvas);
    Interaction {
        path: vec!["app".into(), "dialog".into(), "audio".into()],
        instance: app.focus_generation().rotate_left(32) ^
            app.focused().map_or(u64::from(canvas), |control| u64::from(control.id())),
        app_instance: app.instance_id(),
        session: app.instance_id(),
        target: Some(identity.clone()),
        facts: if canvas_focused {
            ["audio.canvas".into(), identity].into_iter().collect()
        } else {
            [identity].into_iter().collect()
        },
        ..Default::default()
    }
}

fn action_id(action: AudioAction) -> &'static str {
    match action {
        AudioAction::Toggle => "audio.toggle",
        AudioAction::Stop => "audio.stop",
        AudioAction::SeekBack => "audio.seek_back",
        AudioAction::SeekForward => "audio.seek_forward",
        AudioAction::Start => "audio.start",
        AudioAction::Mute => "audio.mute",
        AudioAction::Save => "audio.save",
        AudioAction::External => "audio.open_external",
        AudioAction::Close => "audio.close",
    }
}

/// Defaults participate in the same configurable registry as the other media surfaces.
pub(super) fn binding_specs() -> Vec<BindingSpec<AudioAction>> {
    vec![
        BindingSpec::new("audio", "audio.toggle", "space", AudioAction::Toggle)
            .when("audio.canvas"),
        BindingSpec::new("audio", "audio.stop", "s", AudioAction::Stop),
        BindingSpec::new("audio", "audio.seek_back", "left", AudioAction::SeekBack),
        BindingSpec::new("audio", "audio.seek_forward", "right", AudioAction::SeekForward),
        BindingSpec::new("audio", "audio.start", "home", AudioAction::Start),
        BindingSpec::new("audio", "audio.start", "0", AudioAction::Start),
        BindingSpec::new("audio", "audio.mute", "m", AudioAction::Mute),
        BindingSpec::new("audio", "audio.save", "ctrl+s", AudioAction::Save),
        BindingSpec::new("audio", "audio.open_external", "o", AudioAction::External),
        BindingSpec::new("audio", "audio.close", "escape", AudioAction::Close),
    ]
}

fn availability(state: &State, action: AudioAction) -> Result<(), String> {
    match action {
        AudioAction::Close => Ok(()),
        AudioAction::Save if state.save_enabled => Ok(()),
        AudioAction::External if state.external_enabled => Ok(()),
        AudioAction::Save => Err("Saving is unavailable for this attachment.".into()),
        AudioAction::External => Err("External opening is unavailable for this attachment.".into()),
        AudioAction::Toggle
            if !matches!(
                state.playback,
                AudioViewerState::Loading | AudioViewerState::Seeking | AudioViewerState::Stopping
            ) =>
        {
            Ok(())
        },
        AudioAction::Stop
            if !matches!(
                state.playback,
                AudioViewerState::Stopping | AudioViewerState::Stopped | AudioViewerState::Failed
            ) =>
        {
            Ok(())
        },
        AudioAction::SeekBack | AudioAction::SeekForward | AudioAction::Start
            if state.playback.prepared() && state.seek_enabled =>
        {
            Ok(())
        },
        AudioAction::SeekBack | AudioAction::SeekForward | AudioAction::Start => {
            Err("Seeking is unavailable for this audio.".into())
        },
        AudioAction::Mute if state.playback.prepared() => Ok(()),
        _ => Err("Audio playback is not available yet.".into()),
    }
}

fn clock(milliseconds: u64) -> String {
    let seconds = milliseconds / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub(super) fn waveform_text(samples: &[u8], columns: usize) -> String {
    if samples.is_empty() {
        return "No waveform supplied".into();
    }
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let width = columns.clamp(1, 64);
    (0..width)
        .map(|index| {
            let start = index * samples.len() / width;
            let end = ((index + 1) * samples.len() / width).max(start + 1);
            let amplitude = samples[start..end].iter().copied().max().unwrap_or(0);
            BARS[usize::from(amplitude) * 7 / 255]
        })
        .collect()
}

impl AudioViewer {
    pub fn new(app: &App, on_action: impl Fn(&mut Cx<'_>, AudioAction) + 'static) -> Self {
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
        let caption = Text::new(app, "Audio").bold().height(1).shrink(0.0);
        let status = Text::new(app, "Stopped").fg(theme.muted).height(1).shrink(0.0);
        let waveform = Text::new(app, "────────────────────────────────")
            .fg(theme.accent)
            .height(1)
            .min_width(0);
        let canvas = View::new(app)
            .grow(1.0)
            .min_height(1)
            .min_width(0)
            .justify(Justify::Center)
            .align_items(Align::Center)
            .focusable(true)
            .child(&waveform);
        let progress = Text::new(app, "0:00 / unknown duration")
            .fg(theme.muted)
            .height(1)
            .shrink(0.0);
        let primary = View::new(app).row().align_items(Align::Center).gap(2).shrink(0.0);
        let toolbar = View::new(app).row().flex_wrap(Wrap::Wrap).gap(2).shrink(0.0);
        let hint = Text::new(app, "Audio controls").fg(theme.muted).height(1).shrink(0.0);
        let actions: Vec<_> = [
            (AudioAction::Toggle, "Play"),
            (AudioAction::Stop, "Stop"),
            (AudioAction::SeekBack, "−10s"),
            (AudioAction::SeekForward, "+10s"),
            (AudioAction::Start, "Restart"),
            (AudioAction::Mute, "Mute"),
            (AudioAction::Save, "Save"),
            (AudioAction::External, "Open externally"),
            (AudioAction::Close, "Close"),
        ]
        .into_iter()
        .map(|(action, label)| {
            let control = if action == AudioAction::Toggle {
                components::action_label(app, label, ActionRole::Primary)
            } else {
                components::compact_action_label(app, label)
            };
            if action == AudioAction::Toggle {
                primary.add(&control);
            } else {
                toolbar.add(&control);
            }
            (action, control)
        })
        .collect();
        primary.add(&progress);
        root.add(&caption)
            .add(&status)
            .add(&canvas)
            .add(&primary)
            .add(&toolbar)
            .add(&hint);
        let state = Rc::new(RefCell::new(State::default()));
        let mut viewer = Self {
            root,
            canvas,
            controls: Vec::new(),
            caption,
            status,
            progress,
            waveform,
            hint,
            toolbar,
            palette: Rc::new(Cell::new((theme.accent, theme.muted))),
            columns: Rc::new(Cell::new(64)),
            close_label: Rc::new(RefCell::new("Close".into())),
            actions,
            state,
            bindings: SurfaceBindings::new(binding_specs()),
            generation: Rc::new(Cell::new(0)),
            origin_guard: Rc::new(RefCell::new(Rc::new(|_| {
                Err("The originating audio interaction is no longer available.".into())
            }))),
            on_action: Rc::new(on_action),
        };
        viewer.bindings.set_app_instance(app.instance_id());
        let state = Rc::downgrade(&viewer.state);
        let generation = Rc::downgrade(&viewer.generation);
        let origin_guard = Rc::downgrade(&viewer.origin_guard);
        let root = viewer.root.downgrade_typed();
        let root_id = viewer.root.id();
        let owner = app.downgrade();
        viewer.bindings.set_availability(move |operation, invocation| {
            let owner = owner.upgrade().ok_or("The audio application is no longer available.")?;
            if invocation.origin.app_instance != owner.instance_id() {
                return Err("The originating audio application has changed.".into());
            }
            let root = root.upgrade().ok_or("The audio viewer is no longer available.")?;
            if !root.is_shown() || !super::dialog::is_attached(&owner, &root) {
                return Err("The audio viewer is no longer open.".into());
            }
            let generation =
                generation.upgrade().ok_or("The audio target is no longer available.")?;
            let identity = format!("audio.generation:{root_id}:{}", generation.get());
            if !invocation.origin.facts.contains(&identity) {
                return Err("The original audio has been replaced.".into());
            }
            if invocation.origin.target.as_deref() != Some(identity.as_str()) {
                let guard = origin_guard
                    .upgrade()
                    .ok_or("The originating audio interaction is unavailable.")?;
                (guard.borrow())(invocation)?;
            }
            let state = state.upgrade().ok_or("The audio target is no longer available.")?;
            availability(&state.borrow(), *operation)
        });
        for (action, control) in &viewer.actions {
            let action = *action;
            let bindings = viewer.bindings.clone();
            let generation = viewer.generation.clone();
            let canvas = viewer.canvas.id();
            let root = viewer.root.id();
            let callback = viewer.on_action.clone();
            let status = viewer.status.downgrade_typed();
            components::activate(control, move |cx| {
                match bindings.invoke(
                    action_id(action),
                    Argument::None,
                    interaction(
                        cx,
                        canvas,
                        format!("audio.generation:{root}:{}", generation.get()),
                    ),
                ) {
                    Selection::Action(selected) => callback(cx, selected),
                    Selection::Unavailable(reason) => {
                        if let Some(status) = status.upgrade() {
                            status.set_text(reason).visible(true);
                        }
                    },
                    _ => {},
                }
            });
        }
        viewer.controls.push(viewer.canvas.as_any());
        viewer
            .controls
            .extend(viewer.actions.iter().map(|(_, control)| control.as_any()));
        viewer.refresh(app);
        viewer.resize(app);
        viewer
    }

    pub fn set_origin_guard(&self, guard: impl Fn(&Invocation) -> Result<(), String> + 'static) {
        *self.origin_guard.borrow_mut() = Rc::new(guard);
    }

    pub fn binding_identity(&self) -> String {
        format!("audio.generation:{}:{}", self.root.id(), self.generation.get())
    }

    pub fn set_close_label(&self, label: &str) {
        *self.close_label.borrow_mut() = label.into();
        if let Some((_, control)) =
            self.actions.iter().find(|(action, _)| *action == AudioAction::Close)
        {
            control.set_text(label);
        }
    }
    pub fn set_caption(&self, caption: &str) {
        self.caption.set_text(
            caption
                .chars()
                .take(512)
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>(),
        );
    }

    pub fn set_status(&self, status: &str) {
        self.status
            .set_text(status.chars().take(512).collect::<String>())
            .visible(!status.is_empty());
    }

    pub fn set_state(&self, app: &App, state: AudioViewerState) {
        self.state.borrow_mut().playback = state;
        self.set_status(match state {
            AudioViewerState::Loading => "Loading audio…",
            AudioViewerState::Ready => "Ready",
            AudioViewerState::Playing => "",
            AudioViewerState::Paused => "Paused",
            AudioViewerState::Seeking => "Seeking…",
            AudioViewerState::Buffering => "Buffering…",
            AudioViewerState::Ended => "Finished",
            AudioViewerState::Stopping => "Stopping audio…",
            AudioViewerState::Stopped => "Stopped",
            AudioViewerState::Failed => "Audio is unavailable. Retry or save the attachment.",
        });
        self.refresh(app);
    }

    pub fn set_progress(&self, position_ms: u64, duration_ms: Option<u64>) {
        let mut state = self.state.borrow_mut();
        state.position_ms = position_ms;
        state.duration_ms = duration_ms;
        self.progress.set_text(format!(
            "{} / {}{}",
            clock(position_ms),
            duration_ms.map(clock).unwrap_or_else(|| {
                if self.columns.get() < 28 {
                    "unknown".into()
                } else {
                    "unknown duration".into()
                }
            }),
            if state.muted && self.columns.get() >= 40 {
                " · muted"
            } else {
                ""
            }
        ));
        drop(state);
        self.refresh_waveform();
    }

    pub fn set_muted(&self, app: &App, muted: bool) {
        let (position, duration) = {
            let mut state = self.state.borrow_mut();
            state.muted = muted;
            (state.position_ms, state.duration_ms)
        };
        self.set_progress(position, duration);
        self.refresh(app);
    }

    pub fn set_seek_enabled(&self, app: &App, enabled: bool) {
        self.state.borrow_mut().seek_enabled = enabled;
        self.refresh(app);
    }

    pub fn set_export_enabled(&self, app: &App, save: bool, external: bool) {
        let mut state = self.state.borrow_mut();
        state.save_enabled = save;
        state.external_enabled = external;
        drop(state);
        self.refresh(app);
    }

    pub fn set_waveform(&self, samples: &[u8]) {
        self.state.borrow_mut().waveform = samples.iter().copied().take(256).collect();
        self.refresh_waveform();
    }

    fn refresh_waveform(&self) {
        let width = self.columns.get();
        let state = self.state.borrow();
        let bars = if state.waveform.is_empty() {
            "─".repeat(width)
        } else {
            waveform_text(&state.waveform, width)
        };
        let count = bars.chars().count();
        let head = state.duration_ms.filter(|duration| *duration > 0).map(|duration| {
            (((u128::from(state.position_ms.min(duration)) * count as u128) / u128::from(duration))
                as usize)
                .min(count.saturating_sub(1))
        });
        let (accent, muted) = self.palette.get();
        let spans: Vec<_> = bars
            .chars()
            .enumerate()
            .map(|(index, bar)| {
                let played = head.is_some_and(|head| index < head);
                let playhead = head == Some(index);
                let glyph = if playhead {
                    '┃'
                } else if state.waveform.is_empty() && played {
                    '━'
                } else {
                    bar
                };
                Span::styled(
                    glyph.to_string(),
                    Style::new().fg(if played || playhead { accent } else { muted }),
                )
            })
            .collect();
        self.waveform.set_text(spans);
    }

    fn refresh(&self, app: &App) {
        let state = self.state.borrow();
        let close_label = self.close_label.borrow();
        for (action, control) in &self.actions {
            if app.size().0 < 40 && *action != AudioAction::Toggle {
                control.set_text(match action {
                    AudioAction::Stop => "[]",
                    AudioAction::SeekBack => "<",
                    AudioAction::SeekForward => ">",
                    AudioAction::Start => "0",
                    AudioAction::Mute => {
                        if state.muted {
                            "M!"
                        } else {
                            "M"
                        }
                    },
                    AudioAction::Save => "S",
                    AudioAction::External => "O",
                    AudioAction::Close => "X",
                    _ => "",
                });
            } else if *action == AudioAction::Toggle {
                control.set_text(
                    if matches!(
                        state.playback,
                        AudioViewerState::Playing | AudioViewerState::Buffering
                    ) {
                        "Pause"
                    } else if state.playback == AudioViewerState::Failed {
                        "Retry"
                    } else {
                        "Play"
                    },
                );
            } else if *action == AudioAction::Mute {
                control.set_text(if state.muted { "Unmute" } else { "Mute" });
            } else {
                control.set_text(match action {
                    AudioAction::Stop => "Stop",
                    AudioAction::SeekBack => "−10s",
                    AudioAction::SeekForward => "+10s",
                    AudioAction::Start => "Restart",
                    AudioAction::Save => "Save",
                    AudioAction::External => {
                        if app.size().0 < 70 {
                            "Open"
                        } else {
                            "Open externally"
                        }
                    },
                    AudioAction::Close => close_label.as_str(),
                    _ => "",
                });
            }
            let enabled = availability(&state, *action).is_ok();
            control.focusable(enabled).mouse_pointer(if enabled {
                MousePointer::POINTER
            } else {
                MousePointer::DEFAULT
            });
            if *action == AudioAction::Toggle {
                components::restyle_action(app, control, ActionRole::Primary);
                if enabled {
                    let (fg, bg) = components::filled_action_colors(app, ActionRole::Primary);
                    control.fg(fg).bg(bg).bold();
                }
            } else {
                components::restyle_compact_action(app, control);
            }
        }
    }

    pub fn reset(&self, app: &App) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.bindings.cancel_pending();
        *self.state.borrow_mut() = State::default();
        self.set_progress(0, None);
        self.set_state(app, AudioViewerState::Stopped);
        self.refresh_waveform();
    }

    pub fn resize(&self, app: &App) {
        let (width, height) = app.size();
        let panel_width = width.saturating_sub(2).min(80);
        let panel_height = height.saturating_sub(2).min(12);
        self.columns.set(
            usize::from(panel_width.saturating_sub(if width < 40 || height < 16 { 4 } else { 6 }))
                .clamp(1, 64),
        );
        let (position, duration) = {
            let state = self.state.borrow();
            (state.position_ms, state.duration_ms)
        };
        self.set_progress(position, duration);
        let left = (width.saturating_sub(panel_width)) / 2;
        let top = (height.saturating_sub(panel_height)) / 2;
        self.root
            .position(Edge::Left, left)
            .position(Edge::Right, width.saturating_sub(left + panel_width))
            .position(Edge::Top, top)
            .position(Edge::Bottom, height.saturating_sub(top + panel_height))
            .padding(if width < 40 || height < 16 { 0 } else { 1 })
            .gap(0);
        self.toolbar.gap(if width < 54 { 1 } else { 2 });
        self.hint.visible(height >= 14);
        let hints = super::image_viewer::shortcut_hints(&interaction(
            app,
            self.canvas.id(),
            self.binding_identity(),
        ));
        let key = |action: &str| hints.get(action).cloned().unwrap_or_else(|| "unbound".into());
        self.hint.set_text(if width < 70 {
            format!("{} play/pause · {} close", key("audio.toggle"), key("audio.close"))
        } else {
            format!(
                "{} play/pause · {}/{} seek · {} close",
                key("audio.toggle"),
                key("audio.seek_back"),
                key("audio.seek_forward"),
                key("audio.close")
            )
        });
        self.refresh_waveform();
        self.refresh(app);
        self.retheme(app);
    }

    pub fn retheme(&self, app: &App) {
        let theme = app.theme();
        self.root.bg(components::surface(&theme)).border_color(theme.border);
        self.caption.fg(theme.foreground);
        self.status
            .fg(if self.state.borrow().playback == AudioViewerState::Failed {
                theme.error
            } else {
                theme.muted
            });
        self.progress.fg(theme.muted);
        self.palette.set((theme.accent, theme.muted));
        self.refresh_waveform();
        self.hint.fg(theme.muted);
        self.refresh(app);
    }

    pub fn key(&self, cx: &mut Cx<'_>, key: &KeyEvent) -> bool {
        if !self.root.is_shown() {
            return false;
        }
        self.resize(cx);
        match self
            .bindings
            .dispatch(key, interaction(cx, self.canvas.id(), self.binding_identity()))
        {
            Selection::Action(action) => {
                (self.on_action)(cx, action);
                true
            },
            Selection::Unavailable(reason) => {
                self.set_status(&reason);
                true
            },
            Selection::NoMatch => false,
            _ => true,
        }
    }
}

#[cfg(test)]
#[path = "audio_viewer_tests.rs"]
mod tests;

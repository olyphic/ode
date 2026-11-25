//! Full-window original-image viewing. Loading and media validation belong to the media service.
use std::cell::{Cell, RefCell};
use std::io::Cursor;
use std::rc::Rc;
use std::sync::Arc;

use image::ImageReader;
use opentui::prelude::*;

use super::components::{self, ActionRole};
use super::keyboard::{Argument, Interaction, Invocation};
use super::keyboard_surfaces::{BindingSpec, Selection, SurfaceBindings};
use super::media;

#[derive(Clone, Copy)]
enum ImageAction {
    ZoomIn,
    ZoomOut,
    Fit,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Top,
    Bottom,
    Close,
}

/// Shortcut labels come from the active generation, including removals/blocks.
pub(super) fn shortcut_hints(origin: &Interaction) -> std::collections::BTreeMap<String, String> {
    let mut hints: std::collections::BTreeMap<String, String> = Default::default();
    for rule in super::keyboard_surfaces::query_winners(origin) {
        let Some(action) = rule.action else {
            continue;
        };
        let modified = rule.key.contains('+');
        let label = rule
            .key
            .split('+')
            .map(|part| {
                match part {
                    "ctrl" => "Ctrl".into(),
                    "shift" => "Shift".into(),
                    "alt" | "meta" => "Alt".into(),
                    "escape" => "Esc".into(),
                    "space" => "Space".into(),
                    "plus" => "+".into(),
                    "left" => "←".into(),
                    "right" => "→".into(),
                    "up" => "↑".into(),
                    "down" => "↓".into(),
                    part if modified && part.chars().count() == 1 => part.to_uppercase(),
                    part => part.to_owned(),
                }
            })
            .collect::<Vec<_>>()
            .join("+");
        hints
            .entry(action)
            .and_modify(|current| {
                if label.chars().count() < current.chars().count() ||
                    (label.chars().count() == current.chars().count() &&
                        label.as_str() < current.as_str())
                {
                    *current = label.clone();
                }
            })
            .or_insert(label);
    }
    hints
}

struct Picture {
    widget: ImageView,
    _bytes: Arc<Vec<u8>>,
    pixels: (u32, u32),
}

#[derive(Default)]
struct State {
    picture: Option<Picture>,
    /// Fit-relative power-of-two magnification: 0 = fit, 1 = twice fit, up to 3 = eight times fit.
    level: u8,
    drag: Option<Drag>,
    zoom_scroll: Option<(f64, f64)>,
}

struct Drag {
    pointer: (u16, u16),
    scroll: (f64, f64),
}

type Close = Rc<dyn Fn(&mut Cx<'_>)>;
type OriginGuard = Rc<dyn Fn(&Invocation) -> Result<(), String>>;

#[derive(Clone)]
pub(super) struct ImageViewer {
    pub root: View,
    pub canvas: ScrollBox,
    /// Canvas, zoom out, zoom in, fit, close; the parent dialog owns its Tab trap.
    pub controls: Vec<AnyWidget>,
    caption: Text,
    zoom_label: Text,
    status: Text,
    hint: Text,
    state: Rc<RefCell<State>>,
    close: Close,
    buttons: Vec<Text>,
    bindings: SurfaceBindings<ImageAction>,
    generation: Rc<Cell<u64>>,
    origin_guard: Rc<RefCell<OriginGuard>>,
}

fn control(app: &App, label: &'static str, action: impl Fn(&mut Cx<'_>) + 'static) -> Text {
    components::action_text(app, label, ActionRole::Secondary, action)
}

/// Fit pixels into terminal cells, approximating each cell as twice as high as it is wide.
fn fit(pixels: (u32, u32), available: (u16, u16), level: u8) -> (u16, u16) {
    let (width, height) = (u64::from(pixels.0.max(1)), u64::from(pixels.1.max(1)));
    let (columns, rows) = (u64::from(available.0.max(1)), u64::from(available.1.max(1)));
    let needed_rows = (columns * height).div_ceil(width * 2).max(1);
    let (columns, rows) = if needed_rows <= rows {
        (columns, needed_rows)
    } else {
        ((rows * width * 2 / height).max(1).min(columns), rows)
    };
    let scale = 1u64 << level.min(3);
    (
        (columns * scale).min(u64::from(u16::MAX)) as u16,
        (rows * scale).min(u64::from(u16::MAX)) as u16,
    )
}

impl ImageViewer {
    pub fn new(app: &App, on_close: impl Fn(&mut Cx<'_>) + 'static) -> Self {
        let theme = app.theme();
        let caption = Text::new(app, "Image").bold().grow(1.0).height(1).selectable(false);
        let zoom_label = Text::new(app, "Fit").fg(theme.muted).height(1).shrink(0.0);
        let status = Text::new(app, "").fg(theme.muted).height(1).visible(false);
        let hint = Text::new(app, "Wheel zoom · drag pan")
            .fg(theme.muted)
            .height(1)
            .selectable(false);
        let canvas = ScrollBox::new(app)
            .grow(1.0)
            .min_height(1)
            .axes(true, true)
            .sticky(false)
            .scrollbars(true)
            .scrollbar_arrows(false)
            .focusable(true);
        canvas.set_keymap(opentui::input::Keymap::new());
        canvas.content_view().align_items(Align::Center).justify(Justify::Center);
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
        let mut viewer = Self {
            root,
            canvas,
            controls: vec![],
            caption,
            zoom_label,
            status,
            hint,
            state: Rc::new(RefCell::new(State::default())),
            close: Rc::new(on_close),
            buttons: vec![],
            generation: Rc::new(Cell::new(0)),
            origin_guard: Rc::new(RefCell::new(Rc::new(|_| {
                Err("The originating image interaction is no longer available.".into())
            }))),
            bindings: SurfaceBindings::new([
                BindingSpec::new("image", "image.zoom_in", "plus", ImageAction::ZoomIn),
                BindingSpec::new("image", "image.zoom_in", "=", ImageAction::ZoomIn),
                BindingSpec::new("image", "image.zoom_in", "shift+plus", ImageAction::ZoomIn),
                BindingSpec::new("image", "image.zoom_in", "shift+=", ImageAction::ZoomIn),
                BindingSpec::new("image", "image.zoom_out", "-", ImageAction::ZoomOut),
                BindingSpec::new("image", "image.zoom_out", "_", ImageAction::ZoomOut),
                BindingSpec::new("image", "image.zoom_out", "shift+_", ImageAction::ZoomOut),
                BindingSpec::new("image", "image.zoom_out", "shift+-", ImageAction::ZoomOut),
                BindingSpec::new("image", "image.fit", "0", ImageAction::Fit),
                BindingSpec::new("image", "image.pan_left", "left", ImageAction::Left),
                BindingSpec::new("image", "image.pan_left", "h", ImageAction::Left)
                    .when("image.canvas"),
                BindingSpec::new("image", "image.pan_right", "l", ImageAction::Right)
                    .when("image.canvas"),
                BindingSpec::new("image", "image.pan_up", "k", ImageAction::Up)
                    .when("image.canvas"),
                BindingSpec::new("image", "image.pan_down", "j", ImageAction::Down)
                    .when("image.canvas"),
                BindingSpec::new("image", "image.top", "home", ImageAction::Top)
                    .when("image.canvas"),
                BindingSpec::new("image", "image.bottom", "end", ImageAction::Bottom)
                    .when("image.canvas"),
                BindingSpec::new("image", "image.pan_right", "right", ImageAction::Right),
                BindingSpec::new("image", "image.pan_up", "up", ImageAction::Up),
                BindingSpec::new("image", "image.pan_down", "down", ImageAction::Down),
                BindingSpec::new("image", "image.page_up", "pageup", ImageAction::PageUp),
                BindingSpec::new("image", "image.page_down", "pagedown", ImageAction::PageDown),
                BindingSpec::new("image", "image.close", "escape", ImageAction::Close),
            ]),
        };
        viewer.bindings.set_app_instance(app.instance_id());
        let state = Rc::downgrade(&viewer.state);
        let generation = Rc::downgrade(&viewer.generation);
        let origin_guard = Rc::downgrade(&viewer.origin_guard);
        let root = viewer.root.downgrade_typed();
        let root_id = viewer.root.id();
        let owner = app.downgrade();
        viewer.bindings.set_availability(move |operation, invocation| {
            let owner = owner.upgrade().ok_or_else(|| {
                "The originating image application is no longer available.".to_owned()
            })?;
            if invocation.origin.app_instance != owner.instance_id() {
                return Err("The originating image application has changed.".into());
            }
            let root = root
                .upgrade()
                .ok_or_else(|| "The image viewer is no longer available.".to_owned())?;
            if !root.is_shown() || !super::dialog::is_attached(&owner, &root) {
                return Err("The image viewer is no longer open.".into());
            }
            let generation = generation
                .upgrade()
                .ok_or_else(|| "The image target is no longer available.".to_owned())?;
            let identity = format!("image.generation:{root_id}:{}", generation.get());
            if !invocation.origin.facts.contains(&identity) {
                return Err("The original image has been replaced.".into());
            }
            if invocation.origin.target.as_deref() != Some(identity.as_str()) {
                let guard = origin_guard.upgrade().ok_or_else(|| {
                    "The originating image interaction is no longer available.".to_owned()
                })?;
                (guard.borrow())(invocation)?;
            }
            if matches!(operation, ImageAction::Close) ||
                state.upgrade().is_some_and(|state| state.borrow().picture.is_some())
            {
                Ok(())
            } else {
                Err("The image is not available yet.".into())
            }
        });
        let zoom_out = control(app, "−", {
            let viewer = viewer.clone();
            move |cx| viewer.invoke_named(cx, "image.zoom_out")
        });
        let zoom_in = control(app, "+", {
            let viewer = viewer.clone();
            move |cx| viewer.invoke_named(cx, "image.zoom_in")
        });
        let reset = control(app, "Fit", {
            let viewer = viewer.clone();
            move |cx| viewer.invoke_named(cx, "image.fit")
        });
        let close = control(app, "Close", {
            let close = viewer.close.clone();
            move |cx| close(cx)
        });
        viewer.buttons = vec![
            zoom_out.clone(),
            zoom_in.clone(),
            reset.clone(),
            close.clone(),
        ];
        viewer.controls = vec![
            viewer.canvas.as_any(),
            zoom_out.as_any(),
            zoom_in.as_any(),
            reset.as_any(),
            close.as_any(),
        ];
        let header = View::new(app)
            .row()
            .gap(1)
            .height(1)
            .shrink(0.0)
            .child(&viewer.caption)
            .child(&viewer.zoom_label)
            .child(&zoom_out)
            .child(&zoom_in)
            .child(&reset)
            .child(&close);
        viewer
            .root
            .add(&header)
            .add(&viewer.status)
            .add(&viewer.canvas)
            .add(&viewer.hint);
        viewer.resize(app);
        viewer.canvas.on_mouse({
            let viewer = viewer.clone();
            move |cx, event| {
                if viewer.mouse(cx, event) {
                    cx.prevent_default();
                    cx.stop_propagation();
                }
            }
        });
        viewer
    }

    pub fn set_origin_guard(&self, guard: impl Fn(&Invocation) -> Result<(), String> + 'static) {
        *self.origin_guard.borrow_mut() = Rc::new(guard);
    }

    pub fn binding_identity(&self) -> String {
        format!("image.generation:{}:{}", self.root.id(), self.generation.get())
    }

    pub fn set_caption(&self, caption: &str) {
        self.caption.set_text(caption.replace(['\n', '\r', '\t'], " "));
    }

    pub fn set_status(&self, status: &str) {
        self.status.set_text(status).visible(!status.is_empty());
    }

    /// Drop both original bytes and native decoded pixels before opening another attachment.
    pub fn reset(&self, app: &App) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.bindings.cancel_pending();
        self.canvas.clear().scroll_to(0.0, 0.0);
        *self.state.borrow_mut() = State::default();
        self.set_status("");
        self.resize(app);
    }

    /// Encoded dimensions take precedence over event metadata, including after orientation.
    pub fn set_image(
        &self,
        app: &App,
        bytes: Arc<Vec<u8>>,
        _width: u32,
        _height: u32,
    ) -> std::result::Result<(), String> {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.bindings.cancel_pending();
        let pixels = ImageReader::new(Cursor::new(bytes.as_slice()))
            .with_guessed_format()
            .map_err(|_| "Could not read this image.".to_owned())?
            .into_dimensions()
            .map_err(|_| "Could not read this image.".to_owned())?;
        let available = self.available(app);
        let dimensions = fit(pixels, available, 0);
        let widget = media::full_picture(app, &bytes, dimensions.0, dimensions.1)?;
        widget.on_resize({
            let viewer = self.clone();
            move |_, _| {
                let target = viewer.state.borrow_mut().zoom_scroll.take();
                if let Some((x, y)) = target {
                    // Apply after the new content bounds exist; before layout, ScrollBox treats
                    // targets beyond the old bounds as a request to follow the new far edge.
                    viewer.canvas.scroll_to(x, y);
                }
            }
        });
        self.canvas.clear().scroll_to(0.0, 0.0);
        self.canvas.add(&widget);
        *self.state.borrow_mut() = State {
            picture: Some(Picture { widget, _bytes: bytes, pixels }),
            level: 0,
            drag: None,
            zoom_scroll: None,
        };
        self.set_status("");
        self.resize(app);
        Ok(())
    }

    fn available(&self, app: &App) -> (u16, u16) {
        // Outer margin, border, padding, one-line toolbar/footer, and their two gaps.
        (
            app.size().0.saturating_sub(6).max(1),
            app.size()
                .1
                .saturating_sub(if self.status.is_visible() { 12 } else { 10 })
                .max(1),
        )
    }

    pub fn resize(&self, app: &App) {
        self.refresh_key_hint(app);
        let theme = app.theme();
        self.root.border_color(theme.border).bg(components::surface(&theme));
        self.caption.fg(theme.foreground);
        self.zoom_label.fg(theme.muted);
        self.status.fg(theme.muted);
        self.hint.fg(theme.muted);
        self.canvas.scrollbar_colors(theme.muted, theme.surface);
        for button in &self.buttons {
            components::restyle_action(app, button, ActionRole::Secondary);
        }
        let state = self.state.borrow();
        self.zoom_label.set_text(if state.level == 0 {
            "Fit".into()
        } else {
            format!("{}× fit", 1u8 << state.level)
        });
        if let Some(picture) = &state.picture {
            let (width, height) = fit(picture.pixels, self.available(app), state.level);
            picture.widget.width(width).height(height);
        }
    }

    fn zoom(&self, app: &App, increase: bool) {
        self.zoom_at(app, increase, None);
    }

    fn zoom_at(&self, app: &App, increase: bool, pointer: Option<(u16, u16)>) {
        let mut state = self.state.borrow_mut();
        let Some(picture) = state.picture.as_ref() else {
            return;
        };
        let previous = picture.widget.rect();
        let next = if increase {
            state.level.saturating_add(1).min(3)
        } else {
            state.level.saturating_sub(1)
        };
        if next == state.level {
            return;
        }
        let dimensions = fit(picture.pixels, self.available(app), next);
        state.level = next;
        state.drag = None;
        drop(state);
        self.resize(app);
        let scroll = pointer
            .filter(|_| previous.width > 0.0 && previous.height > 0.0)
            .map(|(x, y)| {
                let canvas = self.canvas.rect();
                let axis = |pointer: f64,
                            old_origin: f64,
                            old_size: f32,
                            origin: f64,
                            size: f32,
                            next: u16| {
                    let fraction = ((pointer - old_origin) / f64::from(old_size)).clamp(0.0, 1.0);
                    let centered = ((f64::from(size) - f64::from(next)) / 2.0).max(0.0);
                    fraction * f64::from(next) + centered - (pointer - origin)
                };
                (
                    axis(
                        f64::from(x),
                        previous.screen_x,
                        previous.width,
                        canvas.screen_x,
                        canvas.width,
                        dimensions.0,
                    ),
                    axis(
                        f64::from(y),
                        previous.screen_y,
                        previous.height,
                        canvas.screen_y,
                        canvas.height,
                        dimensions.1,
                    ),
                )
            })
            .unwrap_or((0.0, 0.0));
        if pointer.is_some() {
            self.state.borrow_mut().zoom_scroll = Some(scroll);
        } else {
            self.state.borrow_mut().zoom_scroll = None;
            self.canvas.scroll_to(scroll.0, scroll.1);
        }
    }

    fn reset_zoom(&self, app: &App) {
        let mut state = self.state.borrow_mut();
        state.level = 0;
        state.drag = None;
        state.zoom_scroll = None;
        drop(state);
        self.resize(app);
        self.canvas.scroll_to(0.0, 0.0);
    }

    fn mouse(&self, app: &App, event: &MouseEvent) -> bool {
        match event.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                self.zoom_at(app, event.kind == MouseEventKind::ScrollUp, Some((event.x, event.y)));
            },
            MouseEventKind::Down(MouseButton::Left) => {
                let mut state = self.state.borrow_mut();
                if state.picture.is_none() {
                    return false;
                }
                state.drag = (state.level > 0).then(|| {
                    Drag {
                        pointer: (event.x, event.y),
                        scroll: self.canvas.scroll_position(),
                    }
                });
                drop(state);
                self.canvas.focus();
            },
            MouseEventKind::Drag(MouseButton::Left) => {
                let state = self.state.borrow();
                let Some(drag) = &state.drag else {
                    return false;
                };
                self.canvas.scroll_to(
                    drag.scroll.0 + f64::from(drag.pointer.0) - f64::from(event.x),
                    drag.scroll.1 + f64::from(drag.pointer.1) - f64::from(event.y),
                );
            },
            MouseEventKind::Up(MouseButton::Left) => {
                return self.state.borrow_mut().drag.take().is_some();
            },
            _ => return false,
        }
        true
    }

    fn interaction(&self, app: &App) -> Interaction {
        let identity = self.binding_identity();
        let mut facts = std::collections::BTreeSet::from([identity.clone()]);
        if self.canvas.is_focused() {
            facts.insert("image.canvas".into());
        }
        Interaction {
            path: vec!["app".into(), "dialog".into(), "image".into()],
            instance: app.focus_generation().rotate_left(32) ^
                app.focused()
                    .map_or(u64::from(self.canvas.id()), |control| u64::from(control.id())),
            app_instance: app.instance_id(),
            session: app.instance_id(),
            facts,
            target: Some(identity),
            ..Default::default()
        }
    }

    fn refresh_key_hint(&self, app: &App) {
        let hints = shortcut_hints(&self.interaction(app));
        let key = |action: &str| hints.get(action).cloned().unwrap_or_else(|| "unbound".into());
        self.hint.set_text(format!(
            "Wheel/{}/{} zoom · drag/{}/{}/{}/{} pan · {} fit · {} close",
            key("image.zoom_in"),
            key("image.zoom_out"),
            key("image.pan_left"),
            key("image.pan_right"),
            key("image.pan_up"),
            key("image.pan_down"),
            key("image.fit"),
            key("image.close")
        ));
    }

    fn invoke_named(&self, app: &App, action: &str) {
        let selection = self.bindings.invoke(action, Argument::None, self.interaction(app));
        self.perform_selection(app, selection);
    }

    /// The parent calls this before its generic dialog shortcuts and stops propagation on `true`.
    pub fn key(&self, app: &App, key: &KeyEvent) -> bool {
        self.refresh_key_hint(app);
        let selection = self.bindings.dispatch(key, self.interaction(app));
        self.perform_selection(app, selection)
    }

    fn perform_selection(&self, app: &App, selection: Selection<ImageAction>) -> bool {
        match selection {
            Selection::Action(ImageAction::ZoomIn) => self.zoom(app, true),
            Selection::Action(ImageAction::ZoomOut) => self.zoom(app, false),
            Selection::Action(ImageAction::Fit) => self.reset_zoom(app),
            Selection::Action(ImageAction::Left) => {
                self.canvas.perform(ScrollAction::Left);
            },
            Selection::Action(ImageAction::Right) => {
                self.canvas.perform(ScrollAction::Right);
            },
            Selection::Action(ImageAction::Up) => {
                self.canvas.perform(ScrollAction::Up);
            },
            Selection::Action(ImageAction::Down) => {
                self.canvas.perform(ScrollAction::Down);
            },
            Selection::Action(ImageAction::PageUp) => {
                self.canvas.scroll_by(0.0, -f64::from(self.canvas.rect().height));
            },
            Selection::Action(ImageAction::PageDown) => {
                self.canvas.scroll_by(0.0, f64::from(self.canvas.rect().height));
            },
            Selection::Action(ImageAction::Top) => {
                self.canvas.perform(ScrollAction::Top);
            },
            Selection::Action(ImageAction::Bottom) => {
                self.canvas.perform(ScrollAction::Bottom);
            },
            Selection::Action(ImageAction::Close) => {
                let close = self.close.clone();
                app.defer(move |cx| close(cx));
            },
            Selection::Unavailable(reason) => self.set_status(&reason),
            Selection::NoMatch => return false,
            _ => {},
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use opentui::native::ImageProtocol;
    use opentui::testing::TestApp;

    use super::*;

    fn bytes() -> Arc<Vec<u8>> {
        let image = RgbaImage::from_fn(256, 128, |x, _| {
            if x < 128 {
                Rgba([240, 20, 20, 255])
            } else {
                Rgba([20, 20, 240, 255])
            }
        });
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        Arc::new(bytes.into_inner())
    }

    fn setup() -> (TestApp, ImageViewer, Rc<Cell<u32>>) {
        let app = TestApp::new(80, 30);
        let closes = Rc::new(Cell::new(0));
        let observed = closes.clone();
        let viewer = ImageViewer::new(&app, move |_| observed.set(observed.get() + 1));
        app.root().add(&viewer.root);
        viewer.root.visible(true);
        viewer.set_image(&app, bytes(), 0, 0).unwrap();
        viewer
            .state
            .borrow()
            .picture
            .as_ref()
            .unwrap()
            .widget
            .protocol(ImageProtocol::Blocks);
        let keys = viewer.clone();
        app.on_key_capture(move |cx, key| {
            if keys.key(cx, key) {
                cx.prevent_default();
                cx.stop_propagation();
            }
        });
        viewer.canvas.focus();
        app.render();
        (app, viewer, closes)
    }

    #[test]
    fn zoom_keys_change_native_picture_dimensions_and_zero_returns_to_fit() {
        let (app, viewer, _) = setup();
        let original = viewer.state.borrow().picture.as_ref().unwrap().widget.rect();
        app.press("=");
        app.render();
        let zoomed = viewer.state.borrow().picture.as_ref().unwrap().widget.rect();
        assert_eq!(zoomed.width, original.width * 2.0);
        assert_eq!(zoomed.height, original.height * 2.0);
        for _ in 0..8 {
            app.press("=");
        }
        assert_eq!(viewer.state.borrow().level, 3);
        app.press("-");
        assert_eq!(viewer.state.borrow().level, 2);
        app.press("0");
        app.render();
        assert_eq!(viewer.state.borrow().level, 0);
        assert_eq!(viewer.canvas.scroll_position(), (0.0, 0.0));
        let fitted = viewer.state.borrow().picture.as_ref().unwrap().widget.rect();
        assert!(fitted.width <= viewer.canvas.rect().width);
        assert!(fitted.height <= viewer.canvas.rect().height);
    }

    #[test]
    fn wheel_zooms_around_the_pointer_and_at_the_limit_keeps_the_pan_position() {
        let (app, viewer, _) = setup();
        let picture = viewer.state.borrow().picture.as_ref().unwrap().widget.clone();
        let before = picture.rect();
        let (x, y) = (
            before.screen_x + f64::from(before.width) * 0.6,
            before.screen_y + f64::from(before.height) * 0.6,
        );
        let (x, y) = (x as u16, y as u16);
        let fraction = (
            (f64::from(x) - before.screen_x) / f64::from(before.width),
            (f64::from(y) - before.screen_y) / f64::from(before.height),
        );
        app.scroll(x, y, false);
        app.render();
        let after = picture.rect();
        assert_eq!(viewer.state.borrow().level, 1);
        assert_eq!(after.width, before.width * 2.0);
        assert!(
            (fraction.0 * f64::from(after.width) - (f64::from(x) - after.screen_x)).abs() <= 2.0
        );
        assert!(
            (fraction.1 * f64::from(after.height) - (f64::from(y) - after.screen_y)).abs() <= 2.0
        );
        for _ in 0..2 {
            app.scroll(x, y, false);
            app.render();
        }
        assert_eq!(viewer.state.borrow().level, 3);
        let pan = viewer.canvas.scroll_position();
        app.scroll(x, y, false);
        app.render();
        assert_eq!(viewer.canvas.scroll_position(), pan);
        for _ in 0..3 {
            app.scroll(x, y, true);
            app.render();
        }
        assert_eq!(viewer.state.borrow().level, 0);
        assert_eq!(picture.rect().width, before.width);
        assert_eq!(viewer.canvas.scroll_position(), (0.0, 0.0));
    }

    #[test]
    fn dragging_moves_both_axes_and_keeps_capture_until_release_outside_the_canvas() {
        let (app, viewer, closes) = setup();
        app.press("+");
        app.render();
        let rect = viewer.canvas.rect();
        let from = (rect.screen_x as u16 + 20, rect.screen_y as u16 + 8);
        let to = (from.0 - 7, from.1 - 4);
        app.mouse(MouseEventKind::Down(MouseButton::Left), from.0, from.1);
        app.mouse(MouseEventKind::Drag(MouseButton::Left), to.0, to.1);
        app.render();
        assert_eq!(viewer.canvas.scroll_position(), (7.0, 4.0));
        assert!(viewer.canvas.is_focused());
        app.mouse(MouseEventKind::Up(MouseButton::Left), 0, 0);
        assert!(viewer.state.borrow().drag.is_none());
        let pan = viewer.canvas.scroll_position();
        app.mouse(MouseEventKind::Drag(MouseButton::Left), to.0 - 3, to.1 - 2);
        app.render();
        assert_eq!(viewer.canvas.scroll_position(), pan);
        assert_eq!(closes.get(), 0);
        app.press("0");
        app.render();
        app.drag(from, to);
        app.render();
        assert_eq!(viewer.canvas.scroll_position(), (0.0, 0.0), "fit has no overflow to pan");
    }

    #[test]
    fn loading_and_resetting_the_viewer_ignore_mouse_gestures_without_a_picture() {
        let (app, viewer, _) = setup();
        app.press("+");
        app.render();
        let rect = viewer.canvas.rect();
        let (x, y) = (rect.screen_x as u16 + 10, rect.screen_y as u16 + 5);
        app.mouse(MouseEventKind::Down(MouseButton::Left), x, y);
        assert!(viewer.state.borrow().drag.is_some());
        viewer.reset(&app);
        app.render();
        app.scroll(x, y, false);
        app.drag((x, y), (x - 3, y - 2));
        assert!(viewer.state.borrow().drag.is_none());
        assert_eq!(viewer.state.borrow().level, 0);
        assert_eq!(viewer.canvas.scroll_position(), (0.0, 0.0));
    }

    #[test]
    fn horizontal_pan_changes_visible_pixels_and_image_stays_clipped_to_canvas() {
        let (app, viewer, _) = setup();
        app.press("=");
        let before = app.render();
        for _ in 0..8 {
            app.press("right");
        }
        let after = app.render();
        assert!(viewer.canvas.scroll_position().0 > 0.0);
        let red = |frame: &opentui::native::Capture| {
            frame
                .cells
                .iter()
                .filter(|cell| cell.fg.r > 200 && cell.fg.g < 70 && cell.fg.b < 70)
                .count()
        };
        let blue = |frame: &opentui::native::Capture| {
            frame
                .cells
                .iter()
                .filter(|cell| cell.fg.b > 200 && cell.fg.g < 70 && cell.fg.r < 70)
                .count()
        };
        assert!(red(&before) > red(&after));
        assert!(blue(&after) > blue(&before));
        let canvas = viewer.canvas.rect();
        for y in 0..after.height {
            for x in 0..after.width {
                let cell = after.cell(x, y).unwrap();
                if cell.fg.r > 200 && cell.fg.g < 70 && cell.fg.b < 70 {
                    assert!(
                        f64::from(x) >= canvas.screen_x &&
                            f64::from(x) < canvas.screen_x + f64::from(canvas.width)
                    );
                    assert!(
                        f64::from(y) >= canvas.screen_y &&
                            f64::from(y) < canvas.screen_y + f64::from(canvas.height)
                    );
                }
            }
        }
    }

    #[test]
    fn resize_refits_using_actual_pixels_and_preserves_the_zoom_level() {
        let (app, viewer, _) = setup();
        app.press("=");
        app.render();
        let old = viewer.state.borrow().picture.as_ref().unwrap().widget.rect();
        app.resize(110, 40);
        viewer.resize(&app);
        app.render();
        let new = viewer.state.borrow().picture.as_ref().unwrap().widget.rect();
        assert_eq!(viewer.state.borrow().level, 1);
        assert!(new.width > old.width);
        assert!(new.height > old.height);
        assert_eq!(viewer.state.borrow().picture.as_ref().unwrap().pixels, (256, 128));
        app.press("0");
        app.render();
        assert_eq!(viewer.canvas.scroll_position(), (0.0, 0.0));
    }

    #[test]
    fn native_close_control_and_escape_invoke_the_callback_once_and_clear_drops_image() {
        let (app, viewer, closes) = setup();
        viewer.controls.last().unwrap().focus();
        app.press("enter");
        assert_eq!(closes.get(), 1);
        app.press("escape");
        assert_eq!(closes.get(), 2);
        viewer.reset(&app);
        assert!(viewer.state.borrow().picture.is_none());
        assert!(viewer.canvas.children().is_empty());
        viewer.set_status("Loading original image…");
        assert!(app.render().text().contains("Loading original image…"));
    }

    #[test]
    fn fit_geometry_handles_tall_wide_and_tiny_windows_without_overflow() {
        for pixels in [(8000, 1), (1, 8000), (4000, 3000)] {
            let (width, height) = fit(pixels, (1, 1), 0);
            assert_eq!((width, height), (1, 1));
            let (width, height) = fit(pixels, (80, 20), 0);
            assert!(width <= 80 && height <= 20);
        }
    }
    #[test]
    fn remapping_pan_removes_the_native_default_and_modified_zoom_is_exact() {
        use crate::frontend::keyboard::{Removal, Rule};
        let (app, viewer, _) = setup();
        app.press("=");
        app.render();
        let level = viewer.state.borrow().level;
        app.press("ctrl+=");
        assert_eq!(viewer.state.borrow().level, level);
        let origin = Interaction { path: vec!["image".into()], ..Default::default() };
        let mut rules = viewer.bindings.effective(&origin);
        let mut remap = Rule::new("image", "alt+right", "image.pan_right");
        remap.provider = 1;
        rules.push(remap);
        viewer
            .bindings
            .replace(rules, vec![Removal {
                context: "image".into(),
                provider: 1,
                action: "image.pan_right".into(),
                key: Some("right".into()),
            }])
            .unwrap();
        let before = viewer.canvas.scroll_position();
        app.press("right");
        assert_eq!(viewer.canvas.scroll_position(), before);
        assert_eq!(viewer.canvas.keymap().iter().count(), 0);
        app.press("alt+right");
        assert!(viewer.canvas.scroll_position().0 > before.0);
    }
    #[test]
    fn captured_image_origin_rejects_replacement_even_with_a_surviving_dialog() {
        let (app, viewer, _) = setup();
        let captured = viewer.interaction(&app);
        assert!(viewer.bindings.availability("image.close", captured.clone()).is_ok());
        viewer.reset(&app);
        assert!(viewer.bindings.availability("image.close", captured).is_err());
        viewer.set_image(&app, bytes(), 256, 128).unwrap();
        let mut root_origin = viewer.interaction(&app);
        root_origin.target = Some("dialog:7".into());
        viewer.set_origin_guard(|_| Err("The originating dialog has been replaced.".into()));
        assert!(viewer.bindings.availability("image.close", root_origin.clone()).is_err());
        viewer.set_origin_guard(|_| Ok(()));
        assert!(viewer.bindings.availability("image.close", root_origin.clone()).is_ok());
        viewer.set_image(&app, bytes(), 256, 128).unwrap();
        assert!(
            viewer.bindings.availability("image.close", root_origin).is_err(),
            "the local image generation is checked independently of the root dialog guard"
        );
        assert!(
            viewer
                .bindings
                .availability("image.zoom_in", viewer.interaction(&app))
                .is_ok()
        );
    }
}

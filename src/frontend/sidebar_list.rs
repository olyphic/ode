//! Native sidebar rows: text and tiny graphics share real layout and scroll clipping.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use opentui::prelude::*;

use super::super::keyboard::{Argument, Interaction};
use super::super::keyboard_surfaces::{
    BindingSpec,
    Selection,
    SurfaceBindings,
    select_action_name,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) struct SpaceOption {
    pub name: String,
    pub id: String,
    pub avatar_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::frontend) struct SidebarOption {
    pub key: String,
    pub label: String,
    pub depth: usize,
    pub space_child: bool,
    pub space: Option<SpaceOption>,
}

#[derive(Clone)]
struct Row {
    option: SidebarOption,
    view: View,
    label: Text,
    disclosure: Option<Text>,
    avatar: Option<(View, Text)>,
}

type ChoiceHandler = Rc<RefCell<dyn FnMut(&mut Cx<'_>, usize, &SidebarOption)>>;
type VisibleHandler = Rc<RefCell<dyn FnMut(&mut Cx<'_>)>>;

struct Inner {
    scroll: ScrollBox,
    rows: RefCell<Vec<Row>>,
    selected: Cell<usize>,
    selection_generation: Cell<u64>,
    options_generation: Cell<u64>,
    colors: Cell<(Color, Color)>,
    focused_colors: Cell<(Color, Color)>,
    selected_colors: Cell<(Color, Color)>,
    bindings: SurfaceBindings<SelectAction>,
    session: u64,
    change: RefCell<Vec<ChoiceHandler>>,
    choose: RefCell<Vec<ChoiceHandler>>,
    visible: RefCell<Vec<VisibleHandler>>,
    visible_signature: RefCell<Vec<(String, u32)>>,
    notify_pending: Cell<bool>,
    layout_notify_pending: Cell<bool>,
    layout_generation: Cell<u64>,
    reveal_pending: Cell<bool>,
    pressed: RefCell<Option<(String, u16, u16)>>,
}

#[derive(Clone)]
pub(in crate::frontend) struct SidebarList(Rc<Inner>);

impl Widget for SidebarList {
    fn element(&self) -> &opentui::widget::Element {
        self.0.scroll.element()
    }
}

impl SidebarList {
    pub fn new(app: &App) -> Self {
        let theme = app.theme();
        let scroll = ScrollBox::new(app)
            .focusable(true)
            .min_height(0)
            .content_gap(0)
            .content_padding(0)
            .axes(false, true)
            .scrollbars(false)
            .set_keymap(Keymap::new());
        let list = Self(Rc::new(Inner {
            scroll,
            rows: RefCell::new(Vec::new()),
            selected: Cell::new(0),
            selection_generation: Cell::new(0),
            options_generation: Cell::new(0),
            colors: Cell::new((theme.foreground, theme.background)),
            focused_colors: Cell::new((theme.foreground, theme.background)),
            selected_colors: Cell::new((theme.highlight_fg, theme.highlight_bg)),
            bindings: SurfaceBindings::new(
                Select::default_keymap()
                    .iter()
                    .filter(|(_, action)| *action != SelectAction::SelectCurrent)
                    .map(|(key, action)| {
                        BindingSpec::new(
                            "room_list",
                            select_action_name(action),
                            key.to_string(),
                            action,
                        )
                    }),
            ),
            session: app.instance_id(),
            change: RefCell::new(Vec::new()),
            choose: RefCell::new(Vec::new()),
            visible: RefCell::new(Vec::new()),
            visible_signature: RefCell::new(Vec::new()),
            notify_pending: Cell::new(false),
            layout_notify_pending: Cell::new(false),
            layout_generation: Cell::new(0),
            reveal_pending: Cell::new(false),
            pressed: RefCell::new(None),
        }));
        list.0.bindings.set_app_instance(app.instance_id());
        let weak = Rc::downgrade(&list.0);
        list.0.scroll.on_key(move |cx, key| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let list = SidebarList(inner);
            // Enter/Space belong to the app's folder/room activation adapter.
            let target =
                list.0.rows.borrow().get(list.selected()).map(|row| row.option.key.clone());
            let selection = list.0.bindings.dispatch_with_argument(key, Interaction {
                path: vec!["app".into(), "chat".into(), "room_list".into()],
                instance: cx.focus_generation().rotate_left(32) ^ u64::from(list.id()),
                session: list.0.session,
                app_instance: list.0.session,
                target,
                ..Default::default()
            });
            if selection.consumed() {
                if let Selection::Action((action, argument)) = selection {
                    list.perform_with_argument(cx, action, &argument);
                }
                cx.prevent_default();
                cx.stop_propagation();
            }
        });
        let weak = Rc::downgrade(&list.0);
        list.0.scroll.on_focus(move |_, _| {
            if let Some(inner) = weak.upgrade() {
                SidebarList(inner).paint();
            }
        });
        let weak = Rc::downgrade(&list.0);
        list.0.scroll.on_mouse(move |cx, mouse| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let list = SidebarList(inner);
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) if mouse.modifiers == Modifiers::NONE => {
                    if let Some(index) = list.hit(mouse.x, mouse.y) {
                        let key = list.0.rows.borrow()[index].option.key.clone();
                        list.set_selected(index);
                        *list.0.pressed.borrow_mut() = Some((key, mouse.x, mouse.y));
                        list.paint();
                        // Pointer folder disclosure does not take focus from the composer.
                        cx.prevent_default();
                        cx.stop_propagation();
                    }
                },
                MouseEventKind::Drag(MouseButton::Left) => {
                    list.0.pressed.borrow_mut().take();
                    cx.prevent_default();
                    cx.stop_propagation();
                },
                MouseEventKind::Up(MouseButton::Left) => {
                    let pressed = list.0.pressed.borrow_mut().take();
                    if let (Some((key, x, y)), Some(index)) = (pressed, list.hit(mouse.x, mouse.y))
                        && mouse.modifiers == Modifiers::NONE
                        && x == mouse.x
                        && y == mouse.y
                        && cx.selected_text().is_none()
                        && list.0.rows.borrow()[index].option.key == key
                    {
                        list.set_selected(index);
                        list.paint();
                        list.emit(cx, true);
                    }
                    cx.prevent_default();
                    cx.stop_propagation();
                },
                _ => {},
            }
        });
        let weak = Rc::downgrade(&list.0);
        list.0.scroll.on_scroll(move |cx, _| {
            if let Some(inner) = weak.upgrade() {
                SidebarList(inner).request_visible(cx);
            }
        });
        let weak = Rc::downgrade(&list.0);
        list.0.scroll.on_resize(move |cx, _| {
            if let Some(inner) = weak.upgrade() {
                let list = SidebarList(inner);
                list.reveal();
                list.request_visible(cx);
            }
        });
        list
    }

    fn row(&self, app: &App, option: SidebarOption) -> Row {
        let view = View::new(app)
            .row()
            .height(1)
            .min_height(1)
            .max_height(1)
            .shrink(0.0)
            .min_width(0)
            .mouse_pointer(MousePointer::POINTER);
        let indent = option.depth.saturating_mul(2) + usize::from(option.space_child) * 3;
        if indent > 0 {
            view.add(
                &Text::new(app, " ")
                    .width(indent.min(u16::MAX as usize) as u16)
                    .height(1)
                    .shrink(0.0),
            );
        }
        let label = Text::new(app, "").height(1).min_width(0).grow(1.0).selectable(false);
        let (disclosure, avatar) = if let Some(space) = &option.space {
            let disclosure = Text::new(app, option.label.chars().take(2).collect::<String>())
                .width(2)
                .height(1)
                .shrink(0.0)
                .selectable(false);
            let fallback =
                Text::new(app, super::read_receipts_ui::space_initials(&space.name, &space.id))
                    .width(2)
                    .height(1)
                    .selectable(false);
            let slot = View::new(app).width(2).height(1).shrink(0.0).child(&fallback);
            label.set_text(format!(" {}", option.label.chars().skip(2).collect::<String>()));
            view.add(&disclosure).add(&slot).add(&label);
            (Some(disclosure), Some((slot, fallback)))
        } else {
            label.set_text(&option.label);
            view.add(&label);
            (None, None)
        };
        let weak = Rc::downgrade(&self.0);
        view.on_resize(move |cx, _| {
            if let Some(inner) = weak.upgrade() {
                let list = SidebarList(inner);
                list.reveal();
                list.request_visible(cx);
            }
        });
        Row { option, view, label, disclosure, avatar }
    }

    pub fn options(&self, app: &App, options: Vec<SidebarOption>) -> Self {
        let old = self.0.rows.take();
        let old_index = self.selected();
        let (scroll_x, _) = self.scroll_position();
        let viewport = self.rect();
        let selected_offset =
            old.get(old_index).map(|row| row.view.rect().screen_y - viewport.screen_y);
        let selected_visible = old.get(old_index).is_some_and(|row| {
            let rect = row.view.rect();
            rect.screen_y >= viewport.screen_y &&
                rect.screen_y < viewport.screen_y + f64::from(viewport.height)
        });
        let generation = self.0.options_generation.get().wrapping_add(1);
        self.0.options_generation.set(generation);
        let selected_key = old.get(self.selected()).map(|row| row.option.key.clone());
        let mut existing: HashMap<_, _> =
            old.into_iter().map(|row| (row.option.key.clone(), row)).collect();
        let rows: Vec<_> =
            options
                .into_iter()
                .map(|option| {
                    if let Some(mut row) = existing.remove(&option.key).filter(|row| {
                        row.option.space.is_some() == option.space.is_some() &&
                            row.option.depth == option.depth &&
                            row.option.space_child == option.space_child
                    }) {
                        if let Some(space) = &option.space {
                            row.label.set_text(format!(
                                " {}",
                                option.label.chars().skip(2).collect::<String>()
                            ));
                            row.disclosure
                                .as_ref()
                                .unwrap()
                                .set_text(option.label.chars().take(2).collect::<String>());
                            if row.option.space != option.space {
                                let (slot, fallback) = row.avatar.as_ref().unwrap();
                                fallback.set_text(super::read_receipts_ui::space_initials(
                                    &space.name,
                                    &space.id,
                                ));
                                if row
                                    .option
                                    .space
                                    .as_ref()
                                    .and_then(|space| space.avatar_url.as_ref()) !=
                                    space.avatar_url.as_ref()
                                {
                                    slot.clear().add(fallback);
                                }
                            }
                        } else {
                            row.label.set_text(&option.label);
                        }
                        row.option = option;
                        row
                    } else {
                        self.row(app, option)
                    }
                })
                .collect();
        let preserved_index = selected_key
            .as_ref()
            .and_then(|key| rows.iter().position(|row| &row.option.key == key));
        let selected = preserved_index.unwrap_or(self.selected().min(rows.len().saturating_sub(1)));
        self.set_selected(selected);
        self.0.scroll.clear();
        for row in &rows {
            self.0.scroll.add(&row.view);
        }
        *self.0.rows.borrow_mut() = rows;
        if selected_visible && preserved_index.is_some() {
            let offset = selected_offset.unwrap();
            let anchor = self.0.rows.borrow()[selected].view.downgrade();
            let weak = Rc::downgrade(&self.0);
            let once = Cell::new(true);
            self.0.scroll.content_view().on_resize(move |_, _| {
                if !once.replace(false) {
                    return;
                }
                if let Some(inner) = weak.upgrade() &&
                    inner.options_generation.get() == generation
                {
                    let list = SidebarList(inner);
                    if list
                        .0
                        .rows
                        .borrow()
                        .get(list.selected())
                        .is_some_and(|row| Some(&row.option.key) == selected_key.as_ref())
                    {
                        // Content height changes can move a bottom-aligned viewport
                        // even when this row's index and size stay unchanged.
                        if let Some(anchor) = anchor.upgrade() {
                            list.scroll_to(scroll_x, f64::from(anchor.rect().top) - offset);
                        }
                    }
                }
            });
        }
        self.paint();
        self.request_visible(app);
        self.clone()
    }

    fn paint(&self) {
        let (fg, bg) = if self.is_focused() {
            self.0.focused_colors.get()
        } else {
            self.0.colors.get()
        };
        self.0.scroll.content_view().bg(bg);
        for (index, row) in self.0.rows.borrow().iter().enumerate() {
            let (fg, bg) = if index == self.selected() {
                self.0.selected_colors.get()
            } else {
                (fg, bg)
            };
            row.view.bg(bg);
            row.label.fg(fg);
            if let Some(disclosure) = &row.disclosure {
                disclosure.fg(fg);
            }
            if let Some((_, fallback)) = &row.avatar {
                fallback.fg(fg);
            }
        }
    }

    fn hit(&self, x: u16, y: u16) -> Option<usize> {
        let viewport = self.rect();
        if !self.is_shown() ||
            f64::from(x) < viewport.screen_x ||
            f64::from(x) >= viewport.screen_x + f64::from(viewport.width) ||
            f64::from(y) < viewport.screen_y ||
            f64::from(y) >= viewport.screen_y + f64::from(viewport.height)
        {
            return None;
        }
        self.0.rows.borrow().iter().position(|row| {
            let rect = row.view.rect();
            f64::from(y) >= rect.screen_y && f64::from(y) < rect.screen_y + f64::from(rect.height)
        })
    }

    fn emit(&self, cx: &mut Cx<'_>, choose: bool) {
        let index = self.selected();
        let option = self.0.rows.borrow().get(index).map(|row| row.option.clone());
        if let Some(option) = option {
            let handlers = if choose {
                self.0.choose.borrow().clone()
            } else {
                self.0.change.borrow().clone()
            };
            for handler in handlers {
                (handler.borrow_mut())(cx, index, &option);
            }
        }
    }

    pub fn perform(&self, cx: &mut Cx<'_>, action: SelectAction) -> Self {
        self.perform_with_argument(cx, action, &Argument::None)
    }

    fn perform_with_argument(
        &self,
        cx: &mut Cx<'_>,
        action: SelectAction,
        argument: &Argument,
    ) -> Self {
        let amount = match argument {
            Argument::Integer(amount) if (1..=10_000).contains(amount) => *amount as usize,
            _ => 1,
        };
        let count = self.option_count();
        if count == 0 {
            return self.clone();
        }
        if action == SelectAction::SelectCurrent {
            self.emit(cx, true);
            return self.clone();
        }
        let old = self.selected();
        let page = self.rect().height.max(1.0) as usize;
        let next = match action {
            SelectAction::MoveUp => old.saturating_sub(amount),
            SelectAction::MoveDown => old.saturating_add(amount),
            SelectAction::MoveUpFast => old.saturating_sub(5),
            SelectAction::MoveDownFast => old.saturating_add(5),
            SelectAction::PageUp => old.saturating_sub(page),
            SelectAction::PageDown => old.saturating_add(page),
            SelectAction::First => 0,
            SelectAction::Last => count - 1,
            SelectAction::SelectCurrent => unreachable!(),
        }
        .min(count - 1);
        self.select(next);
        if next != old {
            self.emit(cx, false);
        }
        self.clone()
    }

    pub(super) fn scroll_position(&self) -> (f64, f64) {
        self.0.scroll.scroll_position()
    }
    pub(super) fn scroll_to(&self, x: f64, y: f64) {
        self.0.scroll.scroll_to(x, y);
    }
    pub(super) fn restore_scroll(&self, x: f64, y: f64, valid: impl Fn() -> bool + 'static) {
        self.scroll_to(x, y);
        let list = self.clone();
        let once = Cell::new(true);
        self.0.scroll.content_view().on_resize(move |_, _| {
            if once.replace(false) && valid() {
                list.scroll_to(x, y);
            }
        });
    }

    fn set_selected(&self, index: usize) -> bool {
        let changed = self.0.selected.replace(index) != index;
        if changed {
            self.0
                .selection_generation
                .set(self.0.selection_generation.get().wrapping_add(1));
        }
        changed
    }

    pub(super) fn interaction_target(&self) -> String {
        let key = self
            .0
            .rows
            .borrow()
            .get(self.selected())
            .map(|row| row.option.key.clone())
            .unwrap_or_default();
        format!("{}:{}:{}", self.0.options_generation.get(), self.0.selection_generation.get(), key)
    }

    pub fn selected(&self) -> usize {
        self.0.selected.get()
    }
    pub fn option_count(&self) -> usize {
        self.0.rows.borrow().len()
    }
    pub fn select(&self, index: usize) -> Self {
        let next = index.min(self.option_count().saturating_sub(1));
        if self.set_selected(next) {
            self.0.reveal_pending.set(true);
        }
        self.paint();
        self.reveal();
        self.clone()
    }
    fn reveal(&self) {
        if !self.0.reveal_pending.get() {
            return;
        }
        let height = f64::from(self.rect().height);
        if height < 1.0 {
            return;
        }
        let selected = self.selected() as f64;
        let current = self.0.scroll.scroll_position().1;
        let next = if selected < current {
            selected
        } else if selected + 1.0 > current + height {
            selected + 1.0 - height
        } else {
            current
        };
        self.0.scroll.scroll_to(0.0, next);
        if (self.0.scroll.scroll_position().1 - next).abs() < 0.5 {
            self.0.reveal_pending.set(false);
        }
    }
    pub(super) fn effective_bindings(
        &self,
        origin: &Interaction,
    ) -> Vec<super::super::keyboard::Rule> {
        self.0.bindings.effective(origin)
    }

    pub fn colors(&self, fg: Color, bg: Color) -> Self {
        self.0.colors.set((fg, bg));
        self.paint();
        self.clone()
    }
    pub fn focused_colors(&self, fg: Color, bg: Color) -> Self {
        self.0.focused_colors.set((fg, bg));
        self.paint();
        self.clone()
    }
    pub fn selected_colors(&self, fg: Color, bg: Color) -> Self {
        self.0.selected_colors.set((fg, bg));
        self.paint();
        self.clone()
    }
    pub fn show_indicator(&self, _: bool) -> Self {
        self.clone()
    }
    pub fn on_change(
        &self,
        handler: impl FnMut(&mut Cx<'_>, usize, &SidebarOption) + 'static,
    ) -> Self {
        self.0.change.borrow_mut().push(Rc::new(RefCell::new(handler)));
        self.clone()
    }
    pub fn on_select(
        &self,
        handler: impl FnMut(&mut Cx<'_>, usize, &SidebarOption) + 'static,
    ) -> Self {
        self.0.choose.borrow_mut().push(Rc::new(RefCell::new(handler)));
        self.clone()
    }
    pub fn on_visible_change(&self, handler: impl FnMut(&mut Cx<'_>) + 'static) -> Self {
        self.0.visible.borrow_mut().push(Rc::new(RefCell::new(handler)));
        self.clone()
    }

    pub fn visible_avatars(&self) -> Vec<(String, View, Text)> {
        if !self.is_shown() {
            return Vec::new();
        }
        let viewport = self.rect();
        self.0
            .rows
            .borrow()
            .iter()
            .filter_map(|row| {
                let space = row.option.space.as_ref()?;
                let uri = space.avatar_url.as_ref()?;
                let (slot, fallback) = row.avatar.as_ref()?;
                let rect = slot.rect();
                (rect.width > 0.0 &&
                    rect.height > 0.0 &&
                    rect.screen_y >= viewport.screen_y &&
                    rect.screen_y + f64::from(rect.height) <=
                        viewport.screen_y + f64::from(viewport.height) &&
                    rect.screen_x >= viewport.screen_x &&
                    rect.screen_x + f64::from(rect.width) <=
                        viewport.screen_x + f64::from(viewport.width))
                .then(|| (uri.clone(), slot.clone(), fallback.clone()))
            })
            .collect()
    }

    fn request_visible(&self, app: &App) {
        self.notify_visible(app);
        self.0
            .layout_generation
            .set(self.0.layout_generation.get().wrapping_add(1));
        if self.0.layout_notify_pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        let mut observed = None;
        // Row motion does not emit on_resize. Wait for one complete, unchanged layout generation
        // before checking positions again; this bounded frame task also covers collapse/filter.
        app.animate(move |cx, _| {
            let Some(inner) = weak.upgrade() else {
                return false;
            };
            let list = SidebarList(inner);
            let generation = list.0.layout_generation.get();
            if observed != Some(generation) {
                observed = Some(generation);
                return true;
            }
            list.0.layout_notify_pending.set(false);
            list.notify_visible(cx);
            false
        });
    }

    pub fn notify_visible(&self, app: &App) {
        if self.0.notify_pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        app.defer(move |cx| {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let list = SidebarList(inner);
            list.0.notify_pending.set(false);
            let signature = list
                .visible_avatars()
                .iter()
                .map(|(uri, slot, _)| (uri.clone(), slot.id()))
                .collect::<Vec<_>>();
            if *list.0.visible_signature.borrow() != signature {
                *list.0.visible_signature.borrow_mut() = signature;
                for handler in list.0.visible.borrow().clone() {
                    (handler.borrow_mut())(cx);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use opentui::testing::TestApp;

    use super::*;

    fn option(index: usize, space: bool) -> SidebarOption {
        SidebarOption {
            key: format!("path/{index}"),
            label: if space {
                format!("− Space {index}")
            } else {
                format!("Room {index}")
            },
            depth: 1,
            space_child: false,
            space: space.then(|| {
                SpaceOption {
                    name: format!("Space {index}"),
                    id: format!("!space{index}:example.org"),
                    avatar_url: Some(format!("mxc://example.org/{index}")),
                }
            }),
        }
    }

    fn fixture() -> (TestApp, SidebarList) {
        let app = TestApp::new(30, 10);
        let list = SidebarList::new(&app).width(24).height(6);
        app.root().add(&list);
        list.options(&app, (0..20).map(|i| option(i, true)).collect());
        app.render();
        (app, list)
    }

    #[test]
    fn native_rows_only_expose_visible_unclipped_space_avatar_slots() {
        let (app, list) = fixture();
        let first = list.visible_avatars();
        assert_eq!(first.len(), 6);
        assert_eq!(first[0].0, "mxc://example.org/0");
        for (_, slot, _) in &first {
            assert_eq!(slot.rect().width, 2.0);
            assert_eq!(slot.rect().height, 1.0);
        }
        list.0.scroll.scroll_to(0.0, 9.0);
        app.render();
        let next = list.visible_avatars();
        assert_eq!(next[0].0, "mxc://example.org/9");
        assert!(next.iter().all(|(uri, _, _)| !first.iter().any(|(old, _, _)| old == uri)));
        list.visible(false);
        assert!(list.visible_avatars().is_empty());
    }

    #[test]
    fn keyboard_selection_reveals_rows_while_programmatic_selection_stays_silent() {
        let (app, list) = fixture();
        let changes = Rc::new(Cell::new(0));
        let count = changes.clone();
        list.on_change(move |_, _, _| count.set(count.get() + 1));
        list.select(18);
        app.render();
        assert_eq!(changes.get(), 0);
        assert!(
            list.visible_avatars()
                .iter()
                .any(|(uri, _, _)| uri == "mxc://example.org/18")
        );
        list.focus();
        app.press("home");
        assert_eq!(list.selected(), 0);
        app.press("pagedown");
        assert_eq!(list.selected(), 6);
        app.press("j");
        assert_eq!(list.selected(), 7);
        app.press("k");
        assert_eq!(list.selected(), 6);
        app.press("end");
        assert_eq!(list.selected(), 19);
        assert_eq!(changes.get(), 5);
        assert!(list.is_focused());
    }

    #[test]
    fn pointer_commit_is_once_on_release_without_focus_theft_or_cross_row_activation() {
        let (app, list) = fixture();
        let input = Input::new(&app).height(1);
        app.root().add(&input);
        input.focus();
        app.type_text("Unsent draft");
        let chosen = Rc::new(RefCell::new(Vec::new()));
        let result = chosen.clone();
        list.on_select(move |_, _, row| result.borrow_mut().push(row.key.clone()));
        let row = list.0.rows.borrow()[2].view.rect();
        let point = (row.screen_x as u16 + 4, row.screen_y as u16);
        app.render();
        app.mouse(MouseEventKind::Down(MouseButton::Left), point.0, point.1);
        assert!(chosen.borrow().is_empty());
        assert!(input.is_focused());
        app.mouse(MouseEventKind::Up(MouseButton::Left), point.0, point.1);
        assert_eq!(*chosen.borrow(), ["path/2"]);
        assert!(input.is_focused());
        app.mouse(MouseEventKind::Down(MouseButton::Left), point.0, point.1);
        app.mouse(MouseEventKind::Up(MouseButton::Left), point.0, point.1 + 1);
        assert_eq!(chosen.borrow().len(), 1);
        assert_eq!(input.value(), "Unsent draft");
    }

    #[test]
    fn stable_paths_reuse_rows_and_avatar_slots_during_rename_and_unread_updates() {
        let (app, list) = fixture();
        let old = list.visible_avatars()[1].1.id();
        let mut options = (0..20).map(|i| option(i, true)).collect::<Vec<_>>();
        options[1].label = "− Renamed space  4".into();
        options[1].space.as_mut().unwrap().name = "Renamed space".into();
        let child = Text::new(&app, "P");
        list.visible_avatars()[1].1.clear().add(&child);
        list.options(&app, options);
        app.render();
        assert_eq!(list.visible_avatars()[1].1.id(), old);
        assert_eq!(
            list.visible_avatars()[1].1.children()[0].id(),
            child.id(),
            "renaming a Space preserves its existing picture"
        );
        assert!(app.render().text().contains("Renamed space"));
    }

    #[test]
    fn child_room_text_aligns_with_the_parent_space_name_without_avatars_on_rooms() {
        let app = TestApp::new(28, 8);
        let list = SidebarList::new(&app).width(26).height(6);
        app.root().add(&list);
        let mut child = option(1, false);
        child.depth = 2;
        child.space_child = true;
        list.options(&app, vec![option(0, true), child]);
        let frame = app.render();
        let rows = list.0.rows.borrow();
        assert_eq!(rows[0].label.rect().screen_x + 1.0, rows[1].label.rect().screen_x);
        assert_eq!(list.visible_avatars().len(), 1);
        assert!(!frame.text().contains('▶'));
    }
    #[test]
    fn collapsing_rows_notifies_newly_visible_avatars_even_when_slot_sizes_do_not_change() {
        let (app, list) = fixture();
        let observed = Rc::new(RefCell::new(Vec::new()));
        let captured = observed.clone();
        let current = list.clone();
        list.on_visible_change(move |_| {
            *captured.borrow_mut() =
                current.visible_avatars().into_iter().map(|(uri, _, _)| uri).collect()
        });
        for _ in 0..4 {
            app.render();
        }
        let original_slot = list.0.rows.borrow()[19].avatar.as_ref().unwrap().0.id();
        // Collapse a large intervening group. The final row moves from below the viewport to row2,
        // while its dimensions, URI, and native slot identity all remain unchanged.
        list.options(&app, vec![option(0, true), option(18, true), option(19, true)]);
        for _ in 0..4 {
            app.render();
        }
        assert_eq!(list.0.rows.borrow()[2].avatar.as_ref().unwrap().0.id(), original_slot);
        assert!(
            list.visible_avatars()
                .iter()
                .any(|(uri, _, _)| uri == "mxc://example.org/19")
        );
        assert!(
            observed.borrow().iter().any(|uri| uri == "mxc://example.org/19"),
            "newly visible Space slots must reach the avatar consumer after position-only layout changes"
        );
        assert!(
            !list.0.layout_notify_pending.get(),
            "reconciliation ends rather than polling every frame"
        );
    }
}

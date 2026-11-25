//! Public read-position presentation; opening this view never fetches or sends receipts.
use opentui::native::ImageProtocol;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::*;

fn initials(member: &MemberItem) -> String {
    let local = member.user_id.trim_start_matches('@').split(':').next().unwrap_or("?");
    label_initials(&member.display_name, local)
}

pub(super) fn space_initials(name: &str, id: &str) -> String {
    label_initials(name, id.trim_start_matches('!').split(':').next().unwrap_or("?"))
}

fn label_initials(name: &str, fallback: &str) -> String {
    let display = if name.chars().any(char::is_alphabetic) {
        name
    } else {
        fallback
    };
    let mut result = String::new();
    for word in display.split_whitespace().take(2) {
        let Some(first) = word.graphemes(true).find(|part| part.chars().any(char::is_alphanumeric))
        else {
            continue;
        };
        for grapheme in first.to_uppercase().graphemes(true) {
            let width = UnicodeWidthStr::width(grapheme);
            if width > 0 && UnicodeWidthStr::width(result.as_str()) + width <= 2 {
                result.push_str(grapheme);
            }
        }
    }
    if result.is_empty() {
        "?".into()
    } else {
        result
    }
}

const AVATAR_CACHE_LIMIT: usize = 128;
const AVATAR_AUTOMATIC_LIMIT: usize = 64;

#[derive(Clone)]
enum AvatarState {
    Loading,
    Ready(std::sync::Arc<Vec<u8>>),
    Failed,
}

struct AvatarSlot {
    uri: String,
    slot: View,
    picture: Option<ImageView>,
    sidebar: bool,
    preview_size: (u16, u16),
    fallback: Option<Text>,
}

#[derive(Default)]
pub(super) struct Avatars {
    entries: HashMap<String, AvatarState>,
    order: VecDeque<String>,
    automatic: HashSet<String>,
    slots: Vec<AvatarSlot>,
    sidebar_automatic: HashSet<String>,
    sidebar_slots: Vec<AvatarSlot>,
    badges: HashMap<message_interaction::Target, WeakWidget>,
    protocol: Option<ImageProtocol>,
    sidebar_protocol: Option<ImageProtocol>,
}

pub(super) fn avatar_protocol(app: &App) -> Option<ImageProtocol> {
    use opentui::native::{CapabilityFlags, Multiplexer};
    let caps = app.session().capabilities().ok()?;
    match caps.image_protocol {
        ImageProtocol::Kitty => Some(ImageProtocol::Kitty),
        // Sixel needs a known pixel resolution. The pinned public Rust API exposes no getter,
        // so preserve initials rather than risking native's half-block fallback.
        ImageProtocol::Sixel => None,
        ImageProtocol::Blocks => None,
        ImageProtocol::Auto if caps.multiplexer == Multiplexer::Tmux => None,
        ImageProtocol::Auto if caps.flags.contains(CapabilityFlags::KITTY_GRAPHICS) => {
            Some(ImageProtocol::Kitty)
        },

        ImageProtocol::Auto => None,
    }
}

fn paint_avatar_badge(app: &App, marker: &View, prefix: &Text, labels: &[Text], hovered: bool) {
    let focused = marker.is_focused();
    let theme = app.theme();
    let (fg, bg) = if focused || hovered {
        (theme.highlight_fg, theme.highlight_bg)
    } else {
        (theme.muted, Color::TRANSPARENT)
    };
    marker.bg(bg);
    prefix.set_text(if focused { "› ✓" } else { "  ✓" }).fg(fg);
    for label in labels {
        label.fg(fg);
    }
}

impl ClientUi {
    pub(super) fn add_read_markers(
        &self,
        app: &App,
        card: &View,
        view: &ViewKey,
        message: &MessageItem,
    ) {
        if message.read_markers.is_empty() {
            return;
        }
        let Some(target) = message_interaction::Target::new(view, message)
            .filter(|target| target.transaction_id.is_none())
        else {
            return;
        };
        let marker = if message.read_markers.len() > 3 {
            components::action_text(
                app,
                &format!("✓ +{}", message.read_markers.len()),
                ActionRole::Secondary,
                {
                    let ui = self.clone();
                    let target = target.clone();
                    move |cx| {
                        ui.open_read_by(cx, target.clone());
                        ui.model.borrow_mut().read_by_restore_message = true;
                    }
                },
            )
            .min_width(0)
            .shrink(1.0)
            .as_any()
        } else {
            let marker = View::new(app)
                .row()
                .height(1)
                .shrink(0.0)
                .gap(1)
                .focusable(true)
                .mouse_pointer(MousePointer::POINTER);
            let prefix = Text::new(app, "  ✓").width(3).height(1).selectable(false);
            marker.add(&prefix);
            let mut labels = Vec::new();
            for member in &message.read_markers {
                let label = Text::new(app, initials(member)).width(2).height(1).selectable(false);
                let slot = View::new(app).width(2).height(1).shrink(0.0).child(&label);
                marker.add(&slot);
                labels.push(label);
                if avatar_protocol(app).is_some() &&
                    let Some(uri) =
                        member.avatar_url.as_ref().filter(|uri| uri.starts_with("mxc://"))
                {
                    self.avatars.borrow_mut().slots.push(AvatarSlot {
                        uri: uri.clone(),
                        slot,
                        picture: None,
                        sidebar: false,
                        preview_size: (2, 1),
                        fallback: None,
                    });
                    self.request_avatar(app, uri);
                    self.fill_avatar_slots(app, uri);
                }
            }
            paint_avatar_badge(app, &marker, &prefix, &labels, false);
            let hovered = Rc::new(Cell::new(false));
            let (view, focus_prefix, focus_labels, hover) =
                (marker.downgrade_typed(), prefix.clone(), labels.clone(), hovered.clone());
            marker.on_focus(move |cx, _| {
                if let Some(view) = view.upgrade() {
                    paint_avatar_badge(cx, &view, &focus_prefix, &focus_labels, hover.get());
                }
            });
            let view = marker.downgrade_typed();
            marker.on_hover(move |cx, over| {
                hovered.set(over);
                if let Some(view) = view.upgrade() {
                    paint_avatar_badge(cx, &view, &prefix, &labels, over);
                }
            });
            components::activate(&marker, {
                let ui = self.clone();
                let target = target.clone();
                move |cx| {
                    ui.open_read_by(cx, target.clone());
                    ui.model.borrow_mut().read_by_restore_message = true;
                }
            });
            marker.as_any()
        };
        self.avatars.borrow_mut().badges.insert(target, marker.downgrade());
        card.add(
            &View::new(app)
                .row()
                .justify(Justify::End)
                .height(1)
                .shrink(0.0)
                .min_width(0)
                .child(&marker),
        );
    }

    pub(super) fn begin_avatar_render(&self, app: &App, messages: &[MessageItem]) {
        let mut avatars = self.avatars.borrow_mut();
        avatars.slots.clear();
        avatars.badges.clear();
        avatars.protocol = avatar_protocol(app);
        avatars.automatic.clear();
        if avatars.protocol.is_some() {
            for message in messages.iter().rev().filter(|m| m.read_markers.len() <= 3) {
                for uri in
                    message.read_markers.iter().filter_map(|member| member.avatar_url.as_ref())
                {
                    if avatars.automatic.len() < AVATAR_AUTOMATIC_LIMIT && uri.starts_with("mxc://")
                    {
                        avatars.automatic.insert(uri.clone());
                    }
                }
            }
        }
    }

    /// Bind only the sidebar's visible native rows. These placements have their own lifetime:
    /// rebuilding the conversation must not detach a Space's picture or clear its cache interest.
    pub(super) fn sync_sidebar_avatars(&self, app: &App) {
        let protocol = avatar_protocol(app);
        let visible = if protocol.is_some() {
            self.rooms
                .visible_avatars()
                .into_iter()
                .map(|(uri, slot, fallback)| (uri, slot, fallback, (2, 1)))
                .chain(
                    self.visible_space_rail_avatars()
                        .into_iter()
                        .map(|(uri, slot, fallback)| (uri, slot, fallback, (4, 3))),
                )
                .collect()
        } else {
            Vec::new()
        };
        let mut previous = {
            let mut avatars = self.avatars.borrow_mut();
            avatars.sidebar_protocol = protocol;
            avatars.sidebar_automatic.clear();
            for (uri, _, _, _) in &visible {
                if avatars.sidebar_automatic.len() < AVATAR_AUTOMATIC_LIMIT &&
                    uri.starts_with("mxc://")
                {
                    avatars.sidebar_automatic.insert(uri.clone());
                }
            }
            std::mem::take(&mut avatars.sidebar_slots)
        };
        // Release pictures that scrolled out, were filtered out, or whose source changed. Retain
        // the fallback widget so a later row mount never shows a stale avatar while loading.
        for binding in &mut previous {
            if !visible
                .iter()
                .any(|(uri, slot, _, _)| uri == &binding.uri && slot.id() == binding.slot.id())
            {
                if let Some(fallback) = &binding.fallback &&
                    dialog::is_attached(app, &binding.slot)
                {
                    binding.slot.clear().add(fallback);
                }
                binding.picture = None;
            }
        }
        let mut bindings = Vec::with_capacity(visible.len());
        let mut loading = HashSet::new();
        for (uri, slot, fallback, preview_size) in visible {
            if !uri.starts_with("mxc://") {
                continue;
            }
            let mut binding = if let Some(index) = previous
                .iter()
                .position(|binding| binding.uri == uri && binding.slot.id() == slot.id())
            {
                previous.swap_remove(index)
            } else {
                slot.clear().add(&fallback);
                AvatarSlot {
                    uri: uri.clone(),
                    slot,
                    picture: None,
                    sidebar: true,
                    preview_size,
                    fallback: None,
                }
            };
            binding.fallback = Some(fallback);
            if binding.picture.is_none() {
                loading.insert(uri);
            }
            bindings.push(binding);
        }
        self.avatars.borrow_mut().sidebar_slots = bindings;
        for uri in loading {
            self.request_avatar(app, &uri);
            self.fill_avatar_slots(app, &uri);
        }
    }

    pub(super) fn sync_sidebar_avatar_opacity(&self, opacity: f32) {
        self.sync_rail_icon_opacity(opacity);
        let rail_opacity = self.rail_image_opacity();
        for slot in &self.avatars.borrow().sidebar_slots {
            if let Some(picture) = &slot.picture {
                picture.opacity(if slot.preview_size == (4, 3) {
                    rail_opacity
                } else {
                    opacity
                });
            }
        }
    }

    fn request_avatar(&self, app: &App, uri: &str) {
        {
            let mut avatars = self.avatars.borrow_mut();
            if avatars.entries.contains_key(uri) {
                avatars.order.retain(|item| item != uri);
                avatars.order.push_back(uri.to_owned());
                return;
            }
            if !avatars.automatic.contains(uri) && !avatars.sidebar_automatic.contains(uri) {
                return;
            }
            if avatars.entries.len() >= AVATAR_CACHE_LIMIT {
                let expired = avatars.order.iter().position(|key| {
                    !avatars.automatic.contains(key) && !avatars.sidebar_automatic.contains(key)
                });
                let Some(expired) = expired else {
                    return;
                };
                if let Some(key) = avatars.order.remove(expired) {
                    avatars.entries.remove(&key);
                }
            }
            avatars.entries.insert(uri.to_owned(), AvatarState::Loading);
            avatars.order.push_back(uri.to_owned());
        }
        self.emit(app, Intent::LoadAvatar { uri: uri.to_owned() });
    }

    fn fill_avatar_slots(&self, app: &App, uri: &str) {
        let Some(protocol) = avatar_protocol(app) else {
            return;
        };
        let bytes = match self.avatars.borrow().entries.get(uri) {
            Some(AvatarState::Ready(bytes)) => bytes.clone(),
            _ => return,
        };
        let mut avatars = self.avatars.borrow_mut();
        let Avatars { slots, sidebar_slots, .. } = &mut *avatars;
        for binding in slots
            .iter_mut()
            .chain(sidebar_slots.iter_mut())
            .filter(|slot| slot.uri == uri && slot.picture.is_none())
        {
            let preview = if binding.preview_size == (4, 3) {
                media::rail_preview(app, &bytes, 4, 3)
            } else {
                media::preview(app, &bytes, binding.preview_size.0, binding.preview_size.1)
            };
            if let Ok(picture) = preview {
                let opacity = if binding.preview_size == (4, 3) {
                    self.rail_image_opacity()
                } else {
                    self.inline_image_opacity()
                };
                picture.protocol(protocol).opacity(opacity);
                binding.slot.clear().add(&picture);
                if !binding.sidebar {
                    self.inline_images.borrow_mut().push(picture.clone());
                }
                binding.picture = Some(picture);
            }
        }
    }

    pub(super) fn receive_avatar(
        &self,
        app: &App,
        uri: String,
        result: Result<std::sync::Arc<Vec<u8>>, String>,
    ) {
        if !matches!(self.avatars.borrow().entries.get(&uri), Some(AvatarState::Loading)) {
            return;
        }
        let state = match result {
            Ok(bytes)
                if bytes.len() <= 64 * 1024 &&
                    image::ImageReader::with_format(
                        std::io::Cursor::new(bytes.as_slice()),
                        image::ImageFormat::Png,
                    )
                    .into_dimensions()
                    .ok() ==
                        Some((64, 64)) =>
            {
                AvatarState::Ready(bytes)
            },
            _ => AvatarState::Failed,
        };
        self.avatars.borrow_mut().entries.insert(uri.clone(), state);
        self.fill_avatar_slots(app, &uri);
    }

    fn refresh_avatar_capabilities(&self, app: &App) {
        let protocol = avatar_protocol(app);
        let (read_changed, sidebar_changed) = {
            let avatars = self.avatars.borrow();
            (protocol != avatars.protocol, protocol != avatars.sidebar_protocol)
        };
        if read_changed {
            self.render_timeline(app);
        }
        self.refresh_space_navigation(app);
        if sidebar_changed {
            self.sync_sidebar_avatars(app);
        }
    }

    pub(super) fn focused_read_marker(&self, app: &App) -> Option<message_interaction::Target> {
        app.focused().and_then(|control| {
            self.avatars
                .borrow()
                .badges
                .iter()
                .find(|(_, weak)| weak.upgrade().is_some_and(|badge| badge.id() == control.id()))
                .map(|(target, _)| target.clone())
        })
    }

    pub(super) fn restore_read_marker(&self, app: &App, target: &message_interaction::Target) {
        let badge = self.avatars.borrow().badges.get(target).and_then(WeakWidget::upgrade);
        if let Some(badge) = badge {
            badge.focus();
        } else if !self.focus_message_target(app, target) {
            self.composer.focus();
        }
    }

    pub(super) fn bind_read_by(&self, app: &App) {
        let ui = self.clone();
        app.set_interval(std::time::Duration::from_millis(500), move |cx| {
            ui.refresh_avatar_capabilities(cx)
        });
        components::activate(&self.read_by_close, {
            let ui = self.clone();
            move |cx| ui.toggle_context_panel(cx)
        });
        let ui = self.clone();
        self.read_by_filter.on_change(move |cx, _| {
            let body = if ui.model.borrow().read_by_in_panel {
                &ui.details_body
            } else {
                &ui.modal_body
            };
            body.scroll_to(0.0, 0.0);
            ui.render_read_by(cx);
        });
        let ui = self.clone();
        self.read_by_filter.on_key(move |cx, key| {
            let operation = ui.navigation_action(
                cx,
                key,
                "readers.filter",
                "readers",
                super::keyboard_ui::navigation_defaults("readers.filter"),
            );
            if operation == Some("context.body.focus") {
                if matches!(ui.model.borrow().dialog, Some(Dialog::ReadBy | Dialog::ReactionInfo)) {
                    ui.modal_body.focus();
                } else {
                    ui.details_body.focus();
                }
                cx.prevent_default();
                cx.stop_propagation();
            }
        });
    }

    pub(super) fn mount_read_by_filter(&self, modal: bool) {
        self.read_by_filter.detach();
        self.read_by_filter.grow(if modal { 1.0 } else { 0.0 }).min_width(0);
        if modal {
            self.modal_input_row.add(&self.read_by_filter).visible(true);
        } else {
            self.details_body.detach();
            self.details.add(&self.read_by_filter).add(&self.details_body);
        }
    }

    pub(super) fn open_read_by(&self, app: &App, target: message_interaction::Target) {
        let same = self.message_details.borrow().page == message_details_ui::Page::Readers &&
            self.model.borrow().read_by_target.as_ref() == Some(&target);
        self.begin_participant_page(app, message_details_ui::Page::Readers, &target);
        self.model.borrow_mut().reaction_info = None;
        if !same {
            self.read_by_filter.set_value("");
        }
        self.mount_participant_page(app, target);
    }

    pub(super) fn mount_participant_page(&self, app: &App, target: message_interaction::Target) {
        if self
            .resolve_message_target(&target)
            .is_none_or(|(_, message)| message.id.is_none() || message.pending)
        {
            return;
        }
        self.suspend_message_find();
        self.message_details.borrow_mut().shown = true;
        let same = self.model.borrow().read_by_target.as_ref() == Some(&target);
        let restore = self.focused_message_target(app).as_ref() == Some(&target);
        if !same {
            *self.read_by_return_focus.borrow_mut() =
                app.focused().map(|control| control.downgrade());
        }
        let panel = app.size().0 >= 100;
        let reactions = self.message_details.borrow().page == message_details_ui::Page::Reactions;
        self.read_by_filter.placeholder(if reactions {
            "Filter reactions…"
        } else {
            "Filter readers…"
        });
        {
            let mut model = self.model.borrow_mut();
            model.read_by_target = Some(target);
            if !same {
                model.read_by_restore_message = restore;
            }
            model.read_by_in_panel = panel;
            if panel {
                model.details_open = true;
            }
        }
        if !same {
            self.read_by_filter.set_value("");
        }
        self.read_by_filter.visible(true);
        if panel {
            self.modal_body.clear();
            self.mount_read_by_filter(false);
            self.read_by_header.visible(false);
            self.details_body.focusable(true);
            if !same {
                self.details_body.scroll_to(0.0, 0.0);
            }
            self.render_read_by(app);
            self.responsive(app);
        } else {
            self.details_body.clear();
            self.open_dialog(
                app,
                if reactions {
                    Dialog::ReactionInfo
                } else {
                    Dialog::ReadBy
                },
            );
            // Preserve the original conversation control when a wide panel becomes a modal.
            *self.dialog_return_focus.borrow_mut() = self.read_by_return_focus.borrow().clone();
            self.mount_read_by_filter(true);
            self.rebuild_participant_controls();
            self.responsive(app);
        }
        let position = self.message_details.borrow().participant_scroll;
        if panel {
            self.details_body.scroll_to(position.0, position.1);
        } else {
            self.modal_body.scroll_to(position.0, position.1);
        }
        self.read_by_filter.focus();
    }

    pub(super) fn open_selected_read_by(&self, app: &App) {
        let target = {
            let model = self.model.borrow();
            model.view.as_ref().and_then(|view| {
                model
                    .selected_message
                    .and_then(|index| model.snapshot.messages.get(index))
                    .and_then(|message| message_interaction::Target::new(view, message))
            })
        };
        if let Some(target) = target {
            self.open_read_by(app, target);
        }
    }

    pub(super) fn close_read_by_panel(&self, app: &App) {
        self.close_context_surface(app);
    }

    pub(super) fn handle_read_by_panel_key(&self, app: &App, key: &KeyEvent) -> bool {
        if self.finder.borrow().shown {
            return false;
        }
        if self.model.borrow().dialog.is_some() ||
            !self.model.borrow().read_by_in_panel ||
            !self.model.borrow().details_open
        {
            return false;
        }
        let panel_focused = self.read_by_filter.is_focused() ||
            self.details_body.is_focused() ||
            self.read_by_close.is_focused();
        let editing =
            self.model.borrow().draft.reply.is_some() || self.model.borrow().draft.edit.is_some();
        let operation = self.navigation_action(
            app,
            key,
            "readers.controls",
            "readers",
            super::keyboard_ui::navigation_defaults("readers.controls"),
        );
        if operation == Some("context.leave") {
            self.leave_details(app);
            return true;
        }
        if operation == Some("context.close") && (panel_focused || !editing) {
            self.close_read_by_panel(app);
            return true;
        }
        if self.details_body.is_focused() {
            let action = if operation == Some("scroll.page.up") {
                Some(ScrollAction::PageUp)
            } else if operation == Some("scroll.page.down") {
                Some(ScrollAction::PageDown)
            } else if operation == Some("scroll.first") {
                Some(ScrollAction::Top)
            } else if operation == Some("scroll.last") {
                Some(ScrollAction::Bottom)
            } else if operation == Some("scroll.row.up") {
                Some(ScrollAction::Up)
            } else if operation == Some("scroll.row.down") {
                Some(ScrollAction::Down)
            } else {
                None
            };
            if let Some(action) = action {
                self.details_body.perform(action);
                return true;
            }
        }
        let mut controls = vec![self.read_by_filter.as_any(), self.details_body.as_any()];
        controls.extend(
            self.details_body
                .children()
                .into_iter()
                .filter(|control| control.is_focusable()),
        );
        controls.push(self.read_by_close.as_any());
        if (operation == Some("focus.next") || operation == Some("focus.previous")) &&
            let Some(index) = controls.iter().position(|control| control.is_focused())
        {
            controls[if operation == Some("focus.previous") {
                (index + controls.len() - 1) % controls.len()
            } else {
                (index + 1) % controls.len()
            }]
            .focus();
            return true;
        }
        false
    }

    pub(super) fn reconcile_read_by_layout(&self, app: &App) {
        if self.finder.borrow().shown {
            return;
        }
        let (target, panel, modal) = {
            let model = self.model.borrow();
            (
                model.read_by_target.clone(),
                model.read_by_in_panel,
                matches!(model.dialog, Some(Dialog::ReadBy | Dialog::ReactionInfo)),
            )
        };
        if app.size().0 < 100 &&
            panel &&
            self.model.borrow().details_open &&
            let Some(target) = target
        {
            self.message_details.borrow_mut().participant_scroll =
                self.details_body.scroll_position();
            self.details_body.clear();
            self.read_by_header.visible(false);
            self.mount_participant_page(app, target);
        } else if app.size().0 >= 100 &&
            modal &&
            let Some(target) = target
        {
            self.message_details.borrow_mut().participant_scroll =
                self.modal_body.scroll_position();
            {
                let mut model = self.model.borrow_mut();
                model.dialog = None;
                model.dialog_epoch += 1;
            }
            self.modal.visible(false);
            self.backdrop.visible(false);
            self.modal_body.clear();
            self.dialog_actions.borrow_mut().clear();
            self.dialog_controls.borrow_mut().clear();
            self.dialog_return_focus.borrow_mut().take();
            self.sync_inline_image_opacity();
            self.mount_participant_page(app, target);
        }
    }

    pub(super) fn render_read_by(&self, app: &App) {
        if self.model.borrow().read_by_in_panel && !self.model.borrow().details_open {
            return;
        }
        if !self.model.borrow().read_by_in_panel &&
            !matches!(self.model.borrow().dialog, Some(Dialog::ReadBy | Dialog::ReactionInfo))
        {
            return;
        }
        if self.message_details.borrow().page == message_details_ui::Page::Reactions {
            self.render_reaction_info(app);
            return;
        }
        let (target, panel) = {
            let model = self.model.borrow();
            (model.read_by_target.clone(), model.read_by_in_panel)
        };
        let message = target.as_ref().and_then(|target| self.resolve_message_target(target));
        let Some((_, message)) = message else {
            self.dismiss_unavailable_participants(app);
            return;
        };
        let body = if panel {
            &self.details_body
        } else {
            &self.modal_body
        };
        let position = body.scroll_position();
        let had_body_focus = body.is_focused();
        let had_control_focus = body.children().iter().any(|control| control.is_focused());
        body.clear().content_gap(0);
        if panel {
            body.add(&Text::new(app, "Readers").bold().shrink(0.0));
        }
        {
            let ui = self.clone();
            let back = components::action_text(app, "Back · b", ActionRole::Secondary, move |cx| {
                ui.return_from_readers(cx)
            });
            self.bind_details_control(&back);
            if !panel {
                self.dialog_controls
                    .borrow_mut()
                    .retain(|control| dialog::is_attached(app, control));
                self.dialog_controls.borrow_mut().push(back.as_any());
            }
            body.add(&back);
        }
        if panel {
            body.add(
                &Text::new(app, self.visible_message(&message).text.lines().next().unwrap_or(""))
                    .fg(app.theme().muted)
                    .wrap(WrapMode::Word)
                    .max_height(2)
                    .shrink(0.0),
            );
        }
        body.add(
            &Text::new(app, "Read up to this message or later.")
                .fg(app.theme().muted)
                .wrap(WrapMode::Word)
                .shrink(0.0),
        );
        let query = self.read_by_filter.value().trim().to_lowercase();
        let here: HashSet<_> =
            message.read_markers.iter().map(|member| member.user_id.as_str()).collect();
        let ahead: Vec<_> = message
            .read_by
            .iter()
            .filter(|member| !here.contains(member.user_id.as_str()))
            .collect();
        let groups = [
            ("Here", message.read_markers.iter().collect::<Vec<_>>()),
            ("Further ahead", ahead),
        ];
        let total = message.read_markers.len() + groups[1].1.len();
        let mut shown = 0;
        for (label, members) in groups {
            let matching: Vec<_> = members
                .iter()
                .filter(|member| {
                    query.is_empty() ||
                        member.display_name.to_lowercase().contains(&query) ||
                        member.user_id.to_lowercase().contains(&query)
                })
                .collect();
            if matching.is_empty() {
                continue;
            }
            body.add(&Text::new(app, format!("{label} · {}", members.len())).bold().shrink(0.0));
            for member in matching {
                shown += 1;
                let name = if member.display_name.trim().is_empty() {
                    &member.user_id
                } else {
                    &member.display_name
                };
                body.add(
                    &View::new(app)
                        .shrink(0.0)
                        .child(&Text::new(app, name).bold().wrap(WrapMode::Word).shrink(0.0))
                        .child(
                            &Text::new(app, &member.user_id)
                                .fg(app.theme().muted)
                                .wrap(WrapMode::Word)
                                .shrink(0.0),
                        ),
                );
            }
        }
        if shown == 0 {
            body.add(
                &Text::new(
                    app,
                    if total == 0 {
                        "No shared read receipts available."
                    } else {
                        "No matching readers."
                    },
                )
                .fg(app.theme().muted)
                .wrap(WrapMode::Word)
                .shrink(0.0),
            );
        }
        if !panel {
            self.rebuild_participant_controls();
        }
        body.scroll_to(position.0, position.1);
        if had_control_focus {
            if let Some(control) =
                body.children().into_iter().find(|control| control.is_focusable())
            {
                control.focus();
            }
        } else if had_body_focus {
            body.focus();
        }
    }

    pub(super) fn rebuild_participant_controls(&self) {
        let mut controls = vec![self.read_by_filter.as_any(), self.modal_body.as_any()];
        controls.extend(
            self.modal_body
                .children()
                .into_iter()
                .filter(|control| control.is_shown() && control.is_focusable()),
        );
        controls.extend(
            self.modal_buttons
                .children()
                .into_iter()
                .filter(|control| control.is_shown() && control.is_focusable()),
        );
        *self.dialog_controls.borrow_mut() = controls;
    }
}

#[cfg(test)]
#[path = "read_receipts_ui_tests.rs"]
mod tests;

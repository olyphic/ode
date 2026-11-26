//! Shared terminal-native control styling and activation.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use opentui::prelude::*;

thread_local! {
    static ACTIVATION_TARGETS: RefCell<std::collections::HashMap<u32, opentui::widget::WeakWidget>> = RefCell::new(std::collections::HashMap::new());
}

pub(super) fn is_activatable(widget: &AnyWidget) -> bool {
    ACTIVATION_TARGETS.with(|targets| {
        let mut targets = targets.borrow_mut();
        targets.retain(|_, target| target.upgrade().is_some());
        targets.contains_key(&widget.id())
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ActionRole {
    Primary,
    Secondary,
    Destructive,
}

/// An opaque terminal-default surface in Auto, or the explicit theme's panel color.
pub(super) fn surface(theme: &Theme) -> Color {
    if theme.surface.a == 0 {
        Color::DEFAULT_BACKGROUND
    } else {
        theme.surface
    }
}

fn contrasting_foreground(app: &App, background: Color) -> Color {
    let color = super::appearance::color_snapshot(app, background);
    let linear = |channel: u8| {
        let n = f64::from(channel) / 255.0;
        if n <= 0.04045 {
            n / 12.92
        } else {
            ((n + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b);
    if (luminance + 0.05) / 0.05 >= 1.05 / (luminance + 0.05) {
        Color::rgb(0, 0, 0)
    } else {
        Color::rgb(255, 255, 255)
    }
}

/// Filled controls share the same role colors even when their container geometry differs.
pub(super) fn filled_action_colors(app: &App, role: ActionRole) -> (Color, Color) {
    let theme = app.theme();
    let background = match role {
        ActionRole::Primary => theme.accent,
        ActionRole::Destructive => theme.error,
        ActionRole::Secondary => return (theme.highlight_fg, theme.highlight_bg),
    };
    (contrasting_foreground(app, background), background)
}

pub(super) fn primary_foreground(app: &App) -> Color {
    filled_action_colors(app, ActionRole::Primary).0
}

fn paint_action(app: &App, text: &Text, role: ActionRole, hovered: bool) {
    paint_action_label(app, text, role, hovered, true);
}

fn paint_action_label(app: &App, text: &Text, role: ActionRole, hovered: bool, decorated: bool) {
    let theme = app.theme();
    let label = text.text();
    let label = label
        .strip_prefix("› ")
        .or_else(|| label.strip_prefix("  "))
        .unwrap_or(&label);
    let enabled = text.is_focusable();
    let focused = enabled && text.is_focused();
    if decorated {
        text.set_text(if focused {
            format!("› {label}")
        } else {
            format!("  {label}")
        });
    }
    let (fg, bg) = if !enabled {
        (theme.muted, Color::TRANSPARENT)
    } else if focused && role != ActionRole::Secondary {
        filled_action_colors(app, role)
    } else if focused || hovered {
        (theme.highlight_fg, theme.highlight_bg)
    } else {
        (
            match role {
                ActionRole::Primary => theme.foreground,
                ActionRole::Secondary => theme.muted,
                ActionRole::Destructive => theme.error,
            },
            Color::TRANSPARENT,
        )
    };
    text.fg(fg).bg(bg).attributes(if focused {
        Attributes::BOLD
    } else {
        Attributes::from_bits(0)
    });
}

/// Reapply after changing a label, theme, or terminal palette. Labels are never captured stale.
pub(super) fn restyle_action(app: &App, text: &Text, role: ActionRole) {
    paint_action(app, text, role, false);
}

pub(super) fn set_action_enabled(app: &App, text: &Text, role: ActionRole, enabled: bool) {
    text.focusable(enabled).mouse_pointer(if enabled {
        MousePointer::POINTER
    } else {
        MousePointer::DEFAULT
    });
    restyle_action(app, text, role);
}

pub(super) fn action_label(app: &App, label: &str, role: ActionRole) -> Text {
    action_label_with_decoration(app, label, role, true)
}

/// A tight footer action with the same hover/focus colors, without a leading selection marker.
pub(super) fn compact_action_label(app: &App, label: &str) -> Text {
    action_label_with_decoration(app, label, ActionRole::Secondary, false)
}

pub(super) fn restyle_compact_action(app: &App, text: &Text) {
    paint_action_label(app, text, ActionRole::Secondary, false, false);
}

fn action_label_with_decoration(app: &App, label: &str, role: ActionRole, decorated: bool) -> Text {
    let text = Text::new(app, label.to_owned())
        .height(1)
        .shrink(0.0)
        .selectable(false)
        .focusable(true)
        .mouse_pointer(MousePointer::POINTER);
    let hover_state = Rc::new(Cell::new(false));
    paint_action_label(app, &text, role, false, decorated);
    let focused = text.downgrade_typed();
    let focused_hover = hover_state.clone();
    text.on_focus(move |cx, _| {
        if let Some(focused) = focused.upgrade() {
            paint_action_label(cx, &focused, role, focused_hover.get(), decorated);
        }
    });
    let hovered = text.downgrade_typed();
    text.on_hover(move |cx, over| {
        hover_state.set(over);
        if let Some(hovered) = hovered.upgrade() {
            paint_action_label(cx, &hovered, role, over, decorated);
        }
    });
    text
}

/// Disable a bound action with `focusable(false)` (or `set_action_enabled` for Text controls).
pub(super) fn activate(widget: &impl Widget, action: impl Fn(&mut Cx<'_>) + 'static) {
    ACTIVATION_TARGETS.with(|targets| {
        targets.borrow_mut().insert(widget.id(), widget.downgrade());
    });
    let action = Rc::new(action);
    let click = action.clone();
    let target = widget.downgrade();
    widget.on_click(move |cx, _| {
        if let Some(target) = target.upgrade() &&
            target.is_focusable()
        {
            target.focus();
            click(cx);
        }
        cx.prevent_default();
        cx.stop_propagation();
    });
    let target = widget.downgrade();
    use super::keyboard_surfaces::SurfaceBindings;
    let bindings = SurfaceBindings::new(activation_specs());
    bindings.set_target(widget.downgrade());
    bindings.set_app_instance(widget.element().app_instance_id().unwrap_or_default());
    widget.on_key(move |cx, key| {
        let interaction = super::keyboard::Interaction {
            path: vec!["app".into()],
            capabilities: ["activatable".into()].into_iter().collect(),
            instance: cx.focus_generation().rotate_left(32) ^
                target.upgrade().map_or(0, |control| u64::from(control.id())),
            session: cx.instance_id(),
            app_instance: cx.instance_id(),
            ..Default::default()
        };
        let selected = bindings.dispatch(key, interaction);
        if selected.consumed() {
            if matches!(selected, super::keyboard_surfaces::Selection::Action(())) &&
                target.upgrade().is_some_and(|target| target.is_focusable())
            {
                action(cx);
            }
            cx.prevent_default();
            cx.stop_propagation();
        }
    });
}

pub(super) fn action_text(
    app: &App,
    label: &str,
    role: ActionRole,
    action: impl Fn(&mut Cx<'_>) + 'static,
) -> Text {
    let text = action_label(app, label, role);
    activate(&text, action);
    text
}

pub(super) fn field_frame(app: &App, title: &str, input: &impl Widget) -> View {
    View::new(app)
        .border(BorderStyle::Rounded)
        .border_color(app.theme().border)
        .highlight_focus()
        .padding_x(1)
        .height(3)
        .title(format!(" {title} "))
        .child(input)
}

pub(super) fn style_list(app: &App, list: &Select) {
    let theme = app.theme();
    let background = if theme.background.a == 0 {
        Color::DEFAULT_BACKGROUND
    } else {
        theme.background
    };
    list.colors(theme.foreground, background)
        .focused_colors(theme.foreground, background)
        .selected_colors(theme.highlight_fg, theme.highlight_bg)
        .description_colors(theme.muted, theme.highlight_fg)
        .show_indicator(false);
}

/// Pure default metadata; constructing it does not create a native control.
pub(super) fn activation_specs() -> Vec<super::keyboard_surfaces::BindingSpec<()>> {
    ["enter", "space"]
        .into_iter()
        .map(|key| {
            super::keyboard_surfaces::BindingSpec::new("app", "control.activate", key, ())
                .capability("activatable")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use opentui::testing::TestApp;

    use super::*;

    #[test]
    fn detached_action_callbacks_do_not_keep_their_own_text_alive() {
        let app = TestApp::new(40, 10);
        let action = action_label(&app, "Dynamic action", ActionRole::Secondary);
        activate(&action, |_| {});
        let weak = action.downgrade();
        app.root().add(&action);
        action.focus();
        app.render();
        action.detach();
        drop(action);
        app.render();
        assert!(
            weak.upgrade().is_none(),
            "focus, hover and activation handlers must not own their widget"
        );
    }

    fn contrast(foreground: Color, background: Color) -> f64 {
        let luminance = |color: Color| {
            let linear = |channel: u8| {
                let channel = f64::from(channel) / 255.0;
                if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
        };
        let foreground = luminance(foreground);
        let background = luminance(background);
        (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05)
    }

    #[test]
    fn current_action_labels_survive_focus_hover_and_state_changes() {
        let app = TestApp::new(40, 8);
        let action = action_label(&app, "Back", ActionRole::Secondary);
        let other = action_label(&app, "Other", ActionRole::Secondary);
        let row = View::new(&app).row().gap(1).child(&action).child(&other);
        app.root().add(&row);
        action.focus();
        app.render();
        assert_eq!(action.text(), "› Back");
        let focused_width = action.rect().width;
        let adjacent_x = other.rect().screen_x;
        other.focus();
        app.render();
        assert_eq!(action.rect().width, focused_width);
        assert_eq!(other.rect().screen_x, adjacent_x);
        action.focus();
        action.set_text("Cancel");
        restyle_action(&app, &action, ActionRole::Secondary);
        assert_eq!(action.text(), "› Cancel");
        let rect = action.rect();
        app.hover(rect.screen_x as u16, rect.screen_y as u16);
        assert_eq!(action.text(), "› Cancel");
        other.focus();
        app.render();
        assert_eq!(action.text(), "  Cancel");
        action.focus();
        app.render();
        assert_eq!(action.text(), "› Cancel");
    }

    #[test]
    fn disabled_actions_reject_pointer_and_keyboard_and_can_be_reenabled() {
        let app = TestApp::new(40, 8);
        let count = Rc::new(Cell::new(0));
        let action = action_text(&app, "Remove", ActionRole::Destructive, {
            let count = count.clone();
            move |_| count.set(count.get() + 1)
        });
        app.root().add(&action);
        action.focus();
        app.render();
        set_action_enabled(&app, &action, ActionRole::Destructive, false);
        let rect = action.rect();
        app.click(rect.screen_x as u16, rect.screen_y as u16);
        app.press("enter");
        app.press("space");
        assert_eq!(count.get(), 0);
        assert_eq!(action.text(), "  Remove");
        set_action_enabled(&app, &action, ActionRole::Destructive, true);
        action.focus();
        app.press("enter");
        assert_eq!(count.get(), 1);
        app.click(rect.screen_x as u16, rect.screen_y as u16);
        assert_eq!(count.get(), 2);
    }

    #[test]
    fn click_focuses_the_action_before_callback_and_respects_callback_focus_changes() {
        let app = TestApp::new(40, 8);
        let action = action_label(&app, "Reply", ActionRole::Secondary);
        let composer = Text::new(&app, "Composer").height(1).focusable(true);
        let focused_before_callback = Rc::new(Cell::new(false));
        activate(&action, {
            let action = action.clone();
            let composer = composer.clone();
            let observed = focused_before_callback.clone();
            move |_| {
                observed.set(action.is_focused());
                composer.focus();
            }
        });
        app.root().add(&action).add(&composer);
        composer.focus();
        app.render();
        let rect = action.rect();
        app.click(rect.screen_x as u16, rect.screen_y as u16);
        assert!(focused_before_callback.get());
        assert!(composer.is_focused());
    }

    #[test]
    fn secondary_focus_and_hover_use_the_theme_selected_contrast_pair() {
        for theme in [Theme::light(), Theme::dark()] {
            let app = TestApp::with_options(40, 8, AppOptions { theme, ..AppOptions::default() });
            let action = action_label(&app, "Cancel", ActionRole::Secondary);
            let other = Text::new(&app, "Other").height(1).focusable(true);
            app.root().add(&action).add(&other);
            action.focus();
            app.render();
            let rect = action.rect();
            let selected = |frame: &opentui::native::Capture| {
                let cell = frame.cell(rect.screen_x as u32, rect.screen_y as u32).unwrap();
                assert_eq!((cell.fg, cell.bg), (theme.highlight_fg, theme.highlight_bg));
                assert!(contrast(cell.fg, cell.bg) >= 4.5);
            };
            selected(&app.render());
            app.hover(rect.screen_x as u16 + 2, rect.screen_y as u16);
            other.focus();
            // The pointer remains over Cancel while keyboard focus moves away.
            // Inspect the first ink cell rather than the reserved, blank focus gutter.
            let frame = app.render();
            let cell = frame.cell(rect.screen_x as u32 + 2, rect.screen_y as u32).unwrap();
            assert_eq!((cell.fg, cell.bg), (theme.highlight_fg, theme.highlight_bg));
            assert!(contrast(cell.fg, cell.bg) >= 4.5);
        }
    }

    #[test]
    fn terminal_surface_retains_default_intent_and_explicit_surfaces_are_preserved() {
        assert_eq!(surface(&Theme::terminal()), Color::DEFAULT_BACKGROUND);
        for theme in [Theme::light(), Theme::dark()] {
            assert_eq!(surface(&theme), theme.surface);
        }
    }

    #[test]
    fn focused_primary_has_readable_contrast_in_both_explicit_themes() {
        for theme in [Theme::light(), Theme::dark()] {
            let app = TestApp::with_options(40, 8, AppOptions { theme, ..AppOptions::default() });
            let action = action_label(&app, "Continue", ActionRole::Primary);
            app.root().add(&action);
            action.focus();
            let frame = app.render();
            let rect = action.rect();
            let cell = frame.cell(rect.screen_x as u32, rect.screen_y as u32).unwrap();
            assert_eq!(cell.bg, theme.accent);
            assert_eq!(cell.fg, primary_foreground(&app));
            assert!(contrast(cell.fg, cell.bg) >= 4.5);
        }
    }
}

//! Masked secrets never enter native text buffers, selections, or scene content.
use std::cell::Cell;
use std::rc::Rc;

use opentui::prelude::*;
use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroize;

use super::keyboard::Interaction;
use super::keyboard_surfaces::{BindingSpec, Selection, SurfaceBindings};

#[derive(Clone, Copy)]
pub(super) enum SecretAction {
    SelectAll,
    Clear,
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
}

#[derive(Default)]
pub(super) struct Secret {
    pub(super) text: String,
    cursor: usize,
    selected: bool,
}

impl Secret {
    pub(super) fn take(&mut self) -> String {
        self.cursor = 0;
        self.selected = false;
        std::mem::take(&mut self.text)
    }

    pub(super) fn insert(&mut self, text: &str) {
        if self.selected {
            self.take().zeroize();
        }
        let remaining = 4096usize.saturating_sub(self.text.chars().count());
        let mut text: String = text.chars().filter(|c| !c.is_control()).take(remaining).collect();
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
        text.zeroize();
    }

    fn left(&self) -> usize {
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(offset, _)| offset)
    }

    fn right(&self) -> usize {
        self.text[self.cursor..]
            .graphemes(true)
            .next()
            .map_or(self.text.len(), |grapheme| self.cursor + grapheme.len())
    }
}

/// Pure Rust defaults shared by runtime construction and config validation.
pub(super) fn binding_specs() -> Vec<BindingSpec<SecretAction>> {
    vec![
        BindingSpec::new("secret", "secret.select_all", "ctrl+a", SecretAction::SelectAll),
        BindingSpec::new("secret", "secret.clear", "ctrl+u", SecretAction::Clear),
        BindingSpec::new("secret", "secret.backspace", "backspace", SecretAction::Backspace),
        BindingSpec::new("secret", "secret.delete", "delete", SecretAction::Delete),
        BindingSpec::new("secret", "secret.left", "left", SecretAction::Left),
        BindingSpec::new("secret", "secret.right", "right", SecretAction::Right),
        BindingSpec::new("secret", "secret.home", "home", SecretAction::Home),
        BindingSpec::new("secret", "secret.end", "end", SecretAction::End),
    ]
}

/// Secret text stays outside the native text/edit buffers, selection, clipboard, and scene.
pub(super) struct SecretField {
    pub(super) secret: Secret,
    enabled: Rc<Cell<bool>>,
    pub(super) focused: bool,
    pub(super) theme: Theme,
    placeholder: String,
    bindings: SurfaceBindings<SecretAction>,
    context: &'static str,
    unavailable: Option<String>,
}

impl Component for SecretField {
    fn paint(&self, painter: &mut Painter<'_>) {
        let width = painter.width() as usize;
        let length = self.secret.text.graphemes(true).count();
        let cursor = self.secret.text[..self.secret.cursor].graphemes(true).count();
        let offset = cursor.saturating_sub(width.saturating_sub(1));
        let text = if let Some(reason) = &self.unavailable {
            reason.clone()
        } else if length == 0 {
            self.placeholder.clone()
        } else {
            "•".repeat(length.saturating_sub(offset).min(width))
        };
        let foreground = if length == 0 {
            self.theme.muted
        } else {
            self.theme.foreground
        };
        let mut style = Style::new().fg(foreground);
        if self.focused && self.secret.selected {
            style = style.inverse();
        }
        painter.text(0, 0, &text, style);
        if self.focused && width > 0 && !self.secret.selected {
            let column = cursor.saturating_sub(offset).min(width - 1);
            let glyph = text.graphemes(true).nth(column).unwrap_or(" ");
            painter.text(column as i32, 0, glyph, style.inverse());
        }
    }

    fn focus_changed(&mut self, _cx: &mut Cx<'_>, focused: bool) {
        self.focused = focused;
        self.unavailable = None;
    }

    fn key(&mut self, cx: &mut Cx<'_>, key: &KeyEvent) -> bool {
        if key.kind == opentui::input::KeyEventKind::Release {
            return false;
        }
        self.bindings.set_app_instance(cx.instance_id());
        let selected = self.bindings.dispatch(key, Interaction {
            path: if self.context == "secret" {
                vec!["secret".into()]
            } else {
                vec!["secret".into(), self.context.into()]
            },
            instance: cx.focus_generation().rotate_left(32) ^
                cx.focused().map_or(0, |control| u64::from(control.id())),
            app_instance: cx.instance_id(),
            session: cx.instance_id(),
            capabilities: ["secret_editable".into()].into_iter().collect(),
            facts: ["editing".into()].into_iter().collect(),
            ..Default::default()
        });
        match selected {
            Selection::Action(SecretAction::SelectAll) => self.secret.selected = true,
            Selection::Action(SecretAction::Clear) => self.secret.take().zeroize(),
            Selection::Action(SecretAction::Backspace) => {
                if self.secret.selected {
                    self.secret.take().zeroize();
                } else {
                    let start = self.secret.left();
                    self.secret.text.replace_range(start..self.secret.cursor, "");
                    self.secret.cursor = start;
                }
            },
            Selection::Action(SecretAction::Delete) => {
                if self.secret.selected {
                    self.secret.take().zeroize();
                } else {
                    let end = self.secret.right();
                    self.secret.text.replace_range(self.secret.cursor..end, "");
                }
            },
            Selection::Action(SecretAction::Left) => {
                self.secret.cursor = self.secret.left();
                self.secret.selected = false;
            },
            Selection::Action(SecretAction::Right) => {
                self.secret.cursor = self.secret.right();
                self.secret.selected = false;
            },
            Selection::Action(SecretAction::Home) => {
                self.secret.cursor = 0;
                self.secret.selected = false;
            },
            Selection::Action(SecretAction::End) => {
                self.secret.cursor = self.secret.text.len();
                self.secret.selected = false;
            },
            Selection::Unavailable(reason) => {
                self.unavailable = Some(reason);
            },
            Selection::NoMatch => {
                if !self.enabled.get() {
                    return false;
                }
                // Text is an input adapter, not an alternate shortcut map. Secret
                // values never enter invocation arguments, snapshots or diagnostics.
                if let KeyCode::Char(character) = key.code &&
                    key.modifiers.bits() &
                        (Modifiers::CTRL |
                            Modifiers::ALT |
                            Modifiers::SUPER |
                            Modifiers::META |
                            Modifiers::HYPER)
                            .bits() ==
                        0
                {
                    self.secret.insert(&character.to_string());
                } else {
                    return false;
                }
            },
            _ => {},
        }
        true
    }

    fn paste(&mut self, _cx: &mut Cx<'_>, text: &str) -> bool {
        self.bindings.cancel_pending();
        if self.enabled.get() {
            self.secret.insert(text);
        }
        true
    }
}

impl SecretField {
    pub(super) fn new(enabled: Rc<Cell<bool>>, theme: Theme, placeholder: &str) -> Self {
        let bindings = SurfaceBindings::new(binding_specs());
        let active = Rc::downgrade(&enabled);
        bindings.set_availability(move |_, _| {
            if active.upgrade().is_some_and(|enabled| enabled.get()) {
                Ok(())
            } else {
                Err("Wait for the current operation.".into())
            }
        });
        Self {
            secret: Secret::default(),
            enabled,
            focused: false,
            theme,
            placeholder: placeholder.into(),
            bindings,
            context: "secret",
            unavailable: None,
        }
    }
    pub(super) fn with_app_instance(self, app_instance: u64) -> Self {
        self.bindings.set_app_instance(app_instance);
        self
    }

    pub(super) fn with_context(mut self, context: &'static str) -> Self {
        self.context = context;
        self
    }
    pub(super) fn clear(&mut self) {
        self.bindings.cancel_pending();
        self.secret.take().zeroize();
        self.unavailable = None;
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

#[cfg(test)]
mod keyboard_tests {
    use opentui::testing::TestApp;

    use super::*;
    use crate::frontend::keyboard::{Argument, Removal, Rule};

    #[test]
    fn registered_secret_operations_remap_without_exposing_values_or_native_fallback() {
        let app = TestApp::new(40, 5);
        let field = Custom::new(
            &app,
            SecretField::new(Rc::new(Cell::new(true)), app.theme(), "Secret")
                .with_app_instance(app.instance_id()),
        )
        .height(1)
        .focusable(true);
        app.root().add(&field);
        field.focus();
        app.paste("a🧪b");
        let origin = Interaction { path: vec!["secret".into()], ..Default::default() };
        field.update(|field| {
            let mut rules = field.bindings.effective(&origin);
            rules.push(Rule {
                context: "secret".into(),
                capability: None,
                explicit: false,
                facts: Default::default(),
                key: "ctrl+b".into(),
                action: Some("secret.left".into()),
                argument: Argument::None,
                count: None,
                provider: 1,
                source: "test Rust provider".into(),
            });
            field
                .bindings
                .replace(rules, vec![Removal {
                    context: "secret".into(),
                    provider: 1,
                    action: Some("secret.left".into()),
                    key: Some("left".into()),
                }])
                .unwrap();
        });
        let cursor = field.with(|field| field.secret.cursor);
        app.press("left");
        assert_eq!(field.with(|field| field.secret.cursor), cursor);
        app.press("ctrl+b");
        assert!(field.with(|field| field.secret.cursor) < cursor);
        app.press("backspace");
        assert_eq!(field.with(|field| field.secret.text.chars().count()), 2);
        assert!(!app.render().text().contains("a🧪b"));
        app.press("ctrl+a");
        app.press("delete");
        assert!(field.with(|field| field.secret.text.is_empty()));
    }

    #[test]
    fn secret_release_events_do_not_insert_and_paste_is_not_key_simulation() {
        let app = TestApp::new(40, 5);
        let field = Custom::new(
            &app,
            SecretField::new(Rc::new(Cell::new(true)), app.theme(), "Secret")
                .with_app_instance(app.instance_id()),
        )
        .height(1)
        .focusable(true);
        app.root().add(&field);
        field.focus();
        app.paste("ctrl+a\nCtrl+U");
        assert_eq!(field.with(|field| field.secret.text.chars().count()), 12);
        assert!(!field.with(|field| field.secret.selected));
    }
}

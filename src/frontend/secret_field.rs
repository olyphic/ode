//! Masked secrets never enter native text buffers, selections, or scene content.
use std::cell::Cell;
use std::rc::Rc;

use opentui::prelude::*;
use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroize;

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

/// Secret text stays outside the native text/edit buffers, selection, clipboard, and scene.
pub(super) struct SecretField {
    pub(super) secret: Secret,
    enabled: Rc<Cell<bool>>,
    pub(super) focused: bool,
    pub(super) theme: Theme,
    placeholder: String,
}

impl Component for SecretField {
    fn paint(&self, painter: &mut Painter<'_>) {
        let width = painter.width() as usize;
        let length = self.secret.text.graphemes(true).count();
        let cursor = self.secret.text[..self.secret.cursor].graphemes(true).count();
        let offset = cursor.saturating_sub(width.saturating_sub(1));
        let text = if length == 0 {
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
    }

    fn key(&mut self, _cx: &mut Cx<'_>, key: &KeyEvent) -> bool {
        if !self.enabled.get() {
            return false;
        }
        if key.matches("ctrl+a") {
            self.secret.selected = true;
        } else if key.matches("ctrl+u") {
            self.secret.take().zeroize();
        } else {
            match key.code {
                KeyCode::Char(character)
                    if !key.modifiers.contains(Modifiers::CTRL) &&
                        !key.modifiers.contains(Modifiers::ALT) &&
                        !key.modifiers.contains(Modifiers::SUPER) =>
                {
                    self.secret.insert(&character.to_string())
                },
                KeyCode::Backspace => {
                    if self.secret.selected {
                        self.secret.take().zeroize();
                    } else {
                        let start = self.secret.left();
                        self.secret.text.replace_range(start..self.secret.cursor, "");
                        self.secret.cursor = start;
                    }
                },
                KeyCode::Delete => {
                    if self.secret.selected {
                        self.secret.take().zeroize();
                    } else {
                        let end = self.secret.right();
                        self.secret.text.replace_range(self.secret.cursor..end, "");
                    }
                },
                KeyCode::Left => {
                    self.secret.cursor = self.secret.left();
                    self.secret.selected = false;
                },
                KeyCode::Right => {
                    self.secret.cursor = self.secret.right();
                    self.secret.selected = false;
                },
                KeyCode::Home => {
                    self.secret.cursor = 0;
                    self.secret.selected = false;
                },
                KeyCode::End => {
                    self.secret.cursor = self.secret.text.len();
                    self.secret.selected = false;
                },
                _ => return false,
            }
        }
        true
    }

    fn paste(&mut self, _cx: &mut Cx<'_>, text: &str) -> bool {
        if self.enabled.get() {
            self.secret.insert(text);
        }
        true
    }
}

impl SecretField {
    pub(super) fn new(enabled: Rc<Cell<bool>>, theme: Theme, placeholder: &str) -> Self {
        Self {
            secret: Secret::default(),
            enabled,
            focused: false,
            theme,
            placeholder: placeholder.into(),
        }
    }
    pub(super) fn clear(&mut self) {
        self.secret.take().zeroize();
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

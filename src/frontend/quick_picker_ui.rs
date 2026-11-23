//! Compact, top-anchored quick input shared by command discovery and room selection.
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::*;

fn width(terminal: u16) -> u16 {
    terminal.saturating_sub(4).clamp(1, 74)
}

fn clipped(text: &str, cells: usize) -> String {
    if text.width() <= cells {
        return text.into();
    }
    if cells == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut used = 0;
    for grapheme in text.graphemes(true) {
        if used + grapheme.width() > cells - 1 {
            break;
        }
        used += grapheme.width();
        result.push_str(grapheme);
    }
    result.push('…');
    result
}

pub(super) fn option_label(title: &str, shortcut: Option<&str>, terminal: u16) -> String {
    // Border, padding, the Select's leading inset, and its scroll indicator.
    let cells = usize::from(width(terminal).saturating_sub(6));
    if let Some(key) = shortcut.filter(|key| key.width() + 4 < cells) {
        let name = clipped(title, cells - key.width() - 2);
        format!("{name}{}{key}", " ".repeat(cells - name.width() - key.width()))
    } else {
        clipped(title, cells)
    }
}

impl ClientUi {
    pub(super) fn mount_quick_picker(&self, app: &App, quick: bool) {
        self.modal.clear();
        self.modal_input_row.clear();
        self.modal_title
            .grow(0.0)
            .shrink(if quick { 1.0 } else { 0.0 })
            .max_width(if quick {
                (width(app.size().0) / 3).max(8)
            } else {
                app.size().0
            })
            .fg(if quick {
                app.theme().muted
            } else {
                app.theme().foreground
            })
            .attributes(if quick {
                Attributes::from_bits(0)
            } else {
                Attributes::BOLD
            });
        self.modal_buttons.visible(!quick);
        if quick {
            self.modal_input_row
                .add(&self.quick_prompt)
                .add(&self.modal_input)
                .add(&self.modal_title);
            self.backdrop.bg(Color::TRANSPARENT);
            self.quick_prompt
                .set_text(">")
                .focusable(false)
                .mouse_pointer(MousePointer::DEFAULT);
        } else {
            self.modal.add(&self.modal_title);
            self.modal_input_row.add(&self.modal_input).add(&self.upload_browse);
            self.backdrop.bg(Color::rgba(0, 0, 0, 100));
        }
        self.modal
            .add(&self.modal_input_row)
            .add(&self.modal_list)
            .add(&self.modal_body)
            .add(&self.modal_buttons);
    }

    pub(super) fn layout_quick_picker(&self, app: &App) {
        let (columns, rows) = app.size();
        let width = width(columns);
        let top = if rows >= 10 { 2 } else { u16::from(rows >= 5) };
        let border = rows >= 4 && width >= 6;
        let count = self.modal_list.option_count().clamp(1, 7) as u16;
        let height = (1 + count + 2 * u16::from(border)).min(rows.saturating_sub(top + 1).max(1));
        dialog::apply_geometry(&self.modal, columns, dialog::Geometry {
            width,
            height,
            left: columns.saturating_sub(width) / 2,
            top,
            padding_x: u16::from(width >= 6),
            padding_y: 0,
            gap: 0,
            border,
        });
    }

    pub(super) fn finish_quick_picker(&self, app: &App, empty: &str) {
        let no_results = self.modal_list.option_count() == 0;
        self.modal_list.visible(!no_results);
        self.modal_body.visible(no_results);
        if no_results {
            self.modal_body.clear().add(&Text::new(app, empty).fg(app.theme().muted));
        }
        let mut controls = Vec::new();
        if self.quick_prompt.is_focusable() {
            controls.push(self.quick_prompt.as_any());
        }
        controls.push(self.modal_input.as_any());
        if !no_results {
            controls.push(self.modal_list.as_any());
        }
        *self.dialog_controls.borrow_mut() = controls;
        self.layout_quick_picker(app);
    }
}

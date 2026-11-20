//! Shared compact dialog structure, geometry, and safe restoration of invoking focus.
use opentui::prelude::*;
use opentui::widget::WeakWidget;

use super::components;

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub max_width: u16,
    /// Desired rows occupied by inputs/list/body, excluding the title and footer.
    pub content_rows: u16,
    pub sections: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Geometry {
    pub width: u16,
    pub height: u16,
    pub left: u16,
    pub top: u16,
    pub padding_x: u16,
    pub padding_y: u16,
    pub gap: u16,
    pub border: bool,
}

impl Layout {
    pub fn geometry(self, width: u16, height: u16) -> Geometry {
        let modal_width = width
            .saturating_sub(if width >= 8 { 4 } else { 0 })
            .min(self.max_width)
            .max(1);
        let padding_x = if modal_width < 34 { 1 } else { 2 };
        let padding_y = u16::from(height >= 12);
        let gap = u16::from(height >= 10);
        let border = height >= 5;
        let preferred = self.content_rows +
            2 +
            gap * self.sections.saturating_sub(1) +
            padding_y * 2 +
            u16::from(border) * 2;
        let available = height.saturating_sub(if height >= 8 { 2 } else { 0 }).max(1);
        let modal_height = preferred.min(available).max(1);
        Geometry {
            width: modal_width,
            height: modal_height,
            left: width.saturating_sub(modal_width) / 2,
            top: height.saturating_sub(modal_height) / 3,
            padding_x,
            padding_y,
            gap,
            border,
        }
    }
}

pub(super) struct Shell {
    pub root: View,
    pub title: Text,
    pub input: Input,
    pub input_row: View,
    pub list: Select,
    pub body: ScrollBox,
    pub footer: View,
}

impl Shell {
    pub fn new(app: &App) -> Self {
        let title = Text::new(app, "Command palette")
            .height(1)
            .shrink(0.0)
            .bold()
            .fg(app.theme().foreground);
        let input = Input::new(app)
            .placeholder("Search commands and rooms…")
            .height(1)
            .shrink(0.0);
        let input_row = View::new(app)
            .row()
            .height(1)
            .shrink(0.0)
            .gap(1)
            .child(&input.grow(1.0).min_width(0));
        let list = Select::new(app).grow(1.0).min_height(0).show_description(true);
        let body = ScrollBox::new(app)
            .grow(1.0)
            .min_height(0)
            .content_padding(0)
            .content_gap(1)
            .visible(false);
        let footer = View::new(app).row().gap(2).height(1).shrink(0.0).justify(Justify::End);
        let root = View::new(app)
            .absolute()
            .z_index(10)
            .border(BorderStyle::Rounded)
            .border_color(app.theme().border)
            .padding_x(2)
            .padding_y(1)
            .gap(1)
            .bg(components::surface(&app.theme()))
            .visible(false)
            .child(&title)
            .child(&input_row)
            .child(&list)
            .child(&body)
            .child(&footer);
        Self { root, title, input, input_row, list, body, footer }
    }
}

pub(super) fn apply_geometry(root: &View, terminal_width: u16, geometry: Geometry) {
    root.position(Edge::Left, geometry.left)
        .position(Edge::Right, terminal_width.saturating_sub(geometry.left + geometry.width))
        .position(Edge::Top, geometry.top)
        .height(geometry.height)
        .padding_x(geometry.padding_x)
        .padding_y(geometry.padding_y)
        .gap(geometry.gap)
        .border_sides(if geometry.border {
            Sides::ALL
        } else {
            Sides::NONE
        });
}

pub(super) fn is_attached(app: &App, widget: &impl Widget) -> bool {
    let mut parent = Some(widget.as_any());
    while let Some(current) = parent {
        if current.id() == app.root().id() {
            return true;
        }
        parent = current.parent();
    }
    false
}

pub(super) fn restore_focus(app: &App, saved: Option<WeakWidget>, fallback: &impl Widget) {
    if let Some(widget) = saved.and_then(|widget| widget.upgrade()) &&
        widget.is_shown() &&
        widget.is_focusable() &&
        is_attached(app, &widget)
    {
        widget.focus();
        return;
    }
    fallback.focus();
}

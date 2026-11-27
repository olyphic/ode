//! Terminal-native appearance with explicit light and dark overrides.
//!
//! Auto keeps ANSI/default intent for ordinary colors and uses a distinct reported cursor color
//! for its accent. Palette refreshes update derived pixels and accent styles while the app runs.
//! This also works over SSH without querying the appearance of the machine hosting ode.

use opentui::app::{App, AppOptions};
use opentui::style::{Color, Intent};
use opentui::theme::Theme;

/// Resolve a palette snapshot for pixels and contrast calculations. Keep ordinary widget colors
/// indexed so their ANSI output continues to follow the terminal directly.
pub(super) fn color_snapshot(app: &App, color: Color) -> Color {
    match color.intent() {
        Intent::Indexed(index) => {
            app.palette()
                .and_then(|palette| palette.colors.get(index as usize).copied().flatten())
                .map(|snapshot| snapshot.with_alpha(color.a))
                .unwrap_or(color)
        },
        _ => color,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    Auto,
    Light,
    Dark,
}

impl Appearance {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Follow terminal",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

/// Query the terminal's own palette while retaining its default colors in the rendered output.
///
/// Both detected brightness modes use the terminal palette. A light terminal therefore keeps its
/// own light background instead of receiving a hardcoded theme. The palette query also supplies
/// native rendering with accurate color snapshots when it needs to blend colors.
pub fn options() -> AppOptions {
    AppOptions {
        theme: theme(Appearance::Auto),
        light_theme: Some(theme(Appearance::Auto)),
        palette_size: 16,
        exit_on_ctrl_c: false,
        tab_focus: false,
        suspend_on_ctrl_z: false,
        title: Some("ode".into()),
        ..AppOptions::default()
    }
}

/// Read startup colors before widgets capture their initial styles.
pub fn new_app() -> opentui::Result<App> {
    let app = App::new(options())?;
    apply(&app, super::preference_profiles::appearance());
    // A newly attached terminal may not answer the synchronous startup probe in time. Retry
    // once after the event loop starts, when native output and all recoloring handlers are ready.
    app.set_timeout(std::time::Duration::ZERO, |cx| cx.refresh_palette());
    Ok(app)
}

pub fn theme(appearance: Appearance) -> Theme {
    match appearance {
        Appearance::Auto => Theme::terminal(),
        Appearance::Light => Theme::light(),
        Appearance::Dark => Theme::dark(),
    }
}

/// Update the app's colors. The caller must also recolor or rebuild existing widgets: OpenTUI
/// widgets capture their theme at creation time.
pub fn apply(app: &App, appearance: Appearance) {
    let mut colors = theme(appearance);
    if appearance == Appearance::Auto &&
        let Some(palette) = app.palette() &&
        let Some(cursor) = palette.cursor
    {
        // Keep editors on the detected cursor color too; native rendering otherwise installs
        // DEFAULT_FOREGROUND as an explicit RGB cursor override (often white).
        colors.cursor = cursor;
        let different =
            |other: Color| (cursor.r, cursor.g, cursor.b) != (other.r, other.g, other.b);
        // There is no portable terminal "accent" query. The cursor is the theme accent in Rex
        // and many terminal themes; a foreground/background-colored cursor supplies no accent.
        if cursor.a != 0 &&
            palette.foreground.is_none_or(different) &&
            palette.background.is_none_or(different)
        {
            colors.accent = cursor;
            colors.focus = cursor;
        }
    }
    app.set_theme(colors);
}

/// Login has no appearance override; preserve explicit themes supplied by embedding callers.
pub(super) fn refresh_auto(app: &App) {
    if app.theme().foreground.intent() == Intent::Default {
        apply(app, Appearance::Auto);
    }
}

#[cfg(test)]
mod tests {
    use opentui::prelude::{Event, ThemeMode};
    use opentui::style::{Color, Intent};
    use opentui::testing::TestApp;

    use super::*;

    fn luminance(color: Color) -> f64 {
        let linear = |channel: u8| {
            let channel = f64::from(channel) / 255.0;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    }

    fn contrast(a: Color, b: Color) -> f64 {
        let a = luminance(a);
        let b = luminance(b);
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn auto_keeps_terminal_color_intent_and_does_not_paint_a_fixed_background() {
        let auto = theme(Appearance::Auto);
        assert_eq!(auto.foreground.intent(), Intent::Default);
        assert_eq!(auto.cursor.intent(), Intent::Default);
        for background in [
            auto.background,
            auto.surface,
            auto.input_bg,
            auto.input_focused_bg,
        ] {
            assert_eq!(background.a, 0);
        }
        for accent in [
            auto.accent,
            auto.focus,
            auto.border,
            auto.success,
            auto.warning,
            auto.error,
        ] {
            assert!(matches!(accent.intent(), Intent::Indexed(_)));
        }
    }

    #[test]
    fn returning_to_auto_after_an_override_still_follows_a_light_terminal() {
        let app = TestApp::with_options(20, 4, options());
        apply(&app, Appearance::Dark);
        app.event(Event::ThemeMode(ThemeMode::Light));
        apply(&app, Appearance::Auto);
        assert_eq!(app.theme_mode(), Some(ThemeMode::Light));
        assert_eq!(app.theme(), Theme::terminal());
        assert_eq!(app.options().palette_size, 16);
        assert_eq!(app.options().light_theme, Some(Theme::terminal()));
    }

    #[test]
    fn explicit_themes_keep_body_and_selected_text_readable() {
        for appearance in [Appearance::Light, Appearance::Dark] {
            let theme = theme(appearance);
            for (foreground, background) in [
                (theme.foreground, theme.background),
                (theme.foreground, theme.input_bg),
                (theme.selection_fg, theme.selection_bg),
                (theme.highlight_fg, theme.highlight_bg),
            ] {
                assert!(
                    contrast(foreground, background) >= 4.5,
                    "{appearance:?} text contrast is too low"
                );
            }
        }
    }

    #[test]
    fn auto_uses_a_distinct_reported_cursor_as_accent_and_preserves_explicit_overrides() {
        use opentui::input::OscColor;
        let app = TestApp::with_options(20, 4, options());
        let foreground = Color::hex(0x333331);
        let background = Color::hex(0xf2f2f0);
        for cursor in [
            Color::hex(0xb3402e),
            Color::hex(0x6182ab),
            foreground,
            background,
        ] {
            app.refresh_palette();
            for index in 0..16 {
                app.event(Event::Color(OscColor::Palette(index, Color::indexed(index))));
            }
            app.event(Event::Color(OscColor::Foreground(foreground)));
            app.event(Event::Color(OscColor::Background(background)));
            app.event(Event::Color(OscColor::Cursor(cursor)));
            apply(&app, Appearance::Auto);
            let expected = if cursor == foreground || cursor == background {
                Color::CYAN
            } else {
                cursor
            };
            assert_eq!(app.theme().accent, expected);
            assert_eq!(app.theme().cursor, cursor);
            assert_eq!(app.theme().foreground.intent(), Intent::Default);
            assert_eq!(app.theme().background.a, 0);
            if expected == cursor {
                assert_eq!(app.theme().focus, cursor);
            }
            for appearance in [Appearance::Light, Appearance::Dark] {
                apply(&app, appearance);
                refresh_auto(&app);
                assert_eq!(app.theme(), theme(appearance));
            }
        }
    }
}

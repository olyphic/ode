//! Terminal-native appearance with explicit light and dark overrides.
//!
//! Auto keeps ANSI/default color intent instead of copying RGB snapshots. The terminal can then
//! change its palette while the app is running, including when it follows the OS appearance.
//! This also works over SSH without querying the appearance of the machine hosting ode.

use opentui::app::{App, AppOptions};
use opentui::theme::Theme;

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
        title: Some("ode".into()),
        ..AppOptions::default()
    }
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
    app.set_theme(theme(appearance));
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
}

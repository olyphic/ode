//! Terminal-native appearance with explicit light and dark overrides.
//!
//! Auto keeps terminal foreground/background intent and ANSI semantic colors. The accent is
//! ANSI cyan unless configured explicitly; secondary surfaces derive from the terminal background.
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
        // Windows replies arrive as chunked console records. Keep one parser for each
        // full query/reply stream instead of dropping a preflight parser mid-response.
        defer_startup_color_queries: cfg!(windows),
        exit_on_ctrl_c: false,
        tab_focus: false,
        suspend_on_ctrl_z: false,
        title: Some("ode".into()),
        ..AppOptions::default()
    }
}

/// Arrange terminal colors before rendering and refresh them through the running input parser.
pub fn new_app() -> opentui::Result<App> {
    let app = App::new(options())?;
    apply(&app, super::preference_profiles::appearance());
    // Windows defers its first query until the persistent parser owns terminal input. Other
    // terminals retry here if the synchronous probe was late. Recoloring handlers are ready.
    app.set_timeout(std::time::Duration::ZERO, |cx| cx.refresh_palette());
    Ok(app)
}

pub fn theme(appearance: Appearance) -> Theme {
    match appearance {
        Appearance::Auto => Theme { focus: Color::CYAN, ..Theme::terminal() },
        Appearance::Light => Theme::light(),
        Appearance::Dark => Theme::dark(),
    }
}

/// Update the app's colors. The caller must also recolor or rebuild existing widgets: OpenTUI
/// widgets capture their theme at creation time.
pub fn apply(app: &App, appearance: Appearance) {
    let mut colors = theme(appearance);
    if appearance == Appearance::Auto &&
        let Some(palette) = app.palette()
    {
        // Cursor color belongs to editors; it does not identify a terminal theme's accent.
        if let Some(cursor) = palette.cursor {
            colors.cursor = cursor;
        }
        if let Some(background) = palette.background {
            let background = Color::rgb(background.r, background.g, background.b);
            let edge = if opentui::theme::ThemeMode::from_background(background) ==
                opentui::theme::ThemeMode::Dark
            {
                Color::rgb(255, 255, 255)
            } else {
                Color::rgb(0, 0, 0)
            };
            // Subtle raised surfaces follow the actual terminal background, including tinted
            // schemes. The main canvas and editors retain their transparent/default intent.
            let foreground = palette.foreground.map(|color| Color::rgb(color.r, color.g, color.b));
            colors.surface = readable_surface(background, foreground, edge, 0.07);
            colors.highlight_bg = readable_surface(background, foreground, edge, 0.10);
            colors.selection_bg = readable_surface(background, foreground, edge, 0.20);
            colors.highlight_fg = colors.foreground;
            colors.selection_fg = colors.foreground;
            colors.border = blend(background, edge, 0.28);
            colors.track = colors.surface;
            colors.thumb = colors.border;
            if let Some(foreground) = palette.foreground {
                let foreground = Color::rgb(foreground.r, foreground.g, foreground.b);
                let muted = blend(background, foreground, 0.65);
                colors.muted = if contrast(muted, background) >= 4.5 &&
                    contrast(muted, colors.surface) >= 4.5
                {
                    muted
                } else {
                    foreground
                };
            }
        }
    }
    if let Some(accent) = crate::profile_settings::accent() {
        let accent = match accent {
            crate::config::AccentColor::Ansi(index) => Color::indexed(index),
            crate::config::AccentColor::Rgb(r, g, b) => Color::rgb(r, g, b),
            crate::config::AccentColor::Terminal => colors.accent,
        };
        colors.accent = accent;
        colors.focus = accent;
    }
    tracing::debug!(
        ?appearance,
        palette = ?app.palette(),
        accent = ?colors.accent,
        surface = ?colors.surface,
        "Resolved terminal appearance"
    );
    app.set_theme(colors);
}

fn blend(background: Color, foreground: Color, amount: f64) -> Color {
    let channel =
        |bg: u8, fg: u8| (f64::from(bg) * (1.0 - amount) + f64::from(fg) * amount).round() as u8;
    Color::rgb(
        channel(background.r, foreground.r),
        channel(background.g, foreground.g),
        channel(background.b, foreground.b),
    )
}

/// Never reduce the terminal's known text contrast below AA (or its existing lower ratio).
/// With no foreground report, retain the known canvas rather than guessing text readability.
fn readable_surface(
    background: Color,
    foreground: Option<Color>,
    edge: Color,
    mut amount: f64,
) -> Color {
    let Some(foreground) = foreground else {
        return background;
    };
    let minimum = contrast(foreground, background).min(4.5);
    for _ in 0..8 {
        let candidate = blend(background, edge, amount);
        if contrast(foreground, candidate) >= minimum {
            return candidate;
        }
        amount *= 0.5;
    }
    background
}

fn luminance(color: Color) -> f64 {
    let linear = |channel: u8| {
        let value = f64::from(channel) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

fn contrast(a: Color, b: Color) -> f64 {
    let a = luminance(a);
    let b = luminance(b);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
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

    #[test]
    fn windows_defers_startup_queries_without_disabling_palette_refresh() {
        let options = options();
        assert_eq!(options.defer_startup_color_queries, cfg!(windows));
        assert_eq!(options.palette_size, 16);
        assert_eq!(options.light_theme, Some(theme(Appearance::Auto)));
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
        assert_eq!(app.theme(), theme(Appearance::Auto));
        assert_eq!(app.options().palette_size, 16);
        assert_eq!(app.options().light_theme, Some(theme(Appearance::Auto)));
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
    fn auto_uses_ansi_cyan_independent_of_cursor_and_preserves_explicit_themes() {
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
            assert_eq!(app.theme().accent, Color::CYAN);
            assert_eq!(app.theme().focus, Color::CYAN);
            assert_eq!(app.theme().cursor, cursor);
            assert_eq!(app.theme().foreground.intent(), Intent::Default);
            assert_eq!(app.theme().background.a, 0);
            assert_eq!(app.theme().input_bg.a, 0);
            assert_eq!(app.theme().surface.intent(), Intent::Rgb);
            assert_ne!(app.theme().surface, background);
            assert!(contrast(app.theme().muted, background) >= 4.5);
            for appearance in [Appearance::Light, Appearance::Dark] {
                apply(&app, appearance);
                refresh_auto(&app);
                assert_eq!(app.theme(), theme(appearance));
            }
        }
    }
    #[test]
    fn accent_override_survives_palette_updates_and_resets_to_terminal_default() {
        use opentui::input::OscColor;

        use crate::config::{AccentColor, AppearanceSettings, Tunables};
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                crate::profile_settings::clear();
            }
        }
        let _reset = Reset;
        let app = TestApp::with_options(30, 6, options());
        let set = |accent| {
            crate::profile_settings::activate(
                std::path::Path::new("accent-test.lua"),
                "test",
                &Tunables {
                    appearance: Some(AppearanceSettings { accent: Some(accent) }),
                    ..Default::default()
                },
            )
        };
        for accent in [AccentColor::Rgb(189, 147, 249), AccentColor::Ansi(4)] {
            set(accent);
            for mode in [Appearance::Auto, Appearance::Light, Appearance::Dark] {
                apply(&app, mode);
                let expected = match accent {
                    AccentColor::Rgb(r, g, b) => Color::rgb(r, g, b),
                    AccentColor::Ansi(index) => Color::indexed(index),
                    AccentColor::Terminal => unreachable!(),
                };
                assert_eq!(app.theme().accent, expected);
                assert_eq!(app.theme().focus, expected);
            }
            app.refresh_palette();
            app.event(Event::Color(OscColor::Background(Color::rgb(18, 25, 35))));
            app.event(Event::Color(OscColor::Cursor(Color::rgb(255, 80, 50))));
            app.advance(std::time::Duration::from_secs(2));
            apply(&app, Appearance::Auto);
            assert_eq!(app.theme().accent.intent(), match accent {
                AccentColor::Ansi(index) => Intent::Indexed(index),
                _ => Intent::Rgb,
            });
        }
        set(AccentColor::Terminal);
        apply(&app, Appearance::Auto);
        assert_eq!(app.theme().accent, Color::CYAN);
        assert_eq!(app.theme().focus, Color::CYAN);
    }

    #[test]
    fn terminal_surfaces_follow_dark_light_and_tinted_backgrounds() {
        use opentui::input::OscColor;
        for (background, foreground) in [
            (Color::rgb(0, 0, 0), Color::rgb(235, 235, 235)),
            (Color::rgb(250, 248, 244), Color::rgb(30, 30, 30)),
            (Color::rgb(24, 32, 53), Color::rgb(210, 223, 245)),
        ] {
            let app = TestApp::with_options(30, 6, options());
            app.refresh_palette();
            app.event(Event::Color(OscColor::Background(background)));
            app.event(Event::Color(OscColor::Foreground(foreground)));
            app.advance(std::time::Duration::from_secs(2));
            apply(&app, Appearance::Auto);
            let theme = app.theme();
            assert_eq!(theme.background.a, 0);
            assert_eq!(theme.foreground.intent(), Intent::Default);
            assert_ne!(theme.surface, background);
            assert_ne!(theme.surface, theme.highlight_bg);
            assert!(contrast(theme.muted, background) >= 4.5);
            assert_eq!(theme.accent, Color::CYAN);
        }
    }
    #[test]
    fn derived_surfaces_preserve_medium_tone_and_partial_palette_contrast() {
        for (background, foreground) in [
            (Color::hex(0x6e6e6e), Color::hex(0xffffff)),
            (Color::hex(0x728080), Color::hex(0x000000)),
            (Color::hex(0x6b6b80), Color::hex(0xffffff)),
        ] {
            let edge = if opentui::theme::ThemeMode::from_background(background) ==
                opentui::theme::ThemeMode::Dark
            {
                Color::hex(0xffffff)
            } else {
                Color::hex(0x000000)
            };
            for amount in [0.07, 0.10, 0.20] {
                let surface = readable_surface(background, Some(foreground), edge, amount);
                assert!(contrast(foreground, surface) >= contrast(foreground, background).min(4.5));
                assert_eq!(readable_surface(background, None, edge, amount), background);
            }
        }
    }
}

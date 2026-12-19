//! Process-wide live preference values; no account identities or native UI state.
use std::cell::RefCell;
use std::path::{Path, PathBuf};
#[cfg(not(test))]
use std::sync::{OnceLock, RwLock};

use crate::config::{TunableValues, Tunables};

thread_local! {
    static CACHE: RefCell<Option<(String, PathBuf, crate::lua_config::Evaluated)>> = const { RefCell::new(None) };
    static SELECTED: RefCell<Option<(PathBuf, String)>> = const { RefCell::new(None) };
    // Each Rust test owns its UI/configuration on its own thread. A fixture on
    // another test thread must not activate or clear this test's preferences.
    #[cfg(test)]
    static TEST_LIVE: RefCell<Option<Tunables>> = const { RefCell::new(None) };
}

#[cfg(not(test))]
fn live() -> &'static RwLock<Option<Tunables>> {
    static LIVE: OnceLock<RwLock<Option<Tunables>>> = OnceLock::new();
    LIVE.get_or_init(|| RwLock::new(None))
}

fn with_live<T>(read: impl FnOnce(Option<&Tunables>) -> T) -> T {
    #[cfg(test)]
    {
        TEST_LIVE.with_borrow(|settings| read(settings.as_ref()))
    }
    #[cfg(not(test))]
    {
        let settings = live().read().expect("profile preferences lock");
        read(settings.as_ref())
    }
}

fn replace_live(settings: Option<Tunables>) {
    #[cfg(test)]
    TEST_LIVE.with_borrow_mut(|current| *current = settings);
    #[cfg(not(test))]
    {
        *live().write().expect("profile preferences lock") = settings;
    }
}

pub(crate) fn cached_location(identity: &str) -> Option<(PathBuf, crate::lua_config::Evaluated)> {
    CACHE.with_borrow(|cached| {
        cached
            .as_ref()
            .filter(|(key, _, _)| key == identity)
            .map(|(_, path, value)| (path.clone(), value.clone()))
    })
}

pub(crate) fn selected_for(path: &Path) -> Option<String> {
    SELECTED.with_borrow(|selected| {
        selected
            .as_ref()
            .filter(|(source, _)| source == path)
            .map(|(_, id)| id.clone())
    })
}

pub(crate) fn remember_evaluation(
    identity: &str,
    path: &Path,
    evaluated: &crate::lua_config::Evaluated,
) {
    CACHE.with_borrow_mut(|cached| {
        *cached = Some((identity.to_owned(), path.to_owned(), evaluated.clone()))
    });
}

pub(crate) fn activate(path: &Path, id: &str, settings: &Tunables) {
    replace_live(Some(settings.clone()));
    SELECTED.with_borrow_mut(|selected| *selected = Some((path.to_owned(), id.to_owned())));
}

pub(crate) fn apply(values: &mut TunableValues) {
    with_live(|settings| {
        let Some(settings) = settings else { return };
        // Apply the complete selected profile, including built-in values for omissions.
        // Process policy and account-owned data continue to come from the account.
        let profile = settings.clone().values();
        values.default_markup = profile.default_markup;
        values.typing_notice_send = profile.typing_notice_send;
        values.typing_notice_display = profile.typing_notice_display;
        values.read_receipt_send = profile.read_receipt_send;
        values.read_receipt_display = profile.read_receipt_display;
        values.username_display = profile.username_display;
        values.notifications = profile.notifications;
        values.navigation = profile.navigation;
        values.appearance = profile.appearance;
    });
}

/// Current notification preferences without retaining account settings or its vault.
pub(crate) fn notifications(base: &crate::config::Notifications) -> crate::config::Notifications {
    with_live(|settings| {
        settings.map_or_else(
            || base.clone(),
            |settings| settings.notifications.clone().unwrap_or_default().values(),
        )
    })
}

/// Live accent override; omission and explicit terminal reset use the theme default.
pub(crate) fn accent() -> Option<crate::config::AccentColor> {
    with_live(|settings| {
        settings
            .and_then(|settings| settings.appearance.as_ref())
            .and_then(|settings| settings.accent)
            .filter(|accent| *accent != crate::config::AccentColor::Terminal)
    })
}

/// Live profile scroll distance; absence means compute half of the current viewport.
pub(crate) fn navigation_scroll_lines() -> Option<i64> {
    with_live(|settings| {
        settings
            .and_then(|settings| settings.navigation.as_ref())
            .and_then(|settings| settings.scroll_lines)
            .and_then(|value| value.lines())
    })
}

#[cfg(test)]
pub(crate) fn clear() {
    replace_live(None);
    CACHE.with_borrow_mut(|value| *value = None);
    SELECTED.with_borrow_mut(|value| *value = None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_accent_switches_and_terminal_restores_default() {
        let custom: Tunables =
            serde_json::from_value(serde_json::json!({"appearance":{"accent":"#123456"}})).unwrap();
        activate(Path::new("accent.lua"), "custom", &custom);
        assert_eq!(accent(), Some(crate::config::AccentColor::Rgb(18, 52, 86)));
        let mut values = TunableValues::default();
        apply(&mut values);
        assert_eq!(values.appearance.accent, crate::config::AccentColor::Rgb(18, 52, 86));
        let reset: Tunables =
            serde_json::from_value(serde_json::json!({"appearance":{"accent":"terminal"}}))
                .unwrap();
        activate(Path::new("accent.lua"), "reset", &reset);
        assert_eq!(accent(), None);
        activate(Path::new("accent.lua"), "omitted", &Tunables::default());
        assert_eq!(accent(), None);
        clear();
    }

    #[test]
    fn another_test_thread_cannot_replace_or_clear_live_preferences() {
        let short: Tunables =
            serde_json::from_value(serde_json::json!({"navigation":{"scroll_lines":3}})).unwrap();
        activate(Path::new("parent-test.lua"), "short", &short);
        std::thread::spawn(|| {
            assert_eq!(navigation_scroll_lines(), None);
            let long: Tunables =
                serde_json::from_value(serde_json::json!({"navigation":{"scroll_lines":7}}))
                    .unwrap();
            activate(Path::new("other-test.lua"), "long", &long);
            assert_eq!(navigation_scroll_lines(), Some(7));
            clear();
            assert_eq!(navigation_scroll_lines(), None);
        })
        .join()
        .unwrap();
        // This was None with the process-wide test LIVE after the other fixture's clear().
        assert_eq!(navigation_scroll_lines(), Some(3));
        clear();
    }

    #[test]
    fn live_profile_replaces_preferences_without_changing_process_policy() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                clear();
            }
        }
        let _reset = Reset;
        let mut account = Tunables {
            request_timeout: Some(321),
            typing_notice_send: Some(true),
            ..Default::default()
        }
        .values();
        let profile: Tunables=serde_json::from_value(serde_json::json!({"default_markup":"plaintext","typing_notice_send":false,"read_receipt_send":false,"notifications":{"enabled":true,"show_message":false},"navigation":{"scroll_lines":10}})).unwrap();
        activate(Path::new("fixture.lua"), "quiet", &profile);
        apply(&mut account);
        assert_eq!(account.request_timeout, 321);
        assert_eq!(account.default_markup, crate::config::MarkupFormat::Plaintext);
        assert!(!account.typing_notice_send);
        assert!(!account.read_receipt_send);
        assert!(account.notifications.enabled);
        assert!(!account.notifications.show_message);
        assert_eq!(navigation_scroll_lines(), Some(10));
        assert_eq!(account.navigation.scroll_lines.lines(), Some(10));
        let automatic: Tunables =
            serde_json::from_value(serde_json::json!({"navigation":{"scroll_lines":"auto"}}))
                .unwrap();
        activate(Path::new("fixture.lua"), "adaptive", &automatic);
        apply(&mut account);
        assert_eq!(navigation_scroll_lines(), None);
        assert_eq!(account.navigation.scroll_lines.lines(), None);
        activate(Path::new("fixture.lua"), "default", &Tunables::default());
        apply(&mut account);
        assert!(account.typing_notice_send);
        assert!(account.read_receipt_send);
        assert_eq!(account.default_markup, crate::config::MarkupFormat::Markdown);
        assert_eq!(account.request_timeout, 321);
        clear();
        assert_eq!(navigation_scroll_lines(), None);
    }
}

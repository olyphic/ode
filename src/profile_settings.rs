//! Process-wide live preference values; no account identities or native UI state.
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use crate::config::{TunableValues, Tunables};

thread_local! {
    static CACHE: RefCell<Option<(String, PathBuf, crate::lua_config::Evaluated)>> = const { RefCell::new(None) };
    static SELECTED: RefCell<Option<(PathBuf, String)>> = const { RefCell::new(None) };
}

fn live() -> &'static RwLock<Option<Tunables>> {
    static LIVE: OnceLock<RwLock<Option<Tunables>>> = OnceLock::new();
    LIVE.get_or_init(|| RwLock::new(None))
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
    *live().write().expect("profile preferences lock") = Some(settings.clone());
    SELECTED.with_borrow_mut(|selected| *selected = Some((path.to_owned(), id.to_owned())));
}

pub(crate) fn apply(values: &mut TunableValues) {
    let lock = live().read().expect("profile preferences lock");
    let Some(settings) = lock.as_ref() else {
        return;
    };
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
}

/// Live profile scroll distance; absence means compute half of the current viewport.
pub(crate) fn navigation_scroll_lines() -> Option<i64> {
    live()
        .read()
        .expect("profile preferences lock")
        .as_ref()
        .and_then(|settings| settings.navigation.as_ref())
        .and_then(|settings| settings.scroll_lines)
        .and_then(|value| value.lines())
}

#[cfg(test)]
pub(crate) fn clear() {
    *live().write().unwrap() = None;
    CACHE.with_borrow_mut(|value| *value = None);
    SELECTED.with_borrow_mut(|value| *value = None);
}

#[cfg(test)]
mod tests {
    use super::*;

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

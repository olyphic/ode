//! Native sign-in interaction tests. No test starts a network authentication request.
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use clap::Parser;
use opentui::testing::TestApp;

use super::*;

struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new(accounts: bool) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir().join(format!(
            "ode-login-widgets-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("ode")).unwrap();
        if accounts {
            let source = format!(
                "default_profile = 'first'\n[profiles.first]\nuser_id = '@alice:example.org'\n[profiles.second]\nuser_id = '@bob:example.net'\nurl = 'https://matrix.example.net/subpath'\n[dirs]\ncache = {:?}\ndata = {:?}\ndownloads = {:?}\n",
                base.join("cache").to_str().unwrap(),
                base.join("data").to_str().unwrap(),
                base.join("downloads").to_str().unwrap()
            );
            std::fs::write(base.join("ode/config.toml"), source).unwrap();
            let cli = Ode::parse_from(["ode", "-C", base.join("ode").to_str().unwrap()]);
            let location = crate::config::ConfigLocation::from_cli(&cli).unwrap();
            crate::config_migration::run(&location, true).unwrap();
        } else {
            std::fs::write(base.join("ode/config.lua"), format!(
                "return {{ storage = {{ data_directory = {:?}, cache_directory = {:?}, downloads_directory = {:?} }} }}",
                base.join("data").to_str().unwrap(), base.join("cache").to_str().unwrap(), base.join("downloads").to_str().unwrap(),
            )).unwrap();
        }
        Self { base }
    }
    fn cli(&self) -> Ode {
        Ode::parse_from([
            "ode",
            "--login",
            "-C",
            self.base.join("ode").to_str().unwrap(),
        ])
    }
    fn password_ui(&self) -> (TestApp, LoginUi) {
        let (app, ui) = self.ui();
        ui.user.set_value("@alice:example.org");
        ui.continue_identity(&app);
        app.render();
        (app, ui)
    }
    fn ui(&self) -> (TestApp, LoginUi) {
        let app = TestApp::with_options(120, 50, appearance::options());
        let ui = LoginUi::build(&app, Accounts::load(&self.cli()).unwrap());
        app.render();
        (app, ui)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        super::super::preference_profiles::reset_for_test();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[test]
fn password_paste_and_grapheme_editing_never_put_the_secret_in_the_native_scene() {
    let app = TestApp::new(40, 4);
    let password = Custom::new(
        &app,
        PasswordField::new(Rc::new(Cell::new(true)), app.theme(), "Enter your password")
            .with_app_instance(app.instance_id()),
    )
    .height(1)
    .focusable(true);
    app.root().add(&password);
    password.focus();
    app.paste("x👩🏽‍💻y");
    assert_eq!(password.with(|field| field.secret.text.clone()), "x👩🏽‍💻y");
    let frame = app.render();
    assert!(!frame.text().contains("👩"));
    assert!(!frame.text().contains("x"));
    assert!(frame.text().contains("•••"));
    app.press("left");
    app.press("backspace");
    assert_eq!(password.with(|field| field.secret.text.clone()), "xy");
    app.press("ctrl+a");
    app.press("backspace");
    assert!(password.with(|field| field.secret.text.is_empty()));
    app.paste("päss\nword🔑");
    assert_eq!(password.with(|field| field.secret.text.clone()), "pässword🔑");
    assert!(!app.render().text().contains("päss"));
}

#[test]
fn tab_moves_between_signin_fields_without_a_vim_mode() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.ui();
    assert!(ui.user.is_focused());
    app.type_text("@alice:example.org");
    app.press("tab");
    assert!(ui.connection_toggle.is_focused());
    app.press("tab");
    assert!(ui.primary.is_focused());
    app.press("enter");
    assert!(ui.step.get() == Step::Password);
    assert!(ui.password.is_focused());
    app.type_text("a normal password");
    assert_eq!(ui.password.with(|field| field.secret.text.clone()), "a normal password");
    assert!(!app.render().text().contains("a normal password"));
    assert!(!fixture.base.join("ode/config.toml").exists());
}

#[test]
fn busy_password_fields_allow_tab_and_shift_tab_without_accepting_more_secret_text() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    ui.busy.set(true);
    ui.enabled.set(false);
    ui.password.focus();
    app.type_text("must not be entered");
    assert!(ui.password.with(|field| field.secret.text.is_empty()));
    app.press("tab");
    assert!(!ui.password.is_focused());
    ui.password.focus();
    app.press("shift+tab");
    assert!(!ui.password.is_focused());
    assert!(!app.is_quitting());
}

#[test]
fn invalid_signin_fields_show_an_error_without_saving_config_or_starting_authentication() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.ui();
    ui.user.set_value("alice");
    ui.server.set_value("https://matrix.example.org");
    ui.continue_identity(&app);
    assert!(!ui.busy.get());
    assert!(ui.task.borrow().is_none());
    assert!(app.render().text().contains("full Matrix ID"));
    ui.user.set_value("@alice:example.org");
    ui.server.set_value("https://name:secret@example.org");
    ui.continue_identity(&app);
    let frame = app.render();
    assert!(frame.text().contains("must not contain credentials"));
    assert!(!ui.busy.get());
    assert!(ui.task.borrow().is_none());
    assert!(!fixture.base.join("ode/config.toml").exists());
    assert!(!fixture.base.join("cache").exists());
}

#[test]
fn saved_account_selection_prefills_identity_clears_password_and_does_not_change_saved_default() {
    let fixture = Fixture::new(true);
    let before = std::fs::read_to_string(fixture.base.join("ode/config.toml")).unwrap();
    let (app, ui) = fixture.ui();
    assert_eq!(ui.profile.value(), "first");
    assert_eq!(ui.user.value(), "@alice:example.org");
    assert!(ui.account_sidebar.is_visible());
    assert!(!ui.form.is_visible());
    ui.open_account(&app);
    ui.password.focus();
    app.paste("first account password");
    ui.show_accounts(&app);
    app.press("down");
    assert_eq!(ui.profile.value(), "second");
    assert_eq!(ui.user.value(), "@bob:example.net");
    assert_eq!(ui.server.value(), "https://matrix.example.net/subpath");
    assert!(ui.password.with(|field| field.secret.text.is_empty()));
    assert_eq!(std::fs::read_to_string(fixture.base.join("ode/config.toml")).unwrap(), before);
    assert_eq!(Accounts::load(&fixture.cli()).unwrap().selected.as_deref(), Some("first"));
    ui.new_account(&app);
    assert_eq!(ui.accounts.borrow().entries.len(), 2);
    assert_eq!(ui.user.value(), "");
    assert_eq!(ui.profile.value(), "");
    assert!(ui.user.is_focused());
    assert!(ui.task.borrow().is_none());
}

#[test]
fn cancellation_invalidates_queued_events_from_the_previous_attempt() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.ui();
    ui.attempt.set(9);
    ui.busy.set(true);
    ui.enabled.set(false);
    ui.cancel(&app);
    assert_eq!(ui.attempt.get(), 10);
    assert!(!ui.busy.get());
    ui.busy.set(true); // A new attempt owns the next set of events.
    app.proxy()
        .send(AuthMessage {
            attempt: 9,
            event: AuthEvent::Progress("obsolete progress".into()),
        })
        .unwrap();
    app.advance(Duration::ZERO);
    assert!(!app.render().text().contains("obsolete progress"));
    app.proxy()
        .send(AuthMessage {
            attempt: 10,
            event: AuthEvent::Progress("current progress".into()),
        })
        .unwrap();
    app.advance(Duration::ZERO);
    assert!(app.render().text().contains("current progress"));
    app.proxy()
        .send(AuthMessage {
            attempt: 9,
            event: AuthEvent::Error("obsolete error".into()),
        })
        .unwrap();
    app.advance(Duration::ZERO);
    assert!(ui.busy.get());
    assert!(!app.render().text().contains("obsolete error"));
}

#[test]
fn escape_from_the_account_switcher_returns_to_the_live_account() {
    let fixture = Fixture::new(true);
    let app = TestApp::with_options(120, 50, appearance::options());
    let ui = LoginUi::build_with_return(
        &app,
        Accounts::load(&fixture.cli()).unwrap(),
        Some("first".into()),
    );
    app.render();
    app.press("escape");
    assert!(app.is_quitting());
    assert!(ui.back.get());
    assert!(ui.task.borrow().is_none());
}

#[test]
fn quitting_from_the_account_switcher_does_not_resume_the_live_account() {
    let fixture = Fixture::new(true);
    let app = TestApp::with_options(120, 50, appearance::options());
    let ui = LoginUi::build_with_return(
        &app,
        Accounts::load(&fixture.cli()).unwrap(),
        Some("first".into()),
    );
    app.render();
    app.press("ctrl+q");
    assert!(app.is_quitting());
    assert!(!ui.back.get());
}

#[test]
fn opening_the_already_connected_account_returns_without_authentication_or_metadata_writes() {
    let fixture = Fixture::new(true);
    let before = std::fs::read_to_string(fixture.base.join("ode/config.toml")).unwrap();
    let app = TestApp::with_options(120, 50, appearance::options());
    let ui = LoginUi::build_with_return(
        &app,
        Accounts::load(&fixture.cli()).unwrap(),
        Some("first".into()),
    );
    ui.submit(&app, true);
    assert!(app.is_quitting());
    assert!(ui.back.get());
    assert!(ui.task.borrow().is_none());
    assert!(!ui.busy.get());
    assert_eq!(std::fs::read_to_string(fixture.base.join("ode/config.toml")).unwrap(), before);
}

#[test]
fn running_signin_keeps_submitted_identity_fields_stable_while_allowing_navigation() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.ui();
    ui.connection_settings.visible(true);
    ui.server.set_value("https://matrix.example.org");
    ui.user.set_value("@alice:example.org");
    ui.busy.set(true);
    ui.enabled.set(false);
    ui.server.focus();
    app.press("backspace");
    app.paste("changed server");
    assert_eq!(ui.server.value(), "https://matrix.example.org");
    app.press("tab");
    assert!(ui.profile.is_focused());
    ui.user.focus();
    app.press("delete");
    app.paste("@other:example.org");
    assert_eq!(ui.user.value(), "@alice:example.org");
}

#[test]
fn first_launch_form_fits_80_by_24_and_options_errors_remain_visible() {
    let fixture = Fixture::new(false);
    let app = TestApp::with_options(80, 24, appearance::options());
    let ui = LoginUi::build(&app, Accounts::load(&fixture.cli()).unwrap());
    let frame = app.render();
    assert!(frame.text().contains("Sign in to Matrix"));
    assert!(!frame.text().contains("Password"));
    assert_eq!(ui.primary.rect().height, 3.0);
    assert!(ui.primary.rect().screen_y + f64::from(ui.primary.rect().height) <= 24.0);
    ui.connection_toggle.focus();
    app.press("enter");
    assert!(ui.connection_settings.is_visible());
    ui.user.set_value("invalid-user");
    ui.continue_identity(&app);
    let frame = app.render();
    assert!(frame.text().contains("full Matrix ID"), "{}", frame.text());
    assert!(ui.status.rect().screen_y + f64::from(ui.status.rect().height) <= 24.0);
}

#[test]
fn saved_accounts_start_with_a_compact_chooser_instead_of_a_password_form() {
    let fixture = Fixture::new(true);
    let app = TestApp::with_options(80, 24, appearance::options());
    let ui = LoginUi::build_with_return(
        &app,
        Accounts::load(&fixture.cli()).unwrap(),
        Some("first".into()),
    );
    let frame = app.render();
    assert!(frame.text().contains("Your accounts"));
    assert!(frame.text().contains("@alice:example.org  · current"));
    assert!(frame.text().contains("@bob:example.net"));
    assert!(!frame.text().contains("Password"));
    assert!(!frame.text().contains("Matrix ID"));
    assert!(ui.account_cards.borrow()[0].is_focused());
    assert!(!ui.form.is_visible());
    ui.new_account(&app);
    let frame = app.render();
    assert!(frame.text().contains("Matrix ID"));
    assert!(!frame.text().contains("Password"));
    assert!(!frame.text().contains("Your accounts"));
    app.press("escape");
    assert!(ui.account_sidebar.is_visible());
    assert!(!app.is_quitting());
}

#[test]
fn saved_account_single_click_activates_on_release_and_keyboard_enter_still_opens() {
    let fixture = Fixture::new(true);
    let app = TestApp::with_options(80, 24, appearance::options());
    let ui = LoginUi::build_with_return(
        &app,
        Accounts::load(&fixture.cli()).unwrap(),
        Some("first".into()),
    );
    app.render();
    let rect = ui.account_list.rect();
    let (x, y) = (rect.screen_x as u16 + 2, rect.screen_y as u16);
    app.mouse(MouseEventKind::Down(MouseButton::Left), x, y);
    assert!(!app.is_quitting());
    app.mouse(MouseEventKind::Up(MouseButton::Left), x, y);
    assert!(app.is_quitting());
    assert!(ui.back.get());

    let app = TestApp::with_options(80, 24, appearance::options());
    let ui = LoginUi::build_with_return(
        &app,
        Accounts::load(&fixture.cli()).unwrap(),
        Some("first".into()),
    );
    app.press("down");
    app.press("enter");
    assert!(ui.form.is_visible());
    assert!(ui.password.is_focused());
    assert_eq!(ui.user.value(), "@bob:example.net");
    assert!(!app.is_quitting());
}

#[test]
fn auth_tabs_are_one_line_and_browser_details_only_appear_during_a_live_attempt() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    assert!(!ui.browser_options.is_visible());
    ui.browser_toggle.focus();
    app.press("enter");
    app.press("right");
    assert!(ui.browser_mode.get());
    assert_eq!(ui.methods.selected(), 1);
    assert!(!ui.password_group.is_visible());
    assert!(!ui.browser_group.is_visible());
    assert!(app.render().text().contains("Continue in browser"));
    ui.busy.set(true);
    ui.receive(&app, &AuthEvent::BrowserUrl("https://example.invalid/auth?state=old".into()));
    assert!(ui.browser_group.is_visible());
    ui.receive(&app, &AuthEvent::Error("Browser sign-in failed.".into()));
    assert!(ui.browser_link.borrow().is_empty());
    assert!(!ui.browser_group.is_visible());
    assert!(ui.primary.is_focused());
    ui.new_account(&app);
    assert!(!ui.browser_mode.get());
    assert!(!ui.browser_group.is_visible());
}

#[test]
fn password_focus_has_a_visible_caret_even_before_typing() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    ui.password.focus();
    let frame = app.render();
    assert!(ui.password.with(|field| field.focused));
    let rect = ui.password.rect();
    let cursor = frame.cell(rect.screen_x as u32, rect.screen_y as u32).unwrap();
    assert!(cursor.attributes.contains(Attributes::INVERSE));
    assert!(frame.text().contains("Enter your password"));
}

#[test]
fn continue_button_padding_advances_once_without_authentication_or_empty_password_errors() {
    let fixture = Fixture::new(false);
    let app = TestApp::with_options(80, 24, appearance::options());
    let ui = LoginUi::build(&app, Accounts::load(&fixture.cli()).unwrap());
    ui.user.set_value("@alice:example.org");
    app.render();
    let rect = ui.primary.rect();
    app.click(rect.screen_x as u16, rect.screen_y as u16);
    assert!(ui.step.get() == Step::Password);
    assert!(ui.password.is_focused());
    assert!(ui.task.borrow().is_none());
    assert!(!ui.busy.get());
    let frame = app.render();
    assert!(frame.text().contains("@alice:example.org"));
    assert!(frame.text().contains("Password"));
    assert!(!frame.text().contains("Enter your password, or choose"));
    let files: Vec<_> = std::fs::read_dir(fixture.base.join("ode"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(files, vec![std::ffi::OsString::from("config.lua")]);
    assert!(!fixture.base.join("data").exists(), "navigation must not create an account registry");
}

#[test]
fn returning_account_shows_summary_and_password_instead_of_connection_fields() {
    let fixture = Fixture::new(true);
    let (app, ui) = fixture.ui();
    ui.open_account(&app);
    let frame = app.render();
    assert!(ui.step.get() == Step::Password);
    assert!(frame.text().contains("@alice:example.org"));
    assert!(frame.text().contains("Password"));
    assert!(!frame.text().contains("Matrix ID"));
    assert!(!frame.text().contains("Homeserver"));
    assert!(!frame.text().contains("OAuth"));
    assert!(!frame.text().contains("SSO"));
    assert!(!frame.text().contains("Sign in again to continue"));
    let rect = ui.primary.rect();
    let inside = frame.cell(rect.screen_x as u32 + 2, rect.screen_y as u32 + 1).unwrap();
    assert_eq!(inside.bg, app.theme().accent);
    assert!(ui.password_group.rect().height >= 3.0);
}

#[test]
fn header_back_cancels_an_inflight_attempt_and_blocks_late_progress() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    ui.attempt.set(4);
    ui.busy.set(true);
    ui.enabled.set(false);
    ui.update_actions(&app);
    app.render();
    let cancel = ui.secondary.rect();
    app.click(cancel.screen_x as u16, cancel.screen_y as u16);
    assert!(!ui.busy.get());
    assert_eq!(ui.attempt.get(), 5);
    app.render();
    let back = ui.secondary.rect();
    app.click(back.screen_x as u16, back.screen_y as u16);
    assert!(ui.step.get() == Step::Identity);
    app.proxy()
        .send(AuthMessage {
            attempt: 4,
            event: AuthEvent::Progress("stale sign-in result".into()),
        })
        .unwrap();
    app.advance(Duration::ZERO);
    assert!(!app.render().text().contains("stale sign-in result"));
}

#[test]
fn delete_opens_removal_confirmation_and_default_enter_cancels_safely() {
    let fixture = Fixture::new(true);
    let (app, ui) = fixture.ui();
    let before = std::fs::read(fixture.base.join("ode/config.toml")).unwrap();
    app.press("delete");
    assert!(ui.step.get() == Step::Remove);
    assert!(ui.secondary.is_focused());
    let frame = app.render();
    assert!(frame.text().contains("Remove saved account?"));
    assert!(frame.text().contains("@alice:example.org"));
    assert!(frame.text().contains("› Cancel"));
    assert!(frame.text().contains("will not be deleted"));
    app.press("enter");
    assert!(ui.step.get() == Step::Accounts);
    assert_eq!(std::fs::read(fixture.base.join("ode/config.toml")).unwrap(), before);
    assert_eq!(ui.accounts.borrow().entries.len(), 2);
    app.press("backspace");
    assert!(ui.step.get() == Step::Remove);
    app.press("escape");
    assert!(ui.step.get() == Step::Accounts);
}

#[test]
fn manage_accounts_is_clickable_and_removal_controls_support_tab_navigation() {
    let fixture = Fixture::new(true);
    let (app, ui) = fixture.ui();
    let rect = ui.manage_accounts.rect();
    app.click(rect.screen_x as u16 + 2, rect.screen_y as u16);
    assert!(ui.managing.get());
    assert!(ui.account_cards.borrow()[0].is_focused());
    app.press("down");
    assert_eq!(ui.account_index.get(), 1);
    app.press("enter");
    assert!(ui.step.get() == Step::Remove);
    assert!(app.render().text().contains("@bob:example.net"));
    assert!(ui.secondary.is_focused());
    app.press("tab");
    assert!(ui.primary.is_focused());
    assert!(app.render().text().contains("› Remove account"));
    app.press("shift+tab");
    assert!(ui.secondary.is_focused());
    app.press("enter");
    assert!(ui.step.get() == Step::Accounts);
    assert_eq!(ui.accounts.borrow().entries.len(), 2);
}

#[test]
fn failed_or_stale_removal_keeps_metadata_and_success_removes_only_selected_account() {
    let fixture = Fixture::new(true);
    let (app, ui) = fixture.ui();
    ui.open_remove(&app);
    ui.busy.set(true);
    ui.attempt.set(7);
    app.proxy()
        .send(RemovalMessage {
            attempt: 6,
            profile: "first".into(),
            result: Ok(()),
        })
        .unwrap();
    app.advance(Duration::ZERO);
    assert_eq!(ui.accounts.borrow().entries.len(), 2);
    ui.finish_removal(&app, &RemovalMessage {
        attempt: 7,
        profile: "first".into(),
        result: Err("private backend detail".into()),
    });
    assert!(!ui.busy.get());
    assert!(ui.step.get() == Step::Remove);
    assert_eq!(ui.accounts.borrow().entries.len(), 2);
    assert!(!app.render().text().contains("private backend detail"));
    ui.finish_removal(&app, &RemovalMessage {
        attempt: 7,
        profile: "first".into(),
        result: Ok(()),
    });
    assert!(ui.step.get() == Step::Accounts);
    assert_eq!(ui.accounts.borrow().entries.len(), 1);
    assert_eq!(ui.accounts.borrow().entries[0].name, "second");
    assert_eq!(Accounts::load(&fixture.cli()).unwrap().entries.len(), 1);
}

#[test]
fn active_revocation_with_failed_metadata_write_cannot_return_to_signed_out_chat() {
    let fixture = Fixture::new(true);
    let app = TestApp::with_options(80, 24, appearance::options());
    let ui = LoginUi::build_with_return(
        &app,
        Accounts::load(&fixture.cli()).unwrap(),
        Some("first".into()),
    );
    ui.open_remove(&app);
    let location = crate::config::ConfigLocation::from_cli(&fixture.cli()).unwrap();
    let registry = location.registry_path(&location.load().unwrap().config).unwrap();
    std::fs::write(registry, "not a SQLite database").unwrap();
    ui.finish_removal(&app, &RemovalMessage {
        attempt: 0,
        profile: "first".into(),
        result: Ok(()),
    });
    assert!(ui.active_revoked.get());
    assert!(!ui.removed_active.get());
    app.press("escape");
    assert!(!ui.back.get());
    assert!(ui.step.get() == Step::Remove);
    assert!(app.render().text().contains("This device is signed out"));
}

#[test]
fn pending_removal_escape_waits_and_cannot_cancel_requested_revocation() {
    let fixture = Fixture::new(true);
    let (app, ui) = fixture.ui();
    ui.open_remove(&app);
    ui.busy.set(true);
    ui.update_actions(&app);
    app.press("escape");
    assert!(ui.busy.get());
    assert!(ui.step.get() == Step::Remove);
    assert!(app.render().text().contains("Wait for account removal"));
}

#[test]
fn successful_active_removal_sets_outcome_and_removes_metadata_before_leaving() {
    let fixture = Fixture::new(true);
    let app = TestApp::with_options(80, 24, appearance::options());
    let ui = LoginUi::build_with_return(
        &app,
        Accounts::load(&fixture.cli()).unwrap(),
        Some("first".into()),
    );
    ui.open_remove(&app);
    ui.finish_removal(&app, &RemovalMessage {
        attempt: 0,
        profile: "first".into(),
        result: Ok(()),
    });
    assert!(ui.active_revoked.get());
    assert!(ui.removed_active.get());
    assert!(!ui.back.get());
    assert!(
        !Accounts::load(&fixture.cli())
            .unwrap()
            .entries
            .iter()
            .any(|entry| entry.name == "first")
    );
}

fn primary_ink(app: &TestApp, ui: &LoginUi) -> opentui::native::Cell {
    let frame = app.render();
    let rect = ui.primary_label.rect();
    (rect.screen_x as u32..(rect.screen_x + f64::from(rect.width)) as u32)
        .filter_map(|x| frame.cell(x, rect.screen_y as u32))
        .find(|cell| !cell.symbol.trim().is_empty())
        .expect("primary label has visible text")
        .clone()
}

#[test]
fn account_removal_uses_destructive_colors_then_sign_in_restores_primary_colors() {
    let fixture = Fixture::new(true);
    let (app, ui) = fixture.ui();
    ui.open_remove(&app);
    let ink = primary_ink(&app, &ui);
    let (foreground, background) = components::filled_action_colors(&app, ActionRole::Destructive);
    assert_eq!(ink.fg, foreground);
    assert_eq!(ink.bg, background);
    assert_eq!(ui.primary.rect().height, 3.0);
    ui.busy.set(true);
    ui.update_actions(&app);
    assert!(!ui.primary.is_focusable());
    assert!(!ui.secondary.is_focusable());
    assert_eq!(ui.primary_label.text(), "Removing…");
    ui.busy.set(false);
    ui.go_back(&app);
    ui.new_account(&app);
    let ink = primary_ink(&app, &ui);
    assert_eq!(ink.fg, primary_foreground(&app));
    assert_eq!(ink.bg, app.theme().accent);
    let rect = ui.primary.rect();
    assert_eq!(
        app.render().cell(rect.screen_x as u32, rect.screen_y as u32).unwrap().fg,
        app.theme().accent
    );
    ui.primary.focus();
    assert_eq!(
        app.render().cell(rect.screen_x as u32, rect.screen_y as u32).unwrap().fg,
        app.theme().foreground
    );
    assert!(ui.task.borrow().is_none());
}

#[test]
fn existing_login_controls_refresh_after_theme_and_terminal_palette_changes() {
    use opentui::input::OscColor;
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    app.set_theme(Theme::light());
    app.event(Event::ThemeMode(ThemeMode::Light));
    assert_eq!(ui.password.with(|field| field.theme), Theme::light());
    let ink = primary_ink(&app, &ui);
    assert_eq!(ink.fg, primary_foreground(&app));
    assert_eq!(ink.bg, Theme::light().accent);
    let secondary = ui.secondary.rect();
    let frame = app.render();
    let label_cell = (secondary.screen_x as u32..
        (secondary.screen_x + f64::from(secondary.width)) as u32)
        .filter_map(|x| frame.cell(x, secondary.screen_y as u32))
        .find(|cell| !cell.symbol.trim().is_empty())
        .unwrap();
    assert_eq!(label_cell.fg, Theme::light().muted);
    app.set_theme(Theme::terminal());
    for (accent, expected_foreground) in [
        (Color::rgb(255, 255, 255), Color::rgb(0, 0, 0)),
        (Color::rgb(0, 0, 0), Color::rgb(255, 255, 255)),
    ] {
        app.refresh_palette();
        for index in 0..16 {
            app.event(Event::Color(OscColor::Palette(
                index,
                if index == 6 {
                    accent
                } else {
                    Color::indexed(index)
                },
            )));
        }
        app.event(Event::Color(OscColor::Background(Color::rgb(20, 20, 20))));
        app.event(Event::Color(OscColor::Foreground(Color::rgb(230, 230, 230))));
        app.event(Event::Color(OscColor::Cursor(Color::rgb(230, 230, 230))));
        assert_eq!(primary_ink(&app, &ui).fg, expected_foreground);
        assert!(ui.password.is_focused(), "recoloring must preserve the active input");
    }
    assert!(ui.task.borrow().is_none());
}

#[test]
fn local_storage_setup_masks_both_fields_and_requires_matching_confirmation() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    ui.busy.set(true);
    ui.enabled.set(false);
    ui.receive(
        &app,
        &AuthEvent::Unlock(auth_backend::UnlockPrompt {
            kind: auth_backend::UnlockPromptKind::CreatePassphrase,
            error: None,
        }),
    );
    assert_eq!(ui.step.get(), Step::Unlock);
    assert!(ui.unlock.passphrase.is_focused());
    app.paste("synthetic-storage-secret");
    app.press("tab");
    assert!(ui.unlock.confirmation.is_focused());
    app.paste("does-not-match");
    let frame = app.render().text();
    assert!(frame.contains("Protect this account"));
    assert!(frame.contains("Confirm passphrase"));
    assert!(!frame.contains("synthetic-storage-secret"));
    assert!(!frame.contains("does-not-match"));
    assert!(ui.unlock.input().is_err());
    assert!(ui.unlock.confirmation.is_focused());
    app.press("ctrl+a");
    app.paste("synthetic-storage-secret");
    let input = ui.unlock.input().unwrap();
    assert!(
        matches!(input, crate::secrets::UnlockInput::Passphrase(ref value) if value.as_str() == "synthetic-storage-secret")
    );
    assert!(ui.unlock.passphrase.with(|field| field.secret.text.is_empty()));
    assert!(ui.unlock.confirmation.with(|field| field.secret.text.is_empty()));
}

#[test]
fn keychain_failure_requires_an_explicit_passphrase_choice_only_for_new_storage() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    ui.busy.set(true);
    ui.receive(
        &app,
        &AuthEvent::Unlock(auth_backend::UnlockPrompt {
            kind: auth_backend::UnlockPromptKind::KeyringUnavailable {
                can_create_passphrase: true,
            },
            error: Some("The system keychain is unavailable.".into()),
        }),
    );
    assert!(ui.primary.is_focused());
    assert!(ui.unlock.alternative.is_visible());
    assert!(!app.render().text().contains("Confirm passphrase"));
    assert!(ui.unlock.choose_passphrase());
    assert!(app.render().text().contains("Confirm passphrase"));
    ui.receive(
        &app,
        &AuthEvent::Unlock(auth_backend::UnlockPrompt {
            kind: auth_backend::UnlockPromptKind::KeyringUnavailable {
                can_create_passphrase: false,
            },
            error: Some("Unlock the existing system keychain.".into()),
        }),
    );
    assert!(!ui.unlock.alternative.is_visible());
    assert!(!ui.unlock.choose_passphrase(), "an existing keychain vault must never be replaced");
    assert!(matches!(ui.unlock.input().unwrap(), crate::secrets::UnlockInput::Keyring));
}

#[test]
fn unlock_retry_and_escape_clear_masked_fields_without_changing_account_details() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    let identity = ui.user.value();
    ui.busy.set(true);
    ui.receive(
        &app,
        &AuthEvent::Unlock(auth_backend::UnlockPrompt {
            kind: auth_backend::UnlockPromptKind::UnlockPassphrase,
            error: None,
        }),
    );
    app.paste("wrong-local-passphrase");
    ui.unlock.waiting();
    ui.receive(
        &app,
        &AuthEvent::Unlock(auth_backend::UnlockPrompt {
            kind: auth_backend::UnlockPromptKind::UnlockPassphrase,
            error: Some("The storage passphrase is incorrect.".into()),
        }),
    );
    assert!(ui.unlock.passphrase.with(|field| field.secret.text.is_empty()));
    assert!(ui.unlock.passphrase.is_focused());
    app.paste("another-synthetic-secret");
    app.press("escape");
    assert!(!ui.busy.get());
    assert_eq!(ui.step.get(), Step::Password);
    assert_eq!(ui.user.value(), identity);
    assert!(ui.unlock.passphrase.with(|field| field.secret.text.is_empty()));
    assert!(ui.unlock.confirmation.with(|field| field.secret.text.is_empty()));
    assert!(!app.render().text().contains("another-synthetic-secret"));
    assert!(!fixture.base.join("data").join("profiles").exists());
}

#[test]
fn cancelling_inactive_account_unlock_returns_to_safe_removal_confirmation() {
    let fixture = Fixture::new(true);
    let (app, ui) = fixture.ui();
    ui.open_remove(&app);
    ui.busy.set(true);
    ui.receive(
        &app,
        &AuthEvent::Unlock(auth_backend::UnlockPrompt {
            kind: auth_backend::UnlockPromptKind::UnlockPassphrase,
            error: None,
        }),
    );
    app.paste("synthetic-removal-passphrase");
    app.press("escape");
    assert_eq!(ui.step.get(), Step::Remove);
    assert!(!ui.busy.get());
    assert!(ui.secondary.is_focused());
    assert!(ui.removing.borrow().is_some());
    assert!(ui.unlock.passphrase.with(|field| field.secret.text.is_empty()));
    assert_eq!(ui.accounts.borrow().entries.len(), 2);
    ui.busy.set(true);
    ui.receive(
        &app,
        &AuthEvent::Unlock(auth_backend::UnlockPrompt {
            kind: auth_backend::UnlockPromptKind::UnlockPassphrase,
            error: None,
        }),
    );
    ui.unlock.waiting();
    ui.update_actions(&app);
    app.press("escape");
    assert!(ui.busy.get(), "revocation cannot be cancelled after unlocking starts");
    ui.receive(&app, &AuthEvent::Removed(Err("Synthetic network failure".into())));
    assert_eq!(ui.step.get(), Step::Remove);
    assert!(ui.removal_group.is_visible());
    assert!(app.render().text().contains("Remove saved account?"));
    assert_eq!(ui.accounts.borrow().entries.len(), 2);
}

#[test]
fn expired_account_sign_in_uses_credentials_without_restore_or_metadata_changes() {
    let fixture = Fixture::new(true);
    let before = std::fs::read(fixture.base.join("ode/config.toml")).unwrap();
    let (app, ui) = fixture.ui();
    ui.prepare_sign_in_again(&app, "first");
    let frame = app.render().text();
    assert!(ui.step.get() == Step::Password);
    assert_eq!(ui.profile.value(), "first");
    assert_eq!(ui.user.value(), "@alice:example.org");
    assert!(ui.password.is_focused());
    assert!(frame.contains("Your session expired"));
    assert!(frame.contains("Password"));
    assert!(ui.task.borrow().is_none(), "fresh credentials require explicit user submission");
    assert!(ui.result.borrow().is_none());
    assert!(!ui.back.get());
    assert_eq!(std::fs::read(fixture.base.join("ode/config.toml")).unwrap(), before);
}

#[test]
fn help_is_available_without_exposing_or_cancelling_the_secret() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    ui.password.focus();
    app.paste("private keyboard canary");
    app.press("f1");
    let frame = app.render();
    assert!(frame.text().contains("Keyboard shortcuts"));
    assert!(!frame.text().contains("private keyboard canary"));
    assert!(ui.keyboard_help.is_visible());
    app.feed(b"\x03");
    app.press("escape");
    assert!(!ui.keyboard_help.is_visible());
    assert_eq!(ui.step.get(), Step::Password);
    assert_eq!(ui.password.with(|field| field.secret.text.clone()), "private keyboard canary");
}

#[test]
fn effective_login_help_keeps_secret_origin_and_uses_replaced_bindings() {
    use crate::frontend::keyboard::{Removal, Rule};
    use crate::frontend::keyboard_surfaces::prepare_all;
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Ok(candidate) = prepare_all(&[], &[]) {
                let _ = candidate.activate();
            }
        }
    }
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    let _restore = Restore;
    ui.password.focus();
    app.paste("private keyboard origin canary");
    app.press("f1");
    let origin = ui.help_origin.borrow().clone().unwrap();
    assert!(origin.path.iter().any(|context| context == "secret"));
    assert!(ui.keyboard_help.text().contains("Ctrl+U"));
    let mut rule = Rule::new("secret", "alt+x", "secret.clear");
    rule.provider = 2;
    rule.source = "test secret Rust provider".into();
    prepare_all(&[rule], &[Removal {
        context: "secret".into(),
        provider: 2,
        action: Some("secret.clear".into()),
        key: Some("ctrl+u".into()),
    }])
    .unwrap()
    .activate()
    .unwrap();
    app.press("tab");
    assert_eq!(ui.help_origin.borrow().as_ref(), Some(&origin));
    assert!(ui.keyboard_help.text().contains("Alt+X"));
    assert!(!ui.keyboard_help.text().contains("Ctrl+U"));
    assert!(!ui.keyboard_help.text().contains("private keyboard origin canary"));
    app.press("alt+x");
    assert!(
        !ui.password.with(|field| field.secret.text.is_empty()),
        "Help discovery does not redirect live key dispatch to its origin"
    );
    ui.password.focus();
    app.press("alt+x");
    assert!(ui.password.with(|field| field.secret.text.is_empty()));
    assert_eq!(ui.help_origin.borrow().as_ref(), Some(&origin));
}

#[test]
fn busy_browser_callback_retains_ordinary_editing_while_identity_fields_are_locked() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    ui.busy.set(true);
    ui.browser_group.visible(true);
    ui.callback_group.visible(true);
    ui.redirect.focus();
    ui.redirect.set_value("abc");
    app.press("home");
    app.type_text("X");
    assert_eq!(ui.redirect.value(), "Xabc");
    assert!(ui.task.borrow().is_none(), "local callback editing must not start authentication");
}

#[test]
fn unlock_enter_validates_the_prompt_while_the_authentication_task_is_waiting() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    ui.busy.set(true);
    ui.receive(
        &app,
        &AuthEvent::Unlock(auth_backend::UnlockPrompt {
            kind: auth_backend::UnlockPromptKind::UnlockPassphrase,
            error: None,
        }),
    );
    assert!(ui.unlock.passphrase.is_focused());
    app.press("enter");
    assert!(ui.status.text().contains("Enter your storage passphrase"));
    assert!(ui.unlock.passphrase.with(|field| field.secret.text.is_empty()));
    assert!(ui.task.borrow().is_none(), "prompt validation does not start authentication");
}

#[test]
fn public_global_configuration_executes_at_login_and_unavailable_actions_consume() {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            keyboard_surfaces::prepare_configuration(&crate::keyboard_config::Compiled::default())
                .unwrap()
                .activate()
                .unwrap();
        }
    }
    let _reset = Reset;
    let document = serde_json::from_value(serde_json::json!({"bind":[
        {"context":"app","keys":["alt+q"],"action":"app.quit"},
        {"context":"app","keys":["z"],"action":"profiles.switch"},
        {"context":"app","keys":["alt+h"],"action":"help.shortcuts"}
    ]}))
    .unwrap();
    let compiled = crate::keyboard_config::compile(&[crate::keyboard_config::Layer {
        origins: Default::default(),
        source: "global.toml".into(),
        document,
    }])
    .unwrap();
    keyboard_surfaces::prepare_configuration(&compiled)
        .unwrap()
        .activate()
        .unwrap();
    let fixture = Fixture::new(false);
    let app = TestApp::with_options(120, 40, appearance::options());
    let ui = LoginUi::build(&app, Accounts::load(&fixture.cli()).unwrap());
    ui.user.focus();
    let before = ui.user.value();
    app.type_text("z");
    assert_eq!(ui.user.value(), before);
    assert!(ui.status.text().contains("unavailable"));
    app.press("alt+h");
    assert!(ui.keyboard_help.is_visible());
    assert!(
        ui.keyboard_help.text().contains("unavailable"),
        "Help must retain unavailable configured global actions"
    );
    app.press("alt+q");
    assert!(app.is_quitting());
}

#[test]
fn login_palette_preserves_password_and_uses_a_separate_query_boundary() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    app.paste("synthetic-profile-switch-secret");
    let identity = ui.user.value();
    app.press("ctrl+shift+p");
    assert_eq!(ui.picker_mode.get(), Some(PickerMode::Commands));
    assert!(ui.picker_query.is_focused());
    assert!(!ui.password.is_shown());
    app.type_text("g3");
    assert_eq!(ui.picker_query.value(), "g3");
    assert!(ui.picker_entries.borrow().is_empty());
    assert_eq!(ui.keyboard_interaction(&app).path, vec!["app", "palette", "palette.query"]);
    app.press("tab");
    assert!(ui.picker_results.is_focused());
    assert_eq!(ui.keyboard_interaction(&app).path, vec!["app", "palette", "palette.results"]);
    app.press("escape");
    assert_eq!(ui.picker_mode.get(), None);
    assert_eq!(ui.step.get(), Step::Password);
    assert!(ui.password.is_focused());
    assert_eq!(ui.user.value(), identity);
    assert_eq!(
        ui.password.with(|field| field.secret.text.clone()),
        "synthetic-profile-switch-secret"
    );
    assert!(!app.render().text().contains("synthetic-profile-switch-secret"));
}

#[test]
fn login_palette_help_keeps_the_originating_secret_context_without_secret_values() {
    let fixture = Fixture::new(false);
    let (app, ui) = fixture.password_ui();
    let origin = ui.keyboard_interaction(&app);
    app.press("ctrl+shift+p");
    app.type_text("Keyboard");
    app.press("enter");
    assert_eq!(ui.picker_mode.get(), None);
    assert!(ui.keyboard_help.is_visible());
    assert_eq!(*ui.help_origin.borrow(), Some(origin));
    assert!(ui.keyboard_help.text().contains("secret"));
    assert!(!ui.keyboard_help.text().contains("origin unavailable"));
}

#[test]
fn login_profile_switcher_selects_default_and_named_profiles_without_changing_credentials() {
    let fixture = Fixture::new(false);
    let lua = format!(
        "return {{ default_profile='c', storage={{data_directory={:?},cache_directory={:?}}}, profiles={{c={{label='C'}},d={{label='Work',appearance={{accent='#bd93f9'}}}}}} }}",
        fixture.base.join("data").to_str().unwrap(),
        fixture.base.join("cache").to_str().unwrap(),
    );
    std::fs::write(fixture.base.join("ode/config.lua"), lua).unwrap();
    let location = crate::config::ConfigLocation::from_cli(&fixture.cli()).unwrap();
    super::super::preference_profiles::initialize(&location).unwrap();
    let (app, ui) = fixture.password_ui();
    app.paste("synthetic-retained-password");
    assert!(ui.preference_label.text().contains("C"));
    app.press("ctrl+shift+p");
    app.press("enter");
    assert_eq!(ui.picker_mode.get(), Some(PickerMode::Profiles));
    assert!(ui.picker_entries.borrow().iter().any(|(id, _)| id == "default"));
    app.type_text("Work");
    app.press("enter");
    assert_eq!(ui.picker_mode.get(), None);
    assert_eq!(super::super::preference_profiles::active_label(), "Work");
    assert_eq!(app.theme().accent, Color::rgb(189, 147, 249));
    assert_eq!(app.theme().focus, Color::rgb(189, 147, 249));
    assert!(ui.preference_label.text().contains("Work"));
    assert!(ui.password.is_focused());
    assert_eq!(ui.password.with(|field| field.secret.text.clone()), "synthetic-retained-password");
    assert!(!app.render().text().contains("synthetic-retained-password"));
    ui.open_picker(&app, PickerMode::Profiles);
    app.type_text("Default");
    app.press("enter");
    assert_eq!(super::super::preference_profiles::active_label(), "Default");
    assert_eq!(app.theme().accent, Color::CYAN);
    assert!(ui.password.is_focused());
}

#[test]
fn missing_remembered_preference_profile_shows_a_login_fallback_notice() {
    let fixture = Fixture::new(false);
    let location = crate::config::ConfigLocation::from_cli(&fixture.cli()).unwrap();
    let config = location.load().unwrap().config;
    let registry = location.registry_path(&config).unwrap();
    crate::account_registry::AccountRegistry::open(&registry)
        .unwrap()
        .select_profile(Some("gone"))
        .unwrap();
    super::super::preference_profiles::initialize(&location).unwrap();
    let (app, ui) = fixture.ui();
    assert_eq!(super::super::preference_profiles::active_label(), "Default");
    assert!(!ui.status.text().is_empty());
    assert!(ui.status.text().contains("remembered preference profile"));
    assert!(app.render().text().contains("remembered preference profile"));
}

#[test]
fn fixed_navigation_arguments_apply_to_accounts_methods_and_prelogin_palette() {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            keyboard_surfaces::prepare_configuration(&crate::keyboard_config::Compiled::default())
                .unwrap()
                .activate()
                .unwrap();
        }
    }
    let _reset = Reset;
    let fixture = Fixture::new(false);
    let mut accounts = Accounts::load(&fixture.cli()).unwrap();
    accounts.entries = (0..6)
        .map(|index| {
            accounts::Account {
                name: format!("account{index}"),
                user_id: format!("@user{index}:example.org"),
                homeserver: "https://example.org".into(),
            }
        })
        .collect();
    accounts.selected = Some("account0".into());
    let app = TestApp::with_options(120, 50, appearance::options());
    let ui = LoginUi::build(&app, accounts);
    let document = serde_json::from_value(serde_json::json!({"bind":[
        {"context":"login.accounts","keys":["alt+j"],"action":"selection.next","argument":3},
        {"context":"login.methods","keys":["alt+j"],"action":"selection.next","argument":3},
        {"context":"palette.query","keys":["alt+j"],"action":"selection.next","argument":3}
    ]}))
    .unwrap();
    let compiled = crate::keyboard_config::compile(&[crate::keyboard_config::Layer {
        origins: Default::default(),
        source: "fixed-navigation.lua".into(),
        document,
    }])
    .unwrap();
    assert!(
        compiled.rules().iter().all(|rule| rule.count.is_none()),
        "login and editable palette contexts never capture numeric prefixes"
    );
    keyboard_surfaces::prepare_configuration(&compiled)
        .unwrap()
        .activate()
        .unwrap();
    ui.show_accounts(&app);
    ui.account_cards.borrow()[0].focus();
    app.press("alt+j");
    assert!(ui.account_cards.borrow()[3].is_focused());
    assert_eq!(ui.user.value(), "@user3:example.org");

    ui.new_account(&app);
    ui.show_credentials(&app);
    ui.browser_mode.set(true);
    ui.update_method(&app);
    ui.methods
        .options(["First", "Second", "Third", "Fourth", "Fifth"])
        .select(0)
        .focus();
    let changes = Rc::new(Cell::new(0));
    let output = changes.clone();
    ui.methods.on_change(move |_, _, _| output.set(output.get() + 1));
    app.press("alt+j");
    assert_eq!(ui.methods.selected(), 3);
    assert_eq!(changes.get(), 1, "a fixed amount produces one native method change");

    ui.open_picker(&app, PickerMode::Commands);
    ui.picker_results
        .options((0..6).map(|index| format!("command {index}")))
        .select(0);
    ui.picker_query.focus();
    app.press("alt+j");
    assert_eq!(ui.picker_results.selected(), 3);
}

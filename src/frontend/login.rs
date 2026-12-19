//! Account setup and authentication, without reading stdin or exposing password text.
use zeroize::Zeroizing;

use super::accounts::{self, Account, Accounts};
use super::appearance;
use super::auth_backend::{
    self,
    AuthEvent,
    AuthMessage,
    AuthMethod,
    AuthRequest,
    AuthTask,
    Connection,
};
use super::components::{
    self,
    ActionRole,
    activate,
    field_frame as input_frame,
    primary_foreground,
};
use super::keyboard::Interaction;
use super::keyboard_surfaces::{self, BindingSpec, Selection, SurfaceBindings};
use super::secret_field::SecretField as PasswordField;
use crate::cli::Ode;
use crate::session_persistence::SessionSupervisor;

#[path = "unlock_ui.rs"]
mod unlock_ui;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use opentui::prelude::*;
use unlock_ui::UnlockUi;

#[derive(Clone, Copy)]
pub(super) enum LoginAction {
    Help,
    CloseHelp,
    Palette,
    Profiles,
    CloseOverlay,
    AcceptOverlay,
    OverlayNext,
    OverlayPrevious,
    Copy,
    Quit,
    Back,
    Primary,
    Unlock,
    Remove,
    AccountNext,
    AccountPrevious,
    FocusNext,
    FocusPrevious,
    Editor(EditorAction),
    Method(TabSelectAction),
}

fn login_session(app: u64, controller: u32, attempt: u64, epoch: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut session = std::hash::DefaultHasher::new();
    app.hash(&mut session);
    controller.hash(&mut session);
    attempt.hash(&mut session);
    epoch.hash(&mut session);
    session.finish()
}

/// Pure action/default metadata; this does not create or inspect native controls.
pub(super) fn binding_specs() -> Vec<BindingSpec<LoginAction>> {
    let mut specs = vec![
        BindingSpec::new("app", "command.palette.show", "ctrl+shift+p", LoginAction::Palette),
        BindingSpec::unbound("app", "profiles.switch", LoginAction::Profiles),
        BindingSpec::unbound("app", "help.shortcuts", LoginAction::Help),
        BindingSpec::new("app", "help.shortcuts", "f1", LoginAction::Help),
        BindingSpec::new("app", "app.quit", "ctrl+q", LoginAction::Quit),
        BindingSpec::new("palette", "interaction.cancel", "escape", LoginAction::CloseOverlay),
        BindingSpec::new("palette", "focus.next", "tab", LoginAction::FocusNext),
        BindingSpec::new("palette", "focus.previous", "shift+tab", LoginAction::FocusPrevious),
        BindingSpec::new("palette.query", "control.activate", "enter", LoginAction::AcceptOverlay),
        BindingSpec::new("palette.query", "selection.next", "down", LoginAction::OverlayNext),
        BindingSpec::new("palette.query", "selection.previous", "up", LoginAction::OverlayPrevious),
        BindingSpec::new("login", "help.toggle", "f1", LoginAction::Help),
        BindingSpec::unbound("login", "help.shortcuts", LoginAction::Help),
        BindingSpec::unbound("login", "selection.copy", LoginAction::Copy),
        BindingSpec::unbound("login", "interaction.cancel", LoginAction::Back),
        BindingSpec::unbound("login", "login.submit", LoginAction::Primary)
            .capability("secret_editable"),
        BindingSpec::new("login", "help.close", "escape", LoginAction::CloseHelp)
            .when("help.visible"),
        BindingSpec::new("login", "clipboard.copy", "ctrl+c", LoginAction::Copy),
        BindingSpec::new("login", "app.quit", "ctrl+q", LoginAction::Quit),
        BindingSpec::new("login", "navigation.back", "escape", LoginAction::Back),
        BindingSpec::new("login", "focus.next", "tab", LoginAction::FocusNext),
        BindingSpec::new("login", "focus.previous", "shift+tab", LoginAction::FocusPrevious),
        BindingSpec::new("secret", "login.submit", "enter", LoginAction::Primary),
        BindingSpec::new("unlock.secret", "unlock.submit", "enter", LoginAction::Unlock),
        BindingSpec::new("login.methods", "login.submit", "enter", LoginAction::Primary),
        BindingSpec::new(
            "login.methods",
            "control.activate",
            "linefeed",
            LoginAction::Method(TabSelectAction::SelectCurrent),
        ),
        BindingSpec::new("login.accounts", "account.remove", "delete", LoginAction::Remove),
        BindingSpec::new("login.accounts", "account.remove", "backspace", LoginAction::Remove),
        BindingSpec::new("login.accounts", "selection.next", "down", LoginAction::AccountNext),
        BindingSpec::new(
            "login.accounts",
            "selection.previous",
            "up",
            LoginAction::AccountPrevious,
        ),
    ];
    let editors = Input::default_keymap()
        .bind("ctrl+z", EditorAction::Undo)
        .bind("ctrl+shift+z", EditorAction::Redo);
    specs.extend(editors.iter().map(|(key, action)| {
        BindingSpec::new(
            "login.query",
            keyboard_surfaces::editor_action_name(action),
            key.to_string(),
            LoginAction::Editor(action),
        )
        .capability("editable")
    }));
    specs.push(
        BindingSpec::unbound(
            "login.query",
            "editor.paste",
            LoginAction::Editor(EditorAction::Paste),
        )
        .capability("editable"),
    );
    for (key, action) in TabSelect::default_keymap()
        .unbind("[")
        .unbind("]")
        .unbind("enter")
        .unbind("linefeed")
        .iter()
    {
        let name = match action {
            TabSelectAction::MoveLeft => "selection.previous",
            TabSelectAction::MoveRight => "selection.next",
            TabSelectAction::SelectCurrent => "control.activate",
        };
        specs.push(BindingSpec::new(
            "login.methods",
            name,
            key.to_string(),
            LoginAction::Method(action),
        ));
    }
    specs
}

fn login_bindings(app: &App) -> SurfaceBindings<LoginAction> {
    let specs = binding_specs();
    let bindings = SurfaceBindings::new(specs);
    bindings.set_app_instance(app.instance_id());
    bindings
}

fn shortcut_label(key: &str) -> String {
    let modified = key.contains('+');
    key.split('+')
        .map(|part| {
            match part {
                "ctrl" => "Ctrl".into(),
                "shift" => "Shift".into(),
                "alt" | "meta" => "Alt".into(),
                "super" => "Super".into(),
                "plus" => "+".into(),
                part if modified && part.chars().count() == 1 => part.to_uppercase(),
                part => {
                    let mut chars = part.chars();
                    chars
                        .next()
                        .map_or_else(String::new, |head| head.to_uppercase().chain(chars).collect())
                },
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

#[derive(Clone)]
struct Registration {
    profile: String,
    homeserver: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Accounts,
    Identity,
    Password,
    Remove,
    Unlock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickerMode {
    Commands,
    Profiles,
}

#[derive(Clone)]
struct RemovalMessage {
    attempt: u64,
    profile: String,
    result: Result<(), String>,
}

#[derive(Clone)]
struct LoginUi {
    accounts: Rc<RefCell<Accounts>>,
    bindings: SurfaceBindings<LoginAction>,
    interaction_epoch: Rc<Cell<u64>>,
    server: Input,
    user: Input,
    profile: Input,
    connection_settings: View,
    connection_toggle: Text,
    identity_group: View,
    password_step: View,
    methods: TabSelect,
    browser_mode: Rc<Cell<bool>>,
    browser_options: View,
    browser_toggle: Text,
    password: Custom<PasswordField>,
    unlock: UnlockUi,
    unlock_return: Rc<Cell<Step>>,
    password_group: View,
    summary_id: Text,
    summary_detail: Text,
    browser_group: View,
    browser_url: Text,
    browser_link: Rc<RefCell<String>>,
    callback_group: View,
    redirect: Input,
    status: Text,
    keyboard_help: Text,
    main_content: View,
    picker: View,
    picker_title: Text,
    picker_query: Input,
    picker_results: Select,
    picker_mode: Rc<Cell<Option<PickerMode>>>,
    picker_entries: Rc<RefCell<Vec<(String, String)>>>,
    picker_origin: Rc<RefCell<Option<Interaction>>>,
    picker_return_focus: Rc<RefCell<Option<opentui::widget::WeakWidget>>>,
    preference_label: Text,
    help_origin: Rc<RefCell<Option<Interaction>>>,
    help_focus: Rc<RefCell<Option<opentui::widget::WeakWidget>>>,
    _keyboard_subscription: Rc<opentui::app::AppProxy>,
    account_list: View,
    account_cards: Rc<RefCell<Vec<View>>>,
    account_index: Rc<Cell<usize>>,
    account_sidebar: View,
    form: View,
    panel: View,
    scroll: ScrollBox,
    title: Text,
    primary: View,
    primary_label: Text,
    auxiliary_actions: Rc<RefCell<Vec<Text>>>,
    secondary: Text,
    add_account: Text,
    step: Rc<Cell<Step>>,
    busy: Rc<Cell<bool>>,
    attempt: Rc<Cell<u64>>,
    enabled: Rc<Cell<bool>>,
    task: Rc<RefCell<Option<AuthTask>>>,
    registration: Rc<RefCell<Option<Registration>>>,
    connected: Rc<RefCell<Option<Connection>>>,
    result: Rc<RefCell<Option<Connection>>>,
    return_to: Option<String>,
    notification_attempt: Rc<Cell<Option<u64>>>,
    back: Rc<Cell<bool>>,
    active: Option<Connection>,
    removed_active: Rc<Cell<bool>>,
    active_revoked: Rc<Cell<bool>>,
    manage_accounts: Text,
    managing: Rc<Cell<bool>>,
    removal_group: View,
    removal_identity: Text,
    removing: Rc<RefCell<Option<Account>>>,
    supervisor: Rc<RefCell<SessionSupervisor>>,
}

fn action_label(app: &App, label: &str) -> Text {
    components::action_label(app, label, ActionRole::Secondary)
}

fn account_description(account: &super::accounts::Account) -> String {
    let host = if account.homeserver.is_empty() {
        account
            .user_id
            .split_once(':')
            .map(|(_, host)| host)
            .unwrap_or("Server discovery")
            .to_owned()
    } else {
        account
            .homeserver
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .to_owned()
    };
    let source = account.user_id.trim_start_matches('@').replacen(':', "-", 1);
    let generated: String = source
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '.' {
                character
            } else {
                '-'
            }
        })
        .take(96)
        .collect();
    let generated = generated.trim_matches(|character: char| !character.is_ascii_alphanumeric());
    let automatic = account.name == generated ||
        account.name.strip_prefix(&format!("{generated}-")).is_some_and(|suffix| {
            !suffix.is_empty() && suffix.chars().all(|character| character.is_ascii_digit())
        });
    if automatic {
        host
    } else {
        format!("{} · {host}", account.name)
    }
}

impl LoginUi {
    #[cfg(test)]
    fn build(app: &App, accounts: Accounts) -> Self {
        Self::build_with_return(app, accounts, None)
    }

    #[cfg(test)]
    fn build_with_return(app: &App, accounts: Accounts, return_to: Option<String>) -> Self {
        Self::build_with_active(app, accounts, return_to, None)
    }

    fn build_with_active(
        app: &App,
        accounts: Accounts,
        return_to: Option<String>,
        active: Option<Connection>,
    ) -> Self {
        let theme = app.theme();
        let has_accounts = !accounts.entries.is_empty();
        let server = Input::new(app).placeholder("Optional · matrix.example.org").height(1);
        let user = Input::new(app).placeholder("@you:example.com").height(1);
        let profile = Input::new(app).placeholder("Automatic").height(1);
        let connection_settings = View::new(app).gap(1).visible(false);
        let profile_group = input_frame(app, "Account name", &profile);
        connection_settings
            .add(&input_frame(app, "Homeserver", &server))
            .add(&profile_group);
        let connection_toggle = action_label(app, "Connection settings");
        let identity_group = View::new(app)
            .gap(1)
            .child(&input_frame(app, "Matrix ID", &user))
            .child(&connection_toggle)
            .child(&connection_settings);
        let enabled = Rc::new(Cell::new(true));
        let password = Custom::new(
            app,
            PasswordField::new(enabled.clone(), theme, "Enter your password")
                .with_app_instance(app.instance_id()),
        )
        .height(1)
        .focusable(true);
        let password_group = input_frame(app, "Password", &password);
        let summary_id = Text::new(app, "").bold().fg(theme.foreground).max_height(2);
        let summary_detail = Text::new(app, "").fg(theme.muted).max_height(2);
        let summary = View::new(app).child(&summary_id).child(&summary_detail);
        let methods = TabSelect::new(app)
            .options(["SSO", "OAuth"])
            .tab_width(12)
            .show_underline(false)
            .show_description(false)
            .show_arrows(false);
        methods.unbind("[").unbind("]");
        let browser_options = View::new(app)
            .gap(1)
            .child(&Text::new(app, "Choose your server’s browser sign-in method.").fg(theme.muted))
            .child(&methods)
            .visible(false);
        let browser_toggle = action_label(app, "Sign in with browser");
        let password_step = View::new(app)
            .gap(1)
            .child(&summary)
            .child(&password_group)
            .child(&browser_options);
        let form = View::new(app).child(&identity_group).child(&password_step);
        let browser_url = Text::new(app, "").fg(theme.muted).max_height(2).selectable(true);
        let redirect = Input::new(app)
            .placeholder("Paste the callback URL from your browser")
            .height(1);
        let callback_group = View::new(app).gap(1).child(&redirect).visible(false);
        let browser_group = View::new(app)
            .gap(1)
            .child(&browser_url)
            .child(&callback_group)
            .visible(false);
        let status = Text::new(app, "").fg(theme.muted).min_height(0).max_height(3);
        let manage_accounts = action_label(app, "Manage accounts");
        let removal_identity = Text::new(app, "").bold();
        let removal_group = View::new(app).gap(1).visible(false)
            .child(&removal_identity)
            .child(&Text::new(app, "Remove this account from ode and sign out its saved device session? Local encryption data will be kept. Your Matrix account will not be deleted.").fg(theme.muted));
        let account_list = View::new(app).gap(1);
        let account_sidebar = View::new(app).child(&account_list);
        let title = Text::new(app, "Sign in to Matrix").bold().fg(theme.foreground);
        let primary_label = Text::new(app, "Continue")
            .bold()
            .fg(primary_foreground(app))
            .align(Alignment::Center)
            .selectable(false)
            .width(Length::Percent(100.0));
        let primary = View::new(app)
            .border(BorderStyle::Rounded)
            .border_color(theme.accent)
            .bg(theme.accent)
            .height(3)
            .grow(1.0)
            .justify(Justify::Center)
            .focusable(true)
            .mouse_pointer(MousePointer::POINTER)
            .child(&primary_label);
        let secondary = action_label(app, "Back");
        let add_account = action_label(app, "+ Add account").grow(1.0);
        let panel = View::new(app)
            .width(Length::Percent(100.0))
            .max_width(64)
            .padding_x(2)
            .padding_y(1)
            .gap(1)
            .border(BorderStyle::Rounded)
            .border_color(theme.border)
            .bg(components::surface(&theme));
        let scroll = ScrollBox::new(app).grow(1.0);
        scroll.content_view().align_items(Align::Center).justify(Justify::Center);
        let unlock = UnlockUi::new(app);
        let picker_query = Input::new(app).placeholder("Search commands…").height(1);
        let picker_results = Select::new(app).height(6).show_description(false);
        let picker_title = Text::new(app, "Command palette").bold();
        let picker = View::new(app)
            .gap(1)
            .visible(false)
            .child(&picker_title)
            .child(&picker_query)
            .child(&picker_results)
            .child(&Text::new(app, "Enter selects · Esc returns").fg(theme.muted));
        let ui = Self {
            accounts: Rc::new(RefCell::new(accounts)),
            bindings: login_bindings(app),
            interaction_epoch: Rc::new(Cell::new(0)),
            server,
            user,
            profile,
            connection_settings,
            connection_toggle,
            identity_group,
            password_step,
            methods,
            browser_mode: Rc::new(Cell::new(false)),
            browser_options,
            browser_toggle,
            password,
            unlock,
            unlock_return: Rc::new(Cell::new(Step::Password)),
            password_group,
            summary_id,
            summary_detail,
            browser_group,
            browser_url,
            browser_link: Rc::new(RefCell::new(String::new())),
            callback_group,
            redirect,
            status,
            keyboard_help: Text::new(app, "Keyboard shortcuts")
                .fg(theme.muted)
                .wrap(WrapMode::Word)
                .shrink(0.0)
                .visible(false),
            main_content: View::new(app).gap(1),
            picker,
            picker_title,
            picker_query,
            picker_results,
            picker_mode: Rc::new(Cell::new(None)),
            picker_entries: Rc::new(RefCell::new(Vec::new())),
            picker_origin: Rc::new(RefCell::new(None)),
            picker_return_focus: Rc::new(RefCell::new(None)),
            preference_label: Text::new(
                app,
                format!("Preference profile: {}", super::preference_profiles::active_label()),
            )
            .fg(theme.muted),
            help_origin: Rc::new(RefCell::new(None)),
            help_focus: Rc::new(RefCell::new(None)),
            _keyboard_subscription: keyboard_surfaces::subscribe_generation(app),
            account_list,
            account_cards: Rc::new(RefCell::new(vec![])),
            account_index: Rc::new(Cell::new(0)),
            account_sidebar,
            form,
            panel,
            scroll,
            title,
            primary,
            primary_label,
            auxiliary_actions: Rc::new(RefCell::new(Vec::new())),
            secondary,
            add_account,
            step: Rc::new(Cell::new(Step::Identity)),
            busy: Rc::new(Cell::new(false)),
            attempt: Rc::new(Cell::new(0)),
            enabled,
            task: Rc::new(RefCell::new(None)),
            registration: Rc::new(RefCell::new(None)),
            connected: Rc::new(RefCell::new(None)),
            result: Rc::new(RefCell::new(None)),
            return_to,
            notification_attempt: Rc::new(Cell::new(None)),
            back: Rc::new(Cell::new(false)),
            active,
            removed_active: Rc::new(Cell::new(false)),
            active_revoked: Rc::new(Cell::new(false)),
            manage_accounts,
            managing: Rc::new(Cell::new(false)),
            removal_group,
            removal_identity,
            removing: Rc::new(RefCell::new(None)),
            supervisor: Rc::new(RefCell::new(SessionSupervisor::default())),
        };
        let owner = app.downgrade();
        let panel = ui.panel.downgrade_typed();
        let controller = ui.panel.id();
        let attempt = Rc::downgrade(&ui.attempt);
        let interaction_epoch = Rc::downgrade(&ui.interaction_epoch);
        let ordinary_inputs: Vec<_> = [&ui.server, &ui.user, &ui.profile, &ui.redirect]
            .into_iter()
            .map(|input| (input.id(), input.downgrade()))
            .collect();
        let password_target = (ui.password.id(), ui.password.downgrade());
        let unlock_targets = [
            (ui.unlock.passphrase.id(), ui.unlock.passphrase.downgrade()),
            (ui.unlock.confirmation.id(), ui.unlock.confirmation.downgrade()),
        ];
        let method_target = (ui.methods.id(), ui.methods.downgrade());
        let account_targets = Rc::downgrade(&ui.account_cards);
        let busy = Rc::downgrade(&ui.busy);
        let redirect_id = ui.redirect.id();
        let unlock_prompt = ui.unlock.prompt_state();
        let step = Rc::downgrade(&ui.step);
        let picker = ui.picker.downgrade_typed();
        ui.bindings.set_availability(move |operation, invocation| {
            let owner = owner.upgrade().ok_or_else(|| {
                "The originating sign-in session is no longer available.".to_owned()
            })?;
            let panel = panel.upgrade().ok_or_else(|| {
                "The originating sign-in controller is no longer available.".to_owned()
            })?;
            if !panel.is_shown() || !super::dialog::is_attached(&owner, &panel) {
                return Err("The originating sign-in controller has been replaced.".into());
            }
            let attempt = attempt.upgrade().ok_or_else(|| {
                "The originating sign-in session is no longer available.".to_owned()
            })?;
            let epoch = interaction_epoch.upgrade().ok_or_else(|| {
                "The originating sign-in session is no longer available.".to_owned()
            })?;
            if invocation.origin.app_instance != owner.instance_id() ||
                invocation.origin.session !=
                    login_session(owner.instance_id(), controller, attempt.get(), epoch.get())
            {
                return Err("The originating sign-in interaction has been replaced.".into());
            }
            if matches!(operation, LoginAction::Profiles) &&
                !super::preference_profiles::available()
            {
                return Err("Preference profiles are unavailable until configuration loads.".into());
            }
            if matches!(
                operation,
                LoginAction::CloseOverlay |
                    LoginAction::AcceptOverlay |
                    LoginAction::OverlayNext |
                    LoginAction::OverlayPrevious
            ) && picker.upgrade().is_none_or(|picker| !picker.is_shown())
            {
                return Err("The originating command picker is no longer available.".into());
            }
            let id = invocation.origin.instance as u32;
            let (requires_target, target) = match operation {
                LoginAction::Editor(_) => {
                    (
                        true,
                        ordinary_inputs
                            .iter()
                            .find(|(target, _)| *target == id)
                            .and_then(|(_, weak)| weak.upgrade()),
                    )
                },
                LoginAction::Primary => {
                    (
                        true,
                        [&password_target, &method_target]
                            .into_iter()
                            .find(|(target, _)| *target == id)
                            .and_then(|(_, weak)| weak.upgrade()),
                    )
                },
                LoginAction::Unlock => {
                    (
                        true,
                        unlock_targets
                            .iter()
                            .find(|(target, _)| *target == id)
                            .and_then(|(_, weak)| weak.upgrade()),
                    )
                },
                LoginAction::Method(_) => {
                    (true, (method_target.0 == id).then(|| method_target.1.upgrade()).flatten())
                },
                LoginAction::Remove | LoginAction::AccountNext | LoginAction::AccountPrevious => {
                    (
                        true,
                        account_targets.upgrade().and_then(|cards| {
                            cards.borrow().iter().find(|card| card.id() == id).map(Widget::as_any)
                        }),
                    )
                },
                _ => (false, None),
            };
            if requires_target &&
                target.is_none_or(|control| {
                    !control.is_shown() ||
                        !control.is_focusable() ||
                        !super::dialog::is_attached(&owner, &control)
                })
            {
                return Err("The originating sign-in control is no longer available.".into());
            }
            if matches!(operation, LoginAction::Unlock) {
                return if step.upgrade().is_some_and(|step| step.get() == Step::Unlock) &&
                    unlock_prompt.upgrade().is_some_and(|prompt| prompt.borrow().is_some())
                {
                    Ok(())
                } else {
                    Err("This unlock prompt is no longer active.".into())
                };
            }
            let blocked = match operation {
                LoginAction::Editor(_) => invocation.origin.instance as u32 != redirect_id,
                LoginAction::Primary |
                LoginAction::Remove |
                LoginAction::AccountNext |
                LoginAction::AccountPrevious |
                LoginAction::Method(_) => true,
                _ => false,
            };
            if blocked && busy.upgrade().is_some_and(|busy| busy.get()) {
                Err("Wait for the current account operation to finish.".into())
            } else {
                Ok(())
            }
        });
        ui.render_accounts(app);
        let header = View::new(app)
            .row()
            .gap(2)
            .align_items(Align::Center)
            .child(&ui.title.grow(1.0))
            .child(&ui.action_button(app, "Keyboard help", {
                let ui = ui.clone();
                move |cx| ui.toggle_keyboard_help(cx)
            }))
            .child(&ui.secondary);
        let actions = View::new(app)
            .row()
            .gap(2)
            .align_items(Align::Center)
            .child(&ui.primary)
            .child(&ui.add_account)
            .child(&ui.manage_accounts);
        ui.main_content
            .add(&header)
            .add(&ui.account_sidebar)
            .add(&ui.form)
            .add(&ui.removal_group)
            .add(&ui.unlock.group)
            .add(&ui.browser_group)
            .add(&actions)
            .add(&ui.browser_toggle);
        let profile_controls = View::new(app)
            .row()
            .gap(2)
            .align_items(Align::Center)
            .child(&ui.preference_label.grow(1.0))
            .child(&ui.action_button(app, "Commands", {
                let ui = ui.clone();
                move |cx| ui.open_picker(cx, PickerMode::Commands)
            }));
        ui.panel
            .add(&ui.main_content)
            .add(&ui.picker)
            .add(&profile_controls)
            .add(&ui.status)
            .add(&ui.keyboard_help);
        ui.scroll.add(&ui.panel);
        app.root().add(&ui.scroll);
        activate(&ui.primary, {
            let ui = ui.clone();
            move |cx| ui.primary_action(cx)
        });
        activate(&ui.secondary, {
            let ui = ui.clone();
            move |cx| ui.go_back(cx)
        });
        activate(&ui.add_account, {
            let ui = ui.clone();
            move |cx| ui.new_account(cx)
        });
        activate(&ui.manage_accounts, {
            let ui = ui.clone();
            move |cx| {
                if !ui.busy.get() {
                    ui.managing.set(!ui.managing.get());
                    ui.show_accounts(cx);
                }
            }
        });
        activate(&ui.connection_toggle, {
            let ui = ui.clone();
            move |_| {
                if ui.busy.get() {
                    return;
                }
                let visible = !ui.connection_settings.is_visible();
                ui.connection_settings.visible(visible);
                if visible {
                    ui.server.focus();
                } else {
                    ui.connection_toggle.focus();
                }
            }
        });
        activate(&ui.browser_toggle, {
            let ui = ui.clone();
            move |cx| {
                if ui.busy.get() {
                    return;
                }
                ui.browser_mode.set(!ui.browser_mode.get());
                ui.update_method(cx);
                if ui.browser_mode.get() {
                    ui.methods.focus();
                } else {
                    ui.password.focus();
                }
            }
        });
        activate(&ui.unlock.alternative, {
            let ui = ui.clone();
            move |cx| {
                if ui.unlock.choose_passphrase() {
                    ui.title.set_text(ui.unlock.title());
                    ui.status.set_text("");
                    ui.update_actions(cx);
                }
            }
        });
        let browser_tools = View::new(app).row().gap(2);
        browser_tools.add(&ui.action_button(app, "Copy link", {
            let ui = ui.clone();
            move |cx| {
                if cx.copy_to_clipboard(&ui.browser_link.borrow()) {
                    ui.status.set_text("Sign-in link copied.");
                } else {
                    ui.browser_url.max_height(Length::Undefined);
                    ui.status.set_text("Clipboard unavailable. Select the full link above.");
                }
            }
        }));
        browser_tools.add(&ui.action_button(app, "Paste callback…", {
            let ui = ui.clone();
            move |_| {
                ui.callback_group.visible(true);
                ui.redirect.focus();
            }
        }));
        ui.browser_group.add(&browser_tools);
        ui.callback_group.add(&ui.action_button(app, "Use callback", {
            let ui = ui.clone();
            move |_| ui.send_redirect()
        }));
        ui.bind(app);
        ui.responsive(app);
        let selected = ui.return_to.clone().or_else(|| ui.accounts.borrow().selected.clone());
        if let Some(name) = selected {
            ui.fill(&name);
        }
        if has_accounts {
            ui.show_accounts(app);
        } else {
            ui.show_identity(app);
        }
        if let Some(notice) = super::preference_profiles::notice() &&
            ui.status.text().is_empty()
        {
            ui.status.set_text(notice);
        }
        keyboard_surfaces::activate_current()
            .expect("the complete login binding generation must validate");
        ui
    }

    fn render_accounts(&self, app: &App) {
        self.account_list.clear();
        self.account_cards.borrow_mut().clear();
        let theme = app.theme();
        let entries = self.accounts.borrow().entries.clone();
        for (index, account) in entries.iter().enumerate() {
            let current = if self.return_to.as_ref() == Some(&account.name) {
                "  · current"
            } else {
                ""
            };
            let label = Text::new(app, format!("{}{current}", account.user_id))
                .bold()
                .selectable(false);
            let card = View::new(app)
                .border(BorderStyle::Rounded)
                .border_color(theme.border)
                .focus_border_color(theme.focus)
                .height(4)
                .padding_x(1)
                .focusable(true)
                .mouse_pointer(MousePointer::POINTER)
                .child(&label)
                .child(
                    &Text::new(app, account_description(account))
                        .fg(theme.muted)
                        .selectable(false),
                );
            card.on_focus({
                let ui = self.clone();
                let name = account.name.clone();
                let identity = format!("{}{current}", account.user_id);
                let label = label.clone();
                move |_, focused| {
                    label.set_text(format!("{}{identity}", if focused { "› " } else { "" }));
                    if focused && !ui.busy.get() {
                        ui.fill(&name);
                    }
                }
            });
            activate(&card, {
                let ui = self.clone();
                move |cx| {
                    if !ui.busy.get() {
                        ui.account_index.set(index);
                        if ui.managing.get() {
                            ui.open_remove(cx);
                        } else {
                            ui.open_account(cx);
                        }
                    }
                }
            });
            self.account_list.add(&card);
            self.account_cards.borrow_mut().push(card);
        }
    }

    fn open_picker(&self, app: &App, mode: PickerMode) {
        if self.picker_mode.get().is_none() {
            *self.picker_origin.borrow_mut() = Some(self.keyboard_interaction(app));
            *self.picker_return_focus.borrow_mut() =
                app.focused().map(|control| control.downgrade());
        }
        self.bindings.cancel_pending();
        self.picker_mode.set(Some(mode));
        self.keyboard_help.visible(false);
        self.main_content.visible(false);
        self.picker.visible(true);
        self.picker_title.set_text(if mode == PickerMode::Commands {
            "Command palette"
        } else {
            "Switch preference profile"
        });
        self.picker_query.placeholder(if mode == PickerMode::Commands {
            "Search commands…"
        } else {
            "Search preference profiles…"
        });
        self.picker_query.set_value("");
        self.render_picker();
        self.picker_query.focus();
    }

    fn render_picker(&self) {
        let Some(mode) = self.picker_mode.get() else {
            return;
        };
        let query = self.picker_query.value().trim().to_lowercase();
        let entries: Vec<(String, String)> = match mode {
            PickerMode::Commands => {
                vec![
                    ("profiles.switch".into(), "Switch preference profile…".into()),
                    ("help.shortcuts".into(), "Keyboard shortcuts".into()),
                    ("app.quit".into(), "Quit ode".into()),
                ]
            },
            PickerMode::Profiles => {
                super::preference_profiles::entries()
                    .into_iter()
                    .map(|(id, label, selected)| {
                        (
                            id,
                            if selected {
                                format!("{label} · active")
                            } else {
                                label
                            },
                        )
                    })
                    .collect()
            },
        }
        .into_iter()
        .filter(|(id, label)| {
            query.is_empty() ||
                label.to_lowercase().contains(&query) ||
                id.to_lowercase().contains(&query)
        })
        .collect();
        let selected = self
            .picker_entries
            .borrow()
            .get(self.picker_results.selected())
            .map(|(id, _)| id.clone());
        let selected = selected
            .and_then(|selected| entries.iter().position(|(id, _)| id == &selected))
            .or_else(|| {
                (mode == PickerMode::Profiles)
                    .then(|| entries.iter().position(|(_, label)| label.ends_with(" · active")))
                    .flatten()
            })
            .unwrap_or(0);
        self.picker_results
            .options(entries.iter().map(|(_, label)| label.clone()))
            .select(selected);
        *self.picker_entries.borrow_mut() = entries;
    }

    fn close_picker(&self, app: &App) {
        self.bindings.cancel_pending();
        self.picker_mode.set(None);
        self.picker.visible(false);
        self.main_content.visible(true);
        self.picker_query.set_value("");
        self.picker_entries.borrow_mut().clear();
        let focus = self
            .picker_return_focus
            .borrow_mut()
            .take()
            .and_then(|focus| focus.upgrade());
        if let Some(focus) = focus.filter(|focus| {
            focus.is_shown() && focus.is_focusable() && super::dialog::is_attached(app, focus)
        }) {
            focus.focus();
        } else {
            self.primary.focus();
        }
    }

    fn accept_picker(&self, app: &App) {
        let Some(mode) = self.picker_mode.get() else {
            return;
        };
        let Some((id, _)) =
            self.picker_entries.borrow().get(self.picker_results.selected()).cloned()
        else {
            return;
        };
        if mode == PickerMode::Profiles {
            match super::preference_profiles::switch(&id) {
                Ok(message) => {
                    appearance::refresh_auto(app);
                    self.retheme(app);
                    self.close_picker(app);
                    self.preference_label.set_text(format!(
                        "Preference profile: {}",
                        super::preference_profiles::active_label()
                    ));
                    self.status.set_text(message);
                },
                Err(reason) => {
                    self.status.set_text(reason);
                },
            }
            return;
        }
        let Some(origin) = self.picker_origin.borrow().clone() else {
            return;
        };
        let selected = self.bindings.invoke(&id, super::keyboard::Argument::None, origin.clone());
        match selected {
            Selection::Action(LoginAction::Profiles) => self.open_picker(app, PickerMode::Profiles),
            Selection::Action(LoginAction::Help) => {
                let focus = self.picker_return_focus.borrow().clone();
                self.close_picker(app);
                *self.help_origin.borrow_mut() = Some(origin);
                *self.help_focus.borrow_mut() = focus;
                self.render_keyboard_help(app);
                self.keyboard_help.visible(true);
            },
            Selection::Action(action) => {
                self.close_picker(app);
                self.perform_keyboard_action(app, action, &origin);
            },
            Selection::Unavailable(reason) => {
                self.status.set_text(reason);
            },
            _ => {},
        }
    }

    fn toggle_keyboard_help(&self, app: &App) {
        if self.keyboard_help.is_visible() {
            self.keyboard_help.visible(false);
            return;
        }
        *self.help_origin.borrow_mut() = Some(self.keyboard_interaction(app));
        *self.help_focus.borrow_mut() = app.focused().map(|control| control.downgrade());
        self.render_keyboard_help(app);
        self.keyboard_help.visible(true);
    }

    fn render_keyboard_help(&self, app: &App) {
        let Some(origin) = self.help_origin.borrow().clone() else {
            return;
        };
        let live = self
            .help_focus
            .borrow()
            .as_ref()
            .and_then(|weak| weak.upgrade())
            .is_some_and(|control| control.is_shown() && super::dialog::is_attached(app, &control)) &&
            origin.session == self.keyboard_session(app);
        let mut grouped: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for binding in keyboard_surfaces::query_winners(&origin) {
            let action = binding.action.unwrap_or_else(|| "input.blocked".into());
            grouped.entry(action).or_default().push(shortcut_label(&binding.key));
        }
        let mut text = format!(
            "Keyboard shortcuts\nOrigin: {}\nSecrets support restricted editing; secret text never enters undo, clipboard export, or diagnostics.\n",
            origin.path.join(" → ")
        );
        for (action, keys) in grouped {
            let availability = if !live {
                " · origin unavailable".to_owned()
            } else {
                let available = if action == "input.blocked" {
                    Ok(())
                } else {
                    keyboard_surfaces::invocation_availability(&super::keyboard::Invocation {
                        action: action.clone(),
                        argument: super::keyboard::Argument::None,
                        target: origin.target.clone(),
                        origin: origin.clone(),
                    })
                };
                available.err().map_or(String::new(), |reason| format!(" · {reason}"))
            };
            text.push_str(&format!(
                "{} · {}{}\n",
                keys.join(" / "),
                action.replace(['.', '_'], " "),
                availability
            ));
        }
        self.keyboard_help.set_text(text);
    }

    fn bump_keyboard_epoch(&self) {
        self.interaction_epoch.set(self.interaction_epoch.get().wrapping_add(1));
    }

    fn keyboard_session(&self, app: &App) -> u64 {
        login_session(
            app.instance_id(),
            self.panel.id(),
            self.attempt.get(),
            self.interaction_epoch.get(),
        )
    }

    fn keyboard_interaction(&self, cx: &App) -> Interaction {
        if self.picker_mode.get().is_some() {
            let focused = cx.focused();
            let query = self.picker_query.is_focused();
            return Interaction {
                path: vec![
                    "app".into(),
                    "palette".into(),
                    if query {
                        "palette.query".into()
                    } else {
                        "palette.results".into()
                    },
                ],
                instance: cx.focus_generation().rotate_left(32) ^
                    focused.map_or(0, |focus| u64::from(focus.id())),
                app_instance: cx.instance_id(),
                session: self.keyboard_session(cx),
                capabilities: [if query { "editable" } else { "selectable" }.to_owned()]
                    .into_iter()
                    .collect(),
                facts: if query {
                    ["editing".to_owned()].into_iter().collect()
                } else {
                    Default::default()
                },
                ..Default::default()
            };
        }
        let editor = [&self.server, &self.user, &self.profile, &self.redirect]
            .into_iter()
            .find(|input| input.is_focused());
        let focused = cx.focused();
        let mut path = vec!["app".into(), "login".into()];
        if editor.is_some() {
            path.push("login.query".into());
        } else if self.password.is_focused() {
            path.push("secret".into());
        } else if self.unlock.passphrase.is_focused() || self.unlock.confirmation.is_focused() {
            path.push("secret".into());
            path.push("unlock.secret".into());
        } else if self.methods.is_focused() {
            path.push("login.methods".into());
        } else if focused.as_ref().is_some_and(|focus| {
            self.account_cards.borrow().iter().any(|card| card.id() == focus.id())
        }) {
            path.push("login.accounts".into());
        }
        if self.step.get() == Step::Remove {
            path.push("login.account_removal".into());
        }
        let secret_focused = self.password.is_focused() ||
            self.unlock.passphrase.is_focused() ||
            self.unlock.confirmation.is_focused();
        let mut capabilities = std::collections::BTreeSet::new();
        if secret_focused {
            capabilities.insert("secret_editable".into());
        }
        if self.methods.is_focused() || path.iter().any(|context| context == "login.accounts") {
            capabilities.insert("selectable".into());
        }
        if self.scroll.is_focused() {
            capabilities.insert("scrollable".into());
        }

        if editor.is_some() {
            capabilities.insert("editable".into());
        }
        if focused.as_ref().is_some_and(components::is_activatable) {
            capabilities.insert("activatable".into());
        }
        Interaction {
            path,
            instance: cx.focus_generation().rotate_left(32) ^
                focused.map_or(0, |focus| u64::from(focus.id())),
            app_instance: cx.instance_id(),
            session: self.keyboard_session(cx),
            capabilities,
            facts: {
                let mut facts = std::collections::BTreeSet::new();
                if self.keyboard_help.is_visible() {
                    facts.insert("help.visible".into());
                }
                if editor.is_some() || secret_focused {
                    facts.insert("editing".into());
                }
                facts
            },
            ..Default::default()
        }
    }

    fn keyboard_key(&self, cx: &mut Cx<'_>, key: &KeyEvent) {
        if !self.panel.is_shown() || !super::dialog::is_attached(cx, &self.panel) {
            return;
        }
        if let Some(mut focus) = cx.focused() {
            loop {
                if focus.id() == self.panel.id() {
                    break;
                }
                let Some(parent) = focus.parent() else {
                    return;
                };
                focus = parent;
            }
        }
        if self.keyboard_help.is_visible() {
            self.render_keyboard_help(cx);
        }
        let editor = [&self.server, &self.user, &self.profile, &self.redirect]
            .into_iter()
            .find(|input| input.is_focused());
        let interaction = self.keyboard_interaction(cx);
        keyboard_surfaces::begin_event(key, interaction.clone());
        let selection = self.bindings.dispatch_with_argument(key, interaction.clone());
        let (action, argument) = match selection {
            Selection::Action(action) => action,
            Selection::NoMatch => {
                if self.busy.get() &&
                    (editor.is_some_and(|input| input.id() != self.redirect.id()) ||
                        self.methods.is_focused() ||
                        self.password.is_focused())
                {
                    cx.prevent_default();
                    cx.stop_propagation();
                }
                return;
            },
            Selection::Unavailable(reason) => {
                self.status.set_text(reason);
                cx.prevent_default();
                cx.stop_propagation();
                return;
            },
            _ => {
                cx.prevent_default();
                cx.stop_propagation();
                return;
            },
        };
        self.perform_keyboard_action_with_argument(cx, action, &interaction, &argument);

        cx.prevent_default();
        cx.stop_propagation();
    }

    fn perform_keyboard_action(&self, app: &App, action: LoginAction, origin: &Interaction) {
        self.perform_keyboard_action_with_argument(
            app,
            action,
            origin,
            &super::keyboard::Argument::None,
        );
    }

    fn perform_keyboard_action_with_argument(
        &self,
        app: &App,
        action: LoginAction,
        origin: &Interaction,
        argument: &super::keyboard::Argument,
    ) {
        if origin.app_instance != app.instance_id() || origin.session != self.keyboard_session(app)
        {
            self.status
                .set_text("The originating sign-in interaction has been replaced.");
            return;
        }
        let editor =
            [&self.server, &self.user, &self.profile, &self.redirect]
                .into_iter()
                .find(|input| {
                    input.id() == origin.instance as u32 &&
                        input.is_shown() &&
                        super::dialog::is_attached(app, *input)
                });
        match action {
            LoginAction::Help => self.toggle_keyboard_help(app),
            LoginAction::Palette => self.open_picker(app, PickerMode::Commands),
            LoginAction::Profiles => self.open_picker(app, PickerMode::Profiles),
            LoginAction::CloseOverlay => self.close_picker(app),
            LoginAction::AcceptOverlay => self.accept_picker(app),
            LoginAction::OverlayNext | LoginAction::OverlayPrevious => {
                keyboard_surfaces::perform_select_navigation(
                    &self.picker_results,
                    if matches!(action, LoginAction::OverlayNext) {
                        SelectAction::MoveDown
                    } else {
                        SelectAction::MoveUp
                    },
                    argument,
                );
                self.picker_results.focus();
            },
            LoginAction::CloseHelp => {
                self.keyboard_help.visible(false);
            },
            LoginAction::Copy => {
                if let Some(input) = editor {
                    let selected = input.selected_text();
                    if !selected.is_empty() && !app.copy_to_clipboard(&selected) {
                        self.status.set_text("Clipboard is unavailable.");
                    }
                }
            },
            LoginAction::Quit => app.quit(),
            LoginAction::Back => self.go_back(app),
            LoginAction::FocusNext | LoginAction::FocusPrevious
                if self.picker_mode.get().is_some() =>
            {
                if self.picker_query.is_focused() {
                    self.picker_results.focus();
                } else {
                    self.picker_query.focus();
                }
            },
            LoginAction::FocusNext => app.focus_next(),
            LoginAction::FocusPrevious => app.focus_previous(),
            LoginAction::Primary => self.primary_action(app),
            LoginAction::Unlock => self.submit_unlock(app),
            LoginAction::Remove => {
                if let Some(index) = self
                    .account_cards
                    .borrow()
                    .iter()
                    .position(|card| card.id() == origin.instance as u32)
                {
                    self.account_index.set(index);
                    self.open_remove(app);
                } else {
                    self.status.set_text("The originating account is no longer available.");
                }
            },
            LoginAction::AccountNext | LoginAction::AccountPrevious => {
                if !self.busy.get() {
                    let count = self.account_cards.borrow().len();
                    let Some(index) = self
                        .account_cards
                        .borrow()
                        .iter()
                        .position(|card| card.id() == origin.instance as u32)
                    else {
                        return;
                    };
                    let amount = match argument {
                        super::keyboard::Argument::Integer(amount) => {
                            usize::try_from(*amount).unwrap_or(1)
                        },
                        _ => 1,
                    };
                    let next = if matches!(action, LoginAction::AccountNext) {
                        index.saturating_add(amount).min(count.saturating_sub(1))
                    } else {
                        index.saturating_sub(amount)
                    };
                    if let Some(card) = self.account_cards.borrow().get(next) {
                        card.focus();
                    }
                }
            },
            LoginAction::Editor(operation) => {
                if let Some(input) = editor {
                    input.perform(operation);
                }
            },
            LoginAction::Method(operation) => {
                if self.busy.get() {
                    self.status.set_text("Wait for the current account operation to finish.");
                } else {
                    if let super::keyboard::Argument::Integer(amount) = argument {
                        let current = self.methods.selected();
                        let amount = usize::try_from(*amount).unwrap_or(1);
                        let target = match operation {
                            TabSelectAction::MoveLeft => current.saturating_sub(amount),
                            TabSelectAction::MoveRight => {
                                current
                                    .saturating_add(amount)
                                    .min(self.methods.option_count().saturating_sub(1))
                            },
                            TabSelectAction::SelectCurrent => {
                                self.methods.perform(operation);
                                return;
                            },
                        };
                        if target < current {
                            self.methods.select(target + 1).perform(TabSelectAction::MoveLeft);
                        } else if target > current {
                            self.methods.select(target - 1).perform(TabSelectAction::MoveRight);
                        }
                    } else {
                        self.methods.perform(operation);
                    }
                }
            },
        }
    }

    fn bind(&self, app: &App) {
        let ui = self.clone();
        keyboard_surfaces::bind_input_with_origin(
            app,
            &self.picker_query,
            "palette.query",
            move |app| ui.keyboard_interaction(app),
        );
        let ui = self.clone();
        keyboard_surfaces::bind_select_with_origin(
            app,
            &self.picker_results,
            "palette.results",
            move |app| ui.keyboard_interaction(app),
        );
        let ui = self.clone();
        self.picker_query.on_change(move |_, _| ui.render_picker());
        let ui = self.clone();
        self.picker_results.on_select(move |cx, _, _| ui.accept_picker(cx));
        for input in [&self.server, &self.user, &self.profile, &self.redirect] {
            input.set_keymap(opentui::input::Keymap::new());
        }
        self.methods.set_keymap(opentui::input::Keymap::new());
        for control in [
            self.server.as_any(),
            self.user.as_any(),
            self.profile.as_any(),
            self.redirect.as_any(),
            self.password.as_any(),
            self.unlock.passphrase.as_any(),
            self.unlock.confirmation.as_any(),
            self.methods.as_any(),
        ] {
            let bindings = self.bindings.clone();
            control.on_paste(move |_, _| bindings.cancel_pending());
        }

        let ui = self.clone();
        app.on_message(move |cx, message: &AuthMessage| {
            if message.attempt == ui.attempt.get() && ui.busy.get() {
                ui.receive(cx, &message.event);
            }
        });
        let ui = self.clone();
        app.on_message(move |cx, message: &RemovalMessage| {
            if message.attempt == ui.attempt.get() &&
                ui.busy.get() &&
                ui.removing
                    .borrow()
                    .as_ref()
                    .is_some_and(|account| account.name == message.profile)
            {
                ui.finish_removal(cx, message);
            }
        });
        let ui = self.clone();
        self.primary.on_focus(move |cx, focused| {
            ui.style_primary(cx);
            if ui.step.get() == Step::Remove && !ui.busy.get() {
                ui.primary_label.set_text(if focused {
                    "› Remove account"
                } else {
                    "Remove account"
                });
            }
        });
        let ui = self.clone();
        self.methods.on_change(move |cx, _, _| {
            if !ui.busy.get() {
                ui.update_actions(cx);
            }
        });
        for input in [&self.server, &self.user, &self.profile] {
            let ui = self.clone();
            input.on_submit(move |cx, _| ui.primary_action(cx));
            let ui = self.clone();
            input.on_paste(move |cx, _| {
                if ui.busy.get() {
                    cx.stop_propagation();
                }
            });
        }
        let ui = self.clone();
        self.methods.on_mouse(move |cx, _| {
            if ui.busy.get() {
                cx.stop_propagation();
                cx.prevent_default();
            }
        });
        let ui = self.clone();
        self.redirect.on_submit(move |_, _| ui.send_redirect());
        let ui = self.clone();
        app.on_key_capture(move |cx, key| ui.keyboard_key(cx, key));
        let ui = self.clone();
        keyboard_surfaces::bind_scroll_with_origin(app, &self.scroll, "login", move |app| {
            ui.keyboard_interaction(app)
        });
        let ui = self.clone();
        app.on_message(move |cx, _: &keyboard_surfaces::GenerationChanged| {
            ui.preference_label.set_text(format!(
                "Preference profile: {}",
                super::preference_profiles::active_label()
            ));
            ui.render_picker();
            if ui.keyboard_help.is_visible() {
                ui.render_keyboard_help(cx);
            }
        });
        let status = self.status.downgrade_typed();
        app.on_message(move |cx, message: &keyboard_surfaces::GenerationRejected| {
            if let Some(status) = status.upgrade() {
                status
                    .fg(cx.theme().error)
                    .set_text(format!("Keyboard bindings unchanged: {}", message.0));
            }
        });
        let ui = self.clone();
        app.on_resize(move |cx, _, _| ui.responsive(cx));
        let ui = self.clone();
        app.on_theme_mode(move |cx, _| {
            appearance::refresh_auto(cx);
            ui.retheme(cx);
        });
        let ui = self.clone();
        app.on_color_scheme(move |cx| {
            cx.refresh_palette();
            appearance::refresh_auto(cx);
            ui.retheme(cx);
        });
        let ui = self.clone();
        app.on_palette(move |cx, _| {
            appearance::refresh_auto(cx);
            ui.retheme(cx);
        });
        app.on_terminal_focus(|cx, focused| {
            if focused {
                cx.refresh_palette();
            }
        });
    }

    fn action_button(
        &self,
        app: &App,
        label: &str,
        action: impl Fn(&mut Cx<'_>) + 'static,
    ) -> Text {
        let text = components::action_text(app, label, ActionRole::Secondary, action);
        self.auxiliary_actions.borrow_mut().push(text.clone());
        text
    }

    fn style_primary(&self, app: &App) {
        let role = if self.step.get() == Step::Remove {
            ActionRole::Destructive
        } else {
            ActionRole::Primary
        };
        let (foreground, background) = components::filled_action_colors(app, role);
        self.primary.bg(background).border_color(if self.primary.is_focused() {
            app.theme().foreground
        } else {
            background
        });
        self.primary_label.fg(foreground);
    }

    fn retheme(&self, app: &App) {
        self.keyboard_help.fg(app.theme().muted);
        let theme = app.theme();
        self.panel.bg(components::surface(&theme)).border_color(theme.border);
        self.title.fg(theme.foreground);
        self.summary_id.fg(theme.foreground);
        self.summary_detail.fg(theme.muted);
        self.password.update(|field| field.theme = theme);
        self.unlock.retheme(app);
        self.update_actions(app);
        for control in self.auxiliary_actions.borrow().iter() {
            components::restyle_action(app, control, ActionRole::Secondary);
        }
    }

    fn responsive(&self, app: &App) {
        self.scroll.content_view().min_height(app.size().1);
        self.panel
            .max_width(app.size().0.saturating_sub(2).min(64))
            .padding_x(if app.size().0 < 50 { 1 } else { 2 });
        self.update_actions(app);
    }

    fn update_method(&self, app: &App) {
        self.password_group.visible(!self.browser_mode.get());
        self.browser_options.visible(self.browser_mode.get());
        self.browser_toggle.set_text(if self.browser_mode.get() {
            "Use a password instead"
        } else {
            "Sign in with browser"
        });
        self.browser_group.visible(!self.browser_link.borrow().is_empty());
        self.update_actions(app);
    }

    fn update_actions(&self, app: &App) {
        let busy = self.busy.get();
        let browser = !self.browser_link.borrow().is_empty();
        self.manage_accounts
            .visible(self.step.get() == Step::Accounts && !busy)
            .set_text(if self.managing.get() {
                "Done managing"
            } else {
                "Manage accounts"
            });
        self.primary_label.set_text(if self.step.get() == Step::Unlock {
            self.unlock.action_label()
        } else if self.step.get() == Step::Remove {
            if busy {
                "Removing…"
            } else if self.primary.is_focused() {
                "› Remove account"
            } else {
                "Remove account"
            }
        } else if self.connected.borrow().is_some() {
            "Save and continue"
        } else if busy && browser {
            "Open browser"
        } else if busy {
            "Signing in…"
        } else if self.step.get() == Step::Identity {
            "Continue"
        } else if self.browser_mode.get() {
            "Continue in browser"
        } else {
            "Sign in"
        });
        self.primary
            .visible(self.step.get() != Step::Accounts || (busy && browser))
            .focusable(if self.step.get() == Step::Unlock {
                self.unlock.ready()
            } else {
                !busy || browser
            });
        self.add_account.visible(self.step.get() == Step::Accounts && !busy);
        self.browser_toggle.visible(self.step.get() == Step::Password && !busy);
        self.secondary.set_text(
            if self.step.get() == Step::Unlock &&
                self.unlock_return.get() == Step::Remove &&
                !self.unlock.ready()
            {
                "Please wait…"
            } else if self.step.get() == Step::Remove {
                if busy {
                    "Please wait…"
                } else if self.secondary.is_focused() {
                    "› Cancel"
                } else {
                    "Cancel"
                }
            } else if busy {
                "Cancel"
            } else if self.step.get() == Step::Accounts {
                if self.return_to.is_some() {
                    "← Back to chat"
                } else {
                    "Quit"
                }
            } else if self.step.get() == Step::Identity && self.accounts.borrow().entries.is_empty()
            {
                "Quit"
            } else {
                "← Back"
            },
        );
        for control in [
            &self.connection_toggle,
            &self.browser_toggle,
            &self.manage_accounts,
            &self.secondary,
            &self.add_account,
        ] {
            components::restyle_action(app, control, ActionRole::Secondary);
        }
        components::set_action_enabled(
            app,
            &self.secondary,
            ActionRole::Secondary,
            !(busy &&
                (self.step.get() == Step::Remove ||
                    (self.step.get() == Step::Unlock &&
                        self.unlock_return.get() == Step::Remove &&
                        !self.unlock.ready()))),
        );
        self.style_primary(app);
    }

    fn show_identity(&self, app: &App) {
        self.unlock.clear();
        self.removal_group.visible(false);
        self.bump_keyboard_epoch();
        self.step.set(Step::Identity);
        self.account_sidebar.visible(false);
        self.form.visible(true);
        self.identity_group.visible(true);
        self.password_step.visible(false);
        self.browser_group.visible(false);
        self.title.set_text("Sign in to Matrix");
        self.status.set_text("");
        self.update_actions(app);
        self.user.focus();
    }

    fn continue_identity(&self, app: &App) {
        match self.accounts.borrow().validate_account(
            &self.profile.value(),
            &self.user.value(),
            &self.server.value(),
        ) {
            Ok(()) => {
                self.browser_mode.set(false);
                self.show_credentials(app);
                self.password.focus();
            },
            Err(error) => self.show_error(app, error),
        }
    }

    fn show_credentials(&self, app: &App) {
        self.unlock.clear();
        self.removal_group.visible(false);
        self.bump_keyboard_epoch();
        self.step.set(Step::Password);
        self.account_sidebar.visible(false);
        self.form.visible(true);
        self.identity_group.visible(false);
        self.password_step.visible(true);
        self.title.set_text("Sign in");
        self.status.set_text("");
        self.summary_id.set_text(self.user.value().trim());
        let host = self.server.value();
        let detail = if host.trim().is_empty() {
            self.user
                .value()
                .split_once(':')
                .map(|(_, host)| host.to_owned())
                .unwrap_or_default()
        } else {
            host.trim()
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_end_matches('/')
                .to_owned()
        };
        self.summary_detail.set_text(detail);
        self.update_method(app);
    }

    fn prepare_sign_in_again(&self, app: &App, profile: &str) {
        let saved = self.accounts.borrow().entries.iter().any(|entry| entry.name == profile);
        if !saved {
            self.show_accounts(app);
            self.show_error(
                app,
                "This account is no longer saved. Choose an account to sign in.".into(),
            );
            return;
        }
        self.fill(profile);
        self.browser_mode.set(false);
        self.show_credentials(app);
        self.status
            .fg(app.theme().error)
            .set_text("Your session expired. Sign in again to continue.");
        self.password.focus();
    }

    fn show_accounts(&self, app: &App) {
        self.unlock.clear();
        self.removal_group.visible(false);
        self.bump_keyboard_epoch();
        self.step.set(Step::Accounts);
        self.form.visible(false);
        self.account_sidebar.visible(true);
        self.browser_group.visible(false);
        self.title.set_text(if self.managing.get() {
            "Manage accounts"
        } else {
            "Your accounts"
        });
        self.status.set_text(if self.managing.get() {
            "Choose an account to remove · Delete also works."
        } else {
            ""
        });
        self.update_actions(app);
        if let Some(card) = self.account_cards.borrow().get(self.account_index.get()) {
            card.focus();
        }
    }

    fn go_back(&self, app: &App) {
        if self.step.get() == Step::Unlock {
            let previous = self.unlock_return.get();
            if previous == Step::Remove && !self.unlock.ready() {
                self.status.set_text("Wait for account removal to finish.");
                return;
            }
            self.cancel(app);
            if previous == Step::Remove {
                self.bump_keyboard_epoch();
                self.step.set(Step::Remove);
                self.removal_group.visible(true);
                self.title.set_text("Remove saved account?");
                self.update_actions(app);
                self.secondary.focus();
            } else if previous == Step::Accounts {
                self.show_accounts(app);
            } else {
                self.show_credentials(app);
                self.password.focus();
            }
            return;
        }
        if self.step.get() == Step::Remove {
            if self.busy.get() {
                self.status.set_text("Wait for account removal to finish.");
                return;
            }
            if self.active_revoked.get() {
                self.status.set_text("This device is signed out. Retry removing its saved account, or press Ctrl+Q to quit.");
                return;
            }
            self.removing.borrow_mut().take();
            self.show_accounts(app);
            return;
        }
        if self.busy.get() {
            self.cancel(app);
            return;
        }
        if self.connected.borrow().is_some() {
            self.cancel(app);
        }
        match self.step.get() {
            Step::Password => {
                if self.accounts.borrow().entries.is_empty() {
                    self.show_identity(app);
                } else {
                    self.show_accounts(app);
                }
            },
            Step::Identity if !self.accounts.borrow().entries.is_empty() => self.show_accounts(app),
            _ => {
                self.back.set(self.return_to.is_some());
                app.quit();
            },
        }
    }

    fn primary_action(&self, app: &App) {
        if self.step.get() == Step::Unlock {
            self.submit_unlock(app);
            return;
        }
        if self.step.get() == Step::Remove {
            self.submit_removal(app);
            return;
        }
        if self.busy.get() {
            let url = self.browser_link.borrow().clone();
            if !url.is_empty() {
                std::thread::spawn(move || {
                    let _ = open::that(url);
                });
            }
        } else if self.step.get() == Step::Identity {
            self.continue_identity(app);
        } else {
            self.submit(app, false);
        }
    }

    fn fill(&self, name: &str) {
        let account = self
            .accounts
            .borrow()
            .entries
            .iter()
            .find(|entry| entry.name == name)
            .cloned();
        if let Some(account) = account {
            if self.step.get() != Step::Accounts && self.profile.value() != account.name {
                self.bump_keyboard_epoch();
            }
            self.clear_browser();
            self.user.set_value(account.user_id);
            self.server.set_value(account.homeserver);
            self.profile.set_value(&account.name);
            if let Some(index) =
                self.accounts.borrow().entries.iter().position(|entry| entry.name == name)
            {
                self.account_index.set(index);
            }
            self.password.update(|field| {
                field.clear();
            });
        }
    }

    fn new_account(&self, app: &App) {
        if self.busy.get() || self.connected.borrow().is_some() {
            self.cancel(app);
        }
        self.clear_browser();
        self.server.set_value("");
        self.user.set_value("");
        self.profile.set_value("");
        self.password.update(|field| {
            field.clear();
        });
        self.connection_settings.visible(false);
        self.browser_mode.set(false);
        self.methods.select(0);
        self.show_identity(app);
    }

    fn open_account(&self, app: &App) {
        if self.busy.get() {
            return;
        }
        let account = self.accounts.borrow().entries.get(self.account_index.get()).cloned();
        if let Some(account) = account {
            self.fill(&account.name);
            if self.return_to.as_ref() == Some(&account.name) && !self.active_revoked.get() {
                self.back.set(true);
                app.quit();
                return;
            }
            let has_session = self
                .accounts
                .borrow()
                .settings(&account.name)
                .is_ok_and(|settings| settings.has_saved_session());
            if has_session {
                self.submit(app, true);
            } else {
                self.browser_mode.set(false);
                self.show_credentials(app);
                self.password.focus();
            }
        }
    }

    fn submit(&self, app: &App, restore: bool) {
        if self.busy.get() {
            return;
        }
        let connected = self.connected.borrow_mut().take();
        if let Some(connection) = connected {
            self.finish(app, connection);
            return;
        }
        let user_id = self.user.value().trim().to_owned();
        let homeserver = self.server.value().trim().to_owned();
        let profile =
            match self
                .accounts
                .borrow()
                .profile_name(&self.profile.value(), &user_id, &homeserver)
            {
                Ok(name) => name,
                Err(error) => {
                    self.show_error(app, error);
                    return;
                },
            };
        let settings = match self.accounts.borrow().draft_settings(&profile, &user_id, &homeserver)
        {
            Ok(settings) => settings,
            Err(error) => {
                self.show_error(app, error);
                return;
            },
        };
        if let Some(request) = super::notification_activation::pending() &&
            self.accounts
                .borrow()
                .notification_profile(&request.target.account)
                .as_deref() ==
                Ok(profile.as_str())
        {
            self.notification_attempt.set(Some(request.generation));
        }
        self.profile.set_value(&profile);
        if self.return_to.as_ref() == Some(&profile) {
            self.back.set(true);
            app.quit();
            return;
        }
        let method = if restore {
            AuthMethod::Restore
        } else {
            if self.browser_mode.get() {
                if self.methods.selected() == 0 {
                    AuthMethod::Sso
                } else {
                    AuthMethod::OAuth
                }
            } else {
                if self.password.with(|field| field.secret.text.is_empty()) {
                    self.status
                        .fg(app.theme().error)
                        .set_text("Enter your password, or choose browser sign-in.");
                    self.scroll.scroll_to_bottom();
                    self.password.focus();
                    return;
                }
                AuthMethod::Password(Zeroizing::new(
                    self.password.update(|field| field.secret.take()),
                ))
            }
        };
        *self.registration.borrow_mut() = Some(Registration { profile, homeserver });
        self.busy.set(true);
        self.enabled.set(false);
        self.update_actions(app);
        self.status.fg(app.theme().muted).set_text(if restore {
            "Restoring your saved session…"
        } else {
            "Connecting to your homeserver…"
        });
        self.attempt.set(self.attempt.get().wrapping_add(1));
        let result = auth_backend::start(
            AuthRequest { attempt: self.attempt.get(), settings, method },
            app.proxy(),
            self.supervisor.borrow().clone(),
        );
        match result {
            Ok(task) => *self.task.borrow_mut() = Some(task),
            Err(error) => self.admission_failed(app, error),
        }
    }

    fn admission_failed(&self, app: &App, error: String) {
        self.busy.set(false);
        self.enabled.set(true);
        self.update_actions(app);
        self.show_error(app, error);
    }

    fn open_remove(&self, app: &App) {
        if self.busy.get() || self.step.get() != Step::Accounts {
            return;
        }
        let account = self.accounts.borrow().entries.get(self.account_index.get()).cloned();
        let Some(account) = account else {
            return;
        };
        self.clear_browser();
        self.password.update(|field| field.clear());
        self.removal_identity.set_text(&account.user_id);
        *self.removing.borrow_mut() = Some(account);
        self.bump_keyboard_epoch();
        self.step.set(Step::Remove);
        self.form.visible(false);
        self.account_sidebar.visible(false);
        self.removal_group.visible(true);
        self.title.set_text("Remove saved account?");
        self.status.set_text("");
        self.update_actions(app);
        self.secondary.focus();
    }

    fn submit_removal(&self, app: &App) {
        if self.busy.get() {
            return;
        }
        let account = self.removing.borrow().clone();
        let Some(account) = account else {
            return;
        };
        // A previous revocation can have succeeded even when metadata persistence failed.
        if self.active_revoked.get() && self.return_to.as_ref() == Some(&account.name) {
            self.remove_metadata(app, &account.name);
            return;
        }
        let settings = match self.accounts.borrow().settings(&account.name) {
            Ok(settings) => settings,
            Err(error) => {
                self.show_error(app, error);
                return;
            },
        };
        let active = self
            .active
            .clone()
            .filter(|connection| connection.settings.profile_name == account.name);
        self.busy.set(true);
        self.enabled.set(false);
        self.attempt.set(self.attempt.get().wrapping_add(1));
        self.update_actions(app);
        self.status
            .fg(app.theme().muted)
            .set_text("Signing out this device and removing the saved account…");
        let attempt = self.attempt.get();
        let proxy = app.proxy();
        if active.is_none() {
            let result = auth_backend::start_removal(
                attempt,
                settings,
                proxy,
                self.supervisor.borrow().clone(),
            );
            match result {
                Ok(task) => *self.task.borrow_mut() = Some(task),
                Err(error) => self.admission_failed(app, error),
            }
            return;
        }
        let supervisor = self.supervisor.borrow().clone();
        let owner = supervisor.clone();
        let result = supervisor.try_spawn_auth(async move {
            let result = if let Some(active) = active {
                super::logout_backend::logout(&active.store, &active.settings).await
            } else {
                auth_backend::revoke_saved_session(&settings, &owner).await
            };
            let message = RemovalMessage { attempt, profile: account.name, result };
            loop {
                match proxy.send(message.clone()) {
                    Ok(()) | Err(opentui::app::ProxyError::Closed) => break,
                    Err(opentui::app::ProxyError::Full) => {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await
                    },
                }
            }
        });
        if let Err(error) = result {
            self.admission_failed(app, error);
        }
    }

    fn finish_removal(&self, app: &App, message: &RemovalMessage) {
        self.task.borrow_mut().take();
        self.unlock.clear();
        self.bump_keyboard_epoch();
        self.step.set(Step::Remove);
        self.form.visible(false);
        self.account_sidebar.visible(false);
        self.removal_group.visible(true);
        self.title.set_text("Remove saved account?");
        self.busy.set(false);
        self.enabled.set(true);
        match &message.result {
            Ok(()) => {
                if self.return_to.as_ref() == Some(&message.profile) {
                    self.active_revoked.set(true);
                }
                self.remove_metadata(app, &message.profile);
            },
            Err(_) => {
                self.update_actions(app);
                self.show_error(
                    app,
                    "Could not remove this account. Check your connection and try again.".into(),
                );
                self.primary.focus();
            },
        }
    }

    fn remove_metadata(&self, app: &App, profile: &str) {
        let result = self.accounts.borrow_mut().remove(profile);
        match result {
            Ok(()) => {
                if self.return_to.as_deref() == Some(profile) {
                    self.removed_active.set(true);
                    app.quit();
                    return;
                }
                self.removing.borrow_mut().take();
                self.account_index.set(
                    self.account_index
                        .get()
                        .min(self.accounts.borrow().entries.len().saturating_sub(1)),
                );
                self.render_accounts(app);
                if self.accounts.borrow().entries.is_empty() {
                    self.managing.set(false);
                    self.new_account(app);
                } else {
                    self.show_accounts(app);
                    self.status
                        .set_text("Saved account removed. Local encryption data was kept.");
                }
            },
            Err(error) => {
                self.update_actions(app);
                self.show_error(app, format!("This device is signed out, but its saved account could not be removed: {error}. Choose Remove account to retry."));
                self.primary.focus();
            },
        }
    }

    fn receive(&self, app: &App, event: &AuthEvent) {
        match event {
            AuthEvent::Unlock(prompt) => {
                if self.step.get() != Step::Unlock {
                    self.unlock_return.set(self.step.get());
                }
                self.bump_keyboard_epoch();
                self.step.set(Step::Unlock);
                self.form.visible(false);
                self.account_sidebar.visible(false);
                self.removal_group.visible(false);
                self.clear_browser();
                self.unlock.show(prompt.clone());
                self.title.set_text(self.unlock.title());
                self.status
                    .fg(if prompt.error.is_some() {
                        app.theme().error
                    } else {
                        app.theme().muted
                    })
                    .set_text(prompt.error.as_deref().unwrap_or(""));
                self.update_actions(app);
                if matches!(prompt.kind, auth_backend::UnlockPromptKind::KeyringUnavailable { .. })
                {
                    self.primary.focus();
                }
            },
            AuthEvent::Removed(result) => {
                let profile = self.removing.borrow().as_ref().map(|account| account.name.clone());
                if let Some(profile) = profile {
                    self.finish_removal(app, &RemovalMessage {
                        attempt: self.attempt.get(),
                        profile,
                        result: result.clone(),
                    });
                }
            },
            AuthEvent::Progress(message) => {
                self.status.fg(app.theme().muted).set_text(message);
            },
            AuthEvent::BrowserUrl(url) => {
                *self.browser_link.borrow_mut() = url.clone();
                self.browser_url.set_text(url.clone());
                self.browser_group.visible(true);
                self.status.set_text("Waiting for your browser…");
                self.update_actions(app);
            },
            AuthEvent::Error(error) => {
                self.busy.set(false);
                self.enabled.set(true);
                self.task.borrow_mut().take();
                self.clear_browser();
                self.show_credentials(app);
                self.show_error(app, error.clone());
                if !self.browser_mode.get() {
                    self.password.focus();
                } else {
                    self.primary.focus();
                }
            },
            AuthEvent::Connected(ready) => {
                let connection = ready.lock().ok().and_then(|mut ready| ready.take());
                if let Some(connection) = connection {
                    self.finish(app, connection);
                }
            },
        }
    }

    fn finish(&self, app: &App, connection: Connection) {
        self.busy.set(false);
        self.enabled.set(true);
        let registration = self.registration.borrow().clone();
        let Some(registration) = registration else {
            self.status.set_text("No account details were provided.");
            return;
        };
        let saved = self.accounts.borrow_mut().save(
            &registration.profile,
            connection.settings.user_id.as_str(),
            &registration.homeserver,
        );
        match saved {
            Ok(()) => {
                *self.result.borrow_mut() = Some(connection);
                app.quit();
            },
            Err(error) => {
                *self.connected.borrow_mut() = Some(connection);
                self.show_credentials(app);
                self.update_actions(app);
                self.status.fg(app.theme().error).set_text(format!("Signed in, but could not save this account: {error}. Choose Save and continue to retry."));
                self.scroll.scroll_to_bottom();
            },
        }
    }

    fn submit_unlock(&self, app: &App) {
        if self.step.get() != Step::Unlock || !self.unlock.ready() {
            return;
        }
        let input = match self.unlock.input() {
            Ok(input) => input,
            Err(error) => {
                self.show_error(app, error);
                return;
            },
        };
        let result = self
            .task
            .borrow()
            .as_ref()
            .ok_or_else(|| "This unlock attempt is no longer active.".to_owned())
            .and_then(|task| task.unlock(input));
        match result {
            Ok(()) => {
                self.unlock.waiting();
                self.status
                    .fg(app.theme().muted)
                    .set_text("Unlocking secure account storage…");
                self.update_actions(app);
                self.secondary.focus();
            },
            Err(error) => self.show_error(app, error),
        }
    }

    fn send_redirect(&self) {
        let result = self
            .task
            .borrow()
            .as_ref()
            .ok_or_else(|| "Start browser sign-in first.".to_owned())
            .and_then(|task| task.redirect(self.redirect.value()));
        match result {
            Ok(()) => {
                self.redirect.set_value("");
                self.status.set_text("Completing browser sign-in…");
            },
            Err(error) => {
                self.status.set_text(error);
            },
        }
    }

    fn cancel(&self, app: &App) {
        if let Some(generation) = self.notification_attempt.take() &&
            let Some(request) = super::notification_activation::pending()
                .filter(|request| request.generation == generation)
        {
            super::notification_activation::discard(&request);
        }
        self.unlock.clear();
        self.attempt.set(self.attempt.get().wrapping_add(1));
        self.task.borrow_mut().take();
        self.connected.borrow_mut().take();
        self.registration.borrow_mut().take();
        self.busy.set(false);
        self.enabled.set(true);
        self.password.update(|field| {
            field.clear();
        });
        self.clear_browser();
        self.update_actions(app);
        self.status.set_text("Sign-in cancelled. You can try again.");
    }

    fn clear_browser(&self) {
        self.redirect.set_value("");
        self.browser_url.set_text("").max_height(2);
        self.browser_link.borrow_mut().clear();
        self.browser_group.visible(false);
        self.callback_group.visible(false);
    }

    fn show_error(&self, app: &App, error: String) {
        self.status.fg(app.theme().error).set_text(error);
        self.scroll.scroll_to_bottom();
    }
}

pub(super) enum LoginOutcome {
    SignedIn(Box<Connection>),
    RemovedActive,
    Back,
    Quit,
}

pub async fn authenticate(
    cli: &Ode,
    active: Option<Connection>,
    supervisor: &SessionSupervisor,
    sign_in_again: Option<&str>,
) -> std::result::Result<LoginOutcome, String> {
    let accounts = accounts::load(cli)?;
    let selected = accounts.selected.clone();
    let app = appearance::new_app().map_err(|error| error.to_string())?;
    let return_to = active.as_ref().map(|connection| connection.settings.profile_name.clone());
    let ui = LoginUi::build_with_active(&app, accounts, return_to, active);
    ui.supervisor.replace(supervisor.clone());
    let status_ui = ui.clone();
    let previous = Rc::new(RefCell::new(supervisor.status()));
    let observed = previous.clone();
    app.on_message(move |cx, message: &super::PersistenceStatus| {
        let old = observed.replace(message.0.clone());
        if let Some(message) = &message.0 {
            status_ui.status.fg(cx.theme().error).set_text(message);
        } else if old.is_some_and(|old| status_ui.status.text() == old) {
            status_ui.status.fg(cx.theme().muted).set_text("");
        }
    });
    if let Some(message) = supervisor.status() {
        ui.status.fg(app.theme().error).set_text(message);
    }
    let _persistence_status = super::observe_persistence(supervisor, app.proxy());
    let activation_ui = ui.clone();
    app.set_interval(std::time::Duration::from_millis(80), move |app| {
        let Some(request) = super::notification_activation::pending() else {
            return;
        };
        super::notification_activation::request_foreground(&request);
        if activation_ui.notification_attempt.get() == Some(request.generation) {
            return;
        }
        // Security prompts and in-flight authentication retain the latest target.
        if activation_ui.busy.get() ||
            activation_ui.step.get() != Step::Accounts ||
            activation_ui.picker_mode.get().is_some() ||
            activation_ui.help_origin.borrow().is_some()
        {
            return;
        }
        let profile = activation_ui
            .accounts
            .borrow()
            .notification_profile(&request.target.account);
        match profile {
            Ok(profile) => {
                let saved = activation_ui
                    .accounts
                    .borrow()
                    .settings(&profile)
                    .is_ok_and(|settings| settings.has_saved_session());
                if !saved {
                    super::notification_activation::discard(&request);
                    activation_ui.status.set_text("The notification account is signed out.");
                    return;
                }
                activation_ui.notification_attempt.set(Some(request.generation));
                activation_ui.fill(&profile);
                activation_ui.submit(app, true);
            },
            Err(error) => {
                super::notification_activation::discard(&request);
                activation_ui.status.set_text(error);
            },
        }
    });
    let result = ui.result.clone();
    if let Some(profile) = sign_in_again {
        ui.prepare_sign_in_again(&app, profile);
    } else if !cli.login &&
        let Some(selected) = selected
    {
        let has_session = ui
            .accounts
            .borrow()
            .settings(&selected)
            .is_ok_and(|settings| settings.has_saved_session());
        if has_session {
            ui.submit(&app, true);
        }
    }
    let run = app.run().map_err(|error| error.to_string());
    ui.task.borrow_mut().take();
    run?;
    let connection = result.borrow_mut().take();
    Ok(if let Some(connection) = connection {
        LoginOutcome::SignedIn(Box::new(connection))
    } else if ui.removed_active.get() {
        LoginOutcome::RemovedActive
    } else if ui.back.get() {
        LoginOutcome::Back
    } else {
        LoginOutcome::Quit
    })
}

#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "auth_admission_tests.rs"]
mod admission_tests;

#[cfg(test)]
mod captured_keyboard_tests {
    use clap::Parser;
    use opentui::testing::TestApp;

    use super::*;

    fn setup() -> (tempfile::TempDir, TestApp, LoginUi) {
        let fixture = tempfile::tempdir().unwrap();
        let config = fixture.path().join("ode");
        std::fs::create_dir(&config).unwrap();
        std::fs::write(
            config.join("config.lua"),
            format!(
                "return {{storage={{data_directory={:?},cache_directory={:?}}}}}",
                fixture.path().join("data"),
                fixture.path().join("cache")
            ),
        )
        .unwrap();
        let cli = Ode::parse_from(["ode", "--login", "-C", config.to_str().unwrap()]);
        let app = TestApp::with_options(120, 50, appearance::options());
        let ui = LoginUi::build(&app, Accounts::load(&cli).unwrap());
        app.render();
        (fixture, app, ui)
    }

    #[test]
    fn captured_login_invocations_reject_replaced_attempt_step_and_application() {
        let (_fixture, app, ui) = setup();
        ui.user.focus();
        let old = ui.keyboard_interaction(&app);
        ui.attempt.set(ui.attempt.get() + 1);
        assert!(matches!(
            ui.bindings
                .invoke("editor.line_home", super::super::keyboard::Argument::None, old),
            Selection::Unavailable(_)
        ));
        let old = ui.keyboard_interaction(&app);
        ui.show_credentials(&app);
        assert!(matches!(
            ui.bindings.invoke(
                "editor.line_home",
                super::super::keyboard::Argument::None,
                old.clone()
            ),
            Selection::Unavailable(_)
        ));
        let (_other_fixture, _other_app, other) = setup();
        assert!(matches!(
            other
                .bindings
                .invoke("help.toggle", super::super::keyboard::Argument::None, old),
            Selection::Unavailable(_)
        ));
    }

    #[test]
    fn captured_editor_operation_mutates_its_original_control_and_rejects_detachment() {
        let (_fixture, app, ui) = setup();
        ui.connection_settings.visible(true);
        ui.user.set_value("abc").perform(EditorAction::BufferEnd).focus();
        let origin = ui.keyboard_interaction(&app);
        ui.server.set_value("xyz").perform(EditorAction::BufferEnd).focus();
        let selected = ui.bindings.invoke(
            "editor.line_home",
            super::super::keyboard::Argument::None,
            origin.clone(),
        );
        let Selection::Action(action) = selected else {
            panic!("original editor must remain available");
        };
        ui.perform_keyboard_action(&app, action, &origin);
        assert_eq!(ui.user.cursor_offset(), 0);
        assert_eq!(ui.server.cursor_offset(), 3);
        assert!(
            ui.server.is_focused(),
            "captured editing does not retarget or steal current focus"
        );
        ui.user.detach();
        assert!(matches!(
            ui.bindings
                .invoke("editor.line_home", super::super::keyboard::Argument::None, origin),
            Selection::Unavailable(_)
        ));
    }

    #[test]
    fn legacy_linefeed_on_methods_preserves_native_selection_without_starting_authentication() {
        let (_fixture, app, ui) = setup();
        ui.user.set_value("@fixture:example.invalid");
        ui.continue_identity(&app);
        ui.browser_mode.set(true);
        ui.update_actions(&app);
        ui.methods.focus();
        app.feed(b"\n");
        assert_eq!(ui.step.get(), Step::Password);
        assert!(!ui.busy.get());
        assert!(ui.task.borrow().is_none());
    }
    #[test]
    fn rebuilt_login_controller_on_same_app_rejects_old_global_capture() {
        let (_fixture, app, old) = setup();
        let origin = old.keyboard_interaction(&app);
        app.root().clear();
        let fixture = tempfile::tempdir().unwrap();
        let config = fixture.path().join("ode");
        std::fs::create_dir(&config).unwrap();
        std::fs::write(
            config.join("config.lua"),
            format!(
                "return {{storage={{data_directory={:?},cache_directory={:?}}}}}",
                fixture.path().join("data"),
                fixture.path().join("cache")
            ),
        )
        .unwrap();
        let cli = Ode::parse_from(["ode", "--login", "-C", config.to_str().unwrap()]);
        let current = LoginUi::build(&app, Accounts::load(&cli).unwrap());
        assert_ne!(origin.session, current.keyboard_interaction(&app).session);
        assert!(matches!(
            current.bindings.invoke(
                "help.toggle",
                super::super::keyboard::Argument::None,
                origin.clone()
            ),
            Selection::Unavailable(_)
        ));
        assert!(matches!(
            old.bindings
                .invoke("help.toggle", super::super::keyboard::Argument::None, origin),
            Selection::Unavailable(_)
        ));
        app.press("f1");
        assert!(current.keyboard_help.is_visible());
        assert!(
            !old.keyboard_help.is_visible(),
            "detached controller capture cannot intercept the new scene"
        );
    }
    #[test]
    fn shared_action_aliases_reach_live_login_focus_and_help_operations() {
        let (_fixture, app, ui) = setup();
        ui.user.focus();
        let origin = ui.keyboard_interaction(&app);
        let before = app.focused().unwrap().id();
        let Selection::Action(next) = ui.bindings.invoke(
            "focus.next",
            super::super::keyboard::Argument::None,
            origin.clone(),
        ) else {
            panic!("login focus action must be registered");
        };
        ui.perform_keyboard_action(&app, next, &origin);
        assert_ne!(app.focused().unwrap().id(), before);
        let origin = ui.keyboard_interaction(&app);
        let Selection::Action(help) = ui.bindings.invoke(
            "help.shortcuts",
            super::super::keyboard::Argument::None,
            origin.clone(),
        ) else {
            panic!("shared Help identity must have a login implementation");
        };
        ui.perform_keyboard_action(&app, help, &origin);
        assert!(ui.keyboard_help.is_visible());
        for action in ["selection.copy", "interaction.cancel"] {
            assert!(matches!(
                ui.bindings.invoke(
                    action,
                    super::super::keyboard::Argument::None,
                    ui.keyboard_interaction(&app)
                ),
                Selection::Action(_)
            ));
        }
    }
}

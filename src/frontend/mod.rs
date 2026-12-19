//! A mouse-friendly Matrix client built from native OpenTUI widgets.
mod accounts;
mod appearance;
mod attachment;
mod audio_viewer;
mod auth_backend;
mod commands;
mod components;
mod demo;
mod dialog;
mod emoji_completion;
mod image_viewer;
pub(crate) mod keyboard;
#[cfg(test)]
mod keyboard_activation;
pub(crate) mod keyboard_catalogue;
mod keyboard_surfaces;
mod links;
mod login;
pub(crate) mod media;
mod mentions;
mod message_interaction;
mod message_presentation;
mod notification_activation;
mod notification_permission;
mod preference_profiles;
mod publisher;
mod reactions;
mod secret_field;
mod sidebar;
mod ui;
mod unread_rooms;
mod video_viewer;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use opentui::prelude::*;

use crate::backend::{
    command_queue,
    logout_backend,
    model,
    runtime as backend,
    upload_limits,
    video,
};
use crate::prelude::{ApplicationSettings, AsyncProgramStore, MatrixId, OwnedServerName};

#[derive(Clone)]
struct PersistenceStatus(Option<String>);

struct PersistenceStatusTask(tokio::task::JoinHandle<()>);

impl Drop for PersistenceStatusTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn observe_persistence(
    supervisor: &crate::session_persistence::SessionSupervisor,
    proxy: opentui::app::AppProxy,
) -> PersistenceStatusTask {
    let mut status = supervisor.subscribe_status();
    PersistenceStatusTask(tokio::spawn(async move {
        while status.changed().await.is_ok() {
            let message = PersistenceStatus(status.borrow_and_update().clone());
            loop {
                match proxy.send(message.clone()) {
                    Ok(()) => break,
                    Err(opentui::app::ProxyError::Closed) => return,
                    Err(opentui::app::ProxyError::Full) => {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    },
                }
            }
        }
    }))
}

/// Load and validate all declared keyboard surfaces before creating an App.
pub(crate) fn configure_keyboard(cli: &crate::cli::Ode) -> Result<(), String> {
    preference_profiles::initialize(&crate::config::ConfigLocation::from_cli(cli)?)
}

pub fn demo() -> opentui::Result<bool> {
    preference_profiles::account(None);
    let app = appearance::new_app()?;
    let navigation = bind_navigation(&app);
    let ui = ui::ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(&app, model::BackendEvent::Snapshot(demo::snapshot()));
    if let Some(notice) = preference_profiles::notice() {
        ui.receive(&app, model::BackendEvent::Notice(notice));
    }
    let cleanup = app.clone();
    let result = app.run();
    ui.release_videos(&cleanup);
    result?;
    Ok(navigation.get().is_some())
}

pub async fn launch(
    cli: crate::cli::Ode,
    initial_room: Option<(MatrixId, Vec<OwnedServerName>)>,
) -> std::result::Result<(), String> {
    let supervisor = crate::session_persistence::SessionSupervisor::default();
    let _activation = notification_activation::Coordinator::start();
    let result = launch_inner(cli, initial_room, &supervisor).await;
    // The terminal has been restored. Keep the runtime alive while a cancelled startup finishes
    // an issued refresh or a failed credential write is retried, and make actual failures visible.
    drain_account_requests(&supervisor, "Finishing account requests before exiting…", |message| {
        eprintln!("{message}");
    })
    .await;
    crate::desktop_notifications::service().shutdown().await;
    result
}

/// Retain credential ownership until durable cleanup, including when returning to sign-in.
/// Both callers have restored the terminal, so failures must remain visible outside the TUI.
async fn drain_account_requests(
    supervisor: &crate::session_persistence::SessionSupervisor,
    waiting_message: &str,
    mut report: impl FnMut(&str),
) {
    let mut status = supervisor.subscribe_status();
    if let Some(message) = status.borrow_and_update().as_ref() {
        report(message);
    }
    let drain = supervisor.drain();
    tokio::pin!(drain);
    let mut status_open = true;
    let waiting = tokio::time::sleep(std::time::Duration::from_secs(1));
    tokio::pin!(waiting);
    let mut announced = false;
    loop {
        tokio::select! {
            _ = &mut drain => break,
            _ = &mut waiting, if !announced => {
                report(waiting_message);
                announced = true;
            },
            changed = status.changed(), if status_open => {
                if changed.is_err() {
                    status_open = false;
                    continue;
                }
                if let Some(message) = status.borrow_and_update().as_ref() {
                    report(message);
                }
            },
        }
    }
}

async fn launch_inner(
    mut cli: crate::cli::Ode,
    mut initial_room: Option<(MatrixId, Vec<OwnedServerName>)>,
    supervisor: &crate::session_persistence::SessionSupervisor,
) -> std::result::Result<(), String> {
    let mut drafts = HashMap::new();
    let mut recovery_prompted = HashSet::new();
    let logging = crate::config::ConfigLocation::from_cli(&cli)?
        .load()?
        .config
        .logging_values()?;
    let _logging = crate::setup_logging(&logging)?;
    let mut active: Option<auth_backend::Connection> = None;
    let mut sign_in_again: Option<String> = None;
    loop {
        let current = active.clone();
        let forced_profile = sign_in_again.take();
        match login::authenticate(&cli, current, supervisor, forced_profile.as_deref()).await? {
            login::LoginOutcome::SignedIn(connection) => active = Some(*connection),
            login::LoginOutcome::Back => {},
            login::LoginOutcome::RemovedActive => {
                if let Some(connection) = active.take() {
                    drafts.remove(&connection.settings.profile_name);
                    recovery_prompted.remove(&connection.settings.profile_name);
                }
                cli.login = true;
                cli.profile = None;
                continue;
            },
            login::LoginOutcome::Quit => return Ok(()),
        }
        let Some(connection) = active.as_ref() else {
            return Ok(());
        };
        let profile = connection.settings.profile_name.clone();
        let notification_account =
            accounts::load(&cli)?.notification_identity(&connection.settings)?;
        {
            let slot = connection.store.lock().await.application.notification_producer.clone();
            let mut producer = slot.lock().expect("notification producer");
            if producer.is_none() {
                *producer = Some(
                    crate::desktop_notifications::service().producer(notification_account.clone()),
                );
            }
        }
        let outcome = chat(
            connection.settings.clone(),
            connection.store.clone(),
            initial_room.take(),
            drafts.remove(&profile),
            recovery_prompted.insert(profile.clone()),
            supervisor,
            notification_activation::ChatBinding {
                location: crate::config::ConfigLocation::from_cli(&cli)?,
                account: notification_account,
            },
        )
        .await
        .map_err(|error| error.to_string())?;
        // Keep the current connection while the picker is open so Back returns immediately.
        // Selecting another account replaces it and releases its worker and stores.
        match outcome.navigation {
            Some(ui::Navigation::Notification) => {
                drafts.insert(profile.clone(), outcome.drafts);
                if let Some(request) = notification_activation::pending() {
                    match accounts::load(&cli)?.notification_profile(&request.target.account) {
                        Ok(target) => {
                            cli.profile = Some(target);
                            cli.login = false;
                            continue;
                        },
                        Err(_) => notification_activation::discard(&request),
                    }
                }
            },
            Some(ui::Navigation::Accounts) => {
                drafts.insert(profile.clone(), outcome.drafts);
            },
            Some(ui::Navigation::SignIn) => {
                drafts.insert(profile.clone(), outcome.drafts);
                // Releasing the expired worker and finishing credential repairs must precede
                // opening the same account's vault again. Never revoke or delete its keys here.
                active.take();
                drain_account_requests(
                    supervisor,
                    "Finishing account requests before signing in again…",
                    |message| eprintln!("{message}"),
                )
                .await;
                sign_in_again = Some(profile.clone());
            },
            Some(ui::Navigation::LoggedOut) => {
                // Drop the signed-out worker before opening this profile's stores again.
                active.take();
                drafts.remove(&profile);
                recovery_prompted.remove(&profile);
            },
            None => return Ok(()),
        }
        cli.login = true;
        cli.profile = Some(profile);
    }
}

struct ChatOutcome {
    navigation: Option<ui::Navigation>,
    drafts: ui::SavedDrafts,
}

fn bind_navigation(app: &App) -> Rc<Cell<Option<ui::Navigation>>> {
    let navigation = Rc::new(Cell::new(None));
    let result = navigation.clone();
    app.on_message(move |cx, navigation: &ui::Navigation| {
        result.set(Some(*navigation));
        cx.quit();
    });
    navigation
}

async fn chat(
    settings: ApplicationSettings,
    store: AsyncProgramStore,
    initial_room: Option<(MatrixId, Vec<OwnedServerName>)>,
    drafts: Option<ui::SavedDrafts>,
    prompt_recovery: bool,
    supervisor: &crate::session_persistence::SessionSupervisor,
    notification: notification_activation::ChatBinding,
) -> opentui::Result<ChatOutcome> {
    preference_profiles::account(Some(&settings.profile_name));
    let app = appearance::new_app()?;
    let navigation = bind_navigation(&app);
    let mut backend = backend::start(store.clone(), settings.clone(), app.proxy().into());
    let ui = ui::ClientUi::build(&app, settings.user_id.as_str(), Some(backend.tx.clone()), false);
    let previous_status = Rc::new(std::cell::RefCell::new(supervisor.status()));
    ui.persistence_status(&app, previous_status.borrow().as_deref(), None);
    let status_ui = ui.clone();
    app.on_message(move |cx, message: &PersistenceStatus| {
        let previous = previous_status.replace(message.0.clone());
        status_ui.persistence_status(cx, message.0.as_deref(), previous.as_deref());
    });
    let _persistence_status = observe_persistence(supervisor, app.proxy());
    if prompt_recovery {
        ui.enable_recovery_prompt();
    }
    let restored_view = drafts.is_some();
    if let Some(drafts) = drafts {
        ui.restore_drafts(&app, drafts);
    }
    // Resolve links without retaining the shared store lock during a server request.
    let client = store.lock().await.application.worker.client.clone();
    notification_activation::bind_chat(&app, ui.clone(), notification, client.clone());
    let initial = match initial_room {
        Some((id, _via)) => Some(id),
        None if !restored_view => {
            settings.tunables.default_room.as_deref().and_then(|room| {
                if let Ok(id) = matrix_sdk::ruma::OwnedRoomId::try_from(room) {
                    Some(MatrixId::Room(id))
                } else if let Ok(alias) = matrix_sdk::ruma::OwnedRoomAliasId::try_from(room) {
                    Some(MatrixId::RoomAlias(alias))
                } else if let Ok(user) = matrix_sdk::ruma::OwnedUserId::try_from(room) {
                    Some(MatrixId::User(user))
                } else {
                    client
                        .rooms()
                        .into_iter()
                        .find(|candidate| {
                            candidate
                                .cached_display_name()
                                .is_some_and(|name| name.to_string() == room)
                        })
                        .map(|room| MatrixId::Room(room.room_id().to_owned()))
                }
            })
        },
        None => None,
    };
    if let Some(id) = initial {
        match resolve_initial(&client, id).await {
            Ok((room, event)) => {
                if let Some(event) = event {
                    store
                        .lock()
                        .await
                        .application
                        .need_load
                        .need_message(room.clone(), event.clone());
                }
                ui.select_view(&app, model::ViewKey { room: room.to_string(), thread: None });
            },
            Err(error) => ui.receive(&app, model::BackendEvent::Notice(error)),
        }
    }
    #[cfg(all(feature = "desktop", target_os = "macos"))]
    let permission_task = {
        let mut preferences = settings.tunables.clone();
        crate::profile_settings::apply(&mut preferences);
        notification_permission::after_sign_in(&app, preferences.notifications)
    };
    let cleanup = app.clone();
    let result = app.run();
    #[cfg(all(feature = "desktop", target_os = "macos"))]
    drop(permission_task);
    ui.release_videos(&cleanup);
    backend.shutdown().await;
    result?;
    let drafts = ui.save_drafts();
    drop(backend);
    Ok(ChatOutcome { navigation: navigation.get(), drafts })
}

async fn resolve_initial(
    client: &matrix_sdk::Client,
    id: MatrixId,
) -> std::result::Result<
    (matrix_sdk::ruma::OwnedRoomId, Option<matrix_sdk::ruma::OwnedEventId>),
    String,
> {
    match id {
        MatrixId::Room(room) => Ok((room, None)),
        MatrixId::RoomAlias(alias) => {
            client
                .resolve_room_alias(&alias)
                .await
                .map(|response| (response.room_id, None))
                .map_err(|error| error.to_string())
        },
        MatrixId::User(user) => {
            if let Some(room) = client.get_dm_room(&user) {
                return Ok((room.room_id().to_owned(), None));
            }
            client
                .create_dm(&user)
                .await
                .map(|room| (room.room_id().to_owned(), None))
                .map_err(|error| error.to_string())
        },
        MatrixId::Event(room, event) => {
            if let Ok(room) = matrix_sdk::ruma::OwnedRoomId::try_from(room.as_str()) {
                return Ok((room, Some(event)));
            }
            let alias = matrix_sdk::ruma::OwnedRoomAliasId::try_from(room.as_str())
                .map_err(|error| error.to_string())?;
            client
                .resolve_room_alias(&alias)
                .await
                .map(|response| (response.room_id, Some(event)))
                .map_err(|error| error.to_string())
        },
        _ => Err("This Matrix link is not supported.".into()),
    }
}

#[cfg(test)]
#[path = "persistence_wait_tests.rs"]
mod persistence_wait_tests;

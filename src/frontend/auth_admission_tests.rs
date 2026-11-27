//! Saturated auth admission must leave the native form usable, without launching another job.
use clap::Parser;
use opentui::testing::TestApp;
use tokio::sync::Semaphore;

use super::*;

fn form() -> (tempfile::TempDir, TestApp, LoginUi) {
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join("ode")).unwrap();
    let config = format!(
        "[profiles.saved]\nuser_id='@alice:example.org'\nurl='http://127.0.0.1:9'\n[dirs]\ncache={:?}\ndata={:?}\ndownloads={:?}\n",
        directory.path().join("cache").to_str().unwrap(),
        directory.path().join("data").to_str().unwrap(),
        directory.path().join("downloads").to_str().unwrap(),
    );
    std::fs::write(directory.path().join("ode/config.toml"), config).unwrap();
    let cli = Ode::parse_from([
        "ode",
        "--login",
        "-C",
        directory.path().join("ode").to_str().unwrap(),
    ]);
    let location = crate::config::ConfigLocation::from_cli(&cli).unwrap();
    crate::config_migration::run(&location, true).unwrap();
    let app = TestApp::with_options(110, 40, appearance::options());
    let ui = LoginUi::build(&app, Accounts::load(&cli).unwrap());
    (directory, app, ui)
}

fn saturate(supervisor: &SessionSupervisor) -> std::sync::Arc<Semaphore> {
    let gate = std::sync::Arc::new(Semaphore::new(0));
    for _ in 0..4 {
        let gate = gate.clone();
        supervisor
            .try_spawn_auth(async move {
                gate.acquire().await.unwrap().forget();
            })
            .unwrap();
    }
    gate
}

#[tokio::test]
async fn rejected_signin_releases_busy_controls_without_starting_authentication() {
    let (_directory, app, ui) = form();
    let supervisor = SessionSupervisor::default();
    let gate = saturate(&supervisor);
    ui.supervisor.replace(supervisor.clone());
    ui.new_account(&app);
    ui.server.set_value("http://127.0.0.1:9");
    ui.user.set_value("@bob:example.org");
    ui.continue_identity(&app);
    assert!(ui.step.get() == Step::Password);
    app.render();
    ui.password.focus();
    app.paste("synthetic-admission-password");
    assert!(!ui.password.with(|field| field.secret.text.is_empty()));
    ui.submit(&app, false);
    assert!(!ui.busy.get());
    assert!(ui.enabled.get());
    assert!(ui.task.borrow().is_none());
    assert!(
        ui.status.text().contains("Other account operations are still finishing"),
        "{}",
        ui.status.text()
    );
    assert!(!app.render().text().contains("synthetic-admission-password"));
    gate.add_permits(4);
    supervisor.drain().await;
}

#[tokio::test]
async fn rejected_removal_preserves_account_and_releases_busy_controls() {
    let (directory, app, ui) = form();
    let supervisor = SessionSupervisor::default();
    let gate = saturate(&supervisor);
    ui.supervisor.replace(supervisor.clone());
    let before = std::fs::read(directory.path().join("ode/config.toml")).unwrap();
    ui.open_remove(&app);
    ui.submit_removal(&app);
    assert!(!ui.busy.get());
    assert!(ui.enabled.get());
    assert!(ui.task.borrow().is_none());
    assert!(ui.status.text().contains("Other account operations are still finishing"));
    assert_eq!(ui.accounts.borrow().entries.len(), 1);
    assert_eq!(std::fs::read(directory.path().join("ode/config.toml")).unwrap(), before);
    gate.add_permits(4);
    supervisor.drain().await;
}

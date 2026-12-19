// Modified for ode in 2026; derived from iamb. See NOTICE for attribution.
//! A Matrix client with a native OpenTUI interface and a shared async Matrix worker.
#![recursion_limit = "256"]
#![allow(clippy::manual_range_contains)]
#![allow(clippy::needless_return)]
#![allow(clippy::result_large_err)]
#![allow(clippy::bool_assert_comparison)]

use std::process;
use std::sync::atomic::AtomicUsize;

use clap::{CommandFactory, Parser};
use tracing::Level;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::{EnvFilter, FmtSubscriber};

use crate::cli::{Command, Ode};
use crate::config::LoggingValues;

mod account_registry;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../build_audio.rs"]
mod audio_build_contract;
mod audio_helper;
mod backend;
mod base;
mod cli;
mod config;
mod config_inspect;
mod config_migration;
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
mod desktop_notifications;
mod frontend;
mod keyboard_config;
mod lua_actions;
mod lua_config;
mod lua_schema;
mod message;
mod notifications;
mod oauth;
mod prelude;
mod profile_settings;
#[cfg(test)]
mod refresh_ownership_tests;
mod secrets;
use ode_matrix_store as secure_store;
mod session_persistence;
mod store;
mod terminal_activation;
mod terminal_notifications;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod timeline_contract_tests;
mod verifications;
mod worker;

fn setup_logging(
    settings: &LoggingValues,
) -> Result<tracing_appender::non_blocking::WorkerGuard, String> {
    let filter = if let Ok(directives) = std::env::var(EnvFilter::DEFAULT_ENV) {
        EnvFilter::builder()
            .with_default_directive(Level::WARN.into())
            .parse(directives)
            .map_err(|_| {
                format!("Unable to parse {} logging directives.", EnvFilter::DEFAULT_ENV)
            })?
    } else {
        EnvFilter::builder()
            .with_default_directive(LevelFilter::OFF.into())
            .parse(&settings.level)
            .map_err(|_| "Unable to parse logging.level directives.".to_owned())?
    };
    // Disabled logging must not create a log directory or an empty daily file.
    let (appender, guard) = if filter.max_level_hint() == Some(LevelFilter::OFF) {
        tracing_appender::non_blocking(std::io::sink())
    } else {
        let appender = tracing_appender::rolling::Builder::new()
            .rotation(tracing_appender::rolling::Rotation::DAILY)
            .filename_prefix("ode-log")
            .max_log_files(settings.max_files)
            .build(&settings.directory)
            .map_err(|_| {
                format!("Could not open logging directory {}.", settings.directory.display())
            })?;
        tracing_appender::non_blocking(appender)
    };
    let subscriber = FmtSubscriber::builder()
        .with_writer(appender)
        .with_env_filter(filter)
        .finish();
    tracing::subscriber::set_global_default(subscriber)
        .map_err(|_| "Could not initialize application logging.".to_owned())?;
    Ok(guard)
}

fn create_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .thread_name_fn(|| {
            static ATOMIC_ID: AtomicUsize = AtomicUsize::new(0);
            let id = ATOMIC_ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            format!("ode-worker-{id}")
        })
        .build()
        .expect("create Matrix runtime")
}

fn main() {
    let mut ode = Ode::parse();
    if let Err(error) = ode.validate_modes() {
        error.exit();
    }
    if let Some(path) = &ode.export_audio_source {
        match audio_helper::export_relink_source(path) {
            Ok(()) => println!("Exported matching audio source to {}", path.display()),
            Err(error) => {
                eprintln!("Could not export matching audio source: {error}");
                process::exit(2);
            },
        }
        return;
    }
    if let Some(shell) = ode.completions {
        clap_complete::generate(shell, &mut Ode::command(), "ode", &mut std::io::stdout());
        return;
    }
    if let Some(Command::Config { command }) = &ode.command {
        match config_inspect::run(&ode, command) {
            Ok(output) => print!("{output}"),
            Err(error) => {
                eprintln!("{error}");
                process::exit(2);
            },
        }
        return;
    }
    if let Err(error) = frontend::configure_keyboard(&ode) {
        eprintln!("{error}");
        process::exit(2);
    }
    if ode.demo {
        match frontend::demo() {
            Ok(true) => {
                ode.demo = false;
                ode.login = true;
            },
            Ok(false) => return,
            Err(error) => {
                eprintln!("{error}");
                process::exit(2);
            },
        }
    }
    let initial_room = ode.uri.take().map(|link| (link.id, link.via));
    #[cfg(unix)]
    unsafe {
        libc::umask(0o077);
    }
    let runtime = create_runtime();
    if let Err(error) = runtime.block_on(frontend::launch(ode, initial_room)) {
        eprintln!("{error}");
        process::exit(2);
    }
}

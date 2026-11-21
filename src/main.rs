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

use crate::cli::Ode;
use crate::prelude::*;

mod base;
mod cli;
mod config;
mod frontend;
mod message;
mod notifications;
mod oauth;
mod prelude;
mod secrets;
mod secure_store;
mod session_persistence;
#[cfg(test)]
mod tests;
mod verifications;
mod worker;

fn print_exit<T: Display, N>(error: T) -> N {
    eprintln!("{error}");
    process::exit(2);
}

fn setup_logging(settings: &ApplicationSettings) -> tracing_appender::non_blocking::WorkerGuard {
    let log_prefix = format!("ode-log-{}", settings.profile_name);
    let log_dir = settings.dirs.logs.as_path();
    let max_log_files = settings.tunables.max_log_files;
    let log_level = &settings.tunables.log_level;

    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix(log_prefix)
        .max_log_files(max_log_files)
        .build(log_dir)
        .expect("can build appending tracing logger");
    let (appender, guard) = tracing_appender::non_blocking(appender);

    let filter = if let Ok(dirs) = std::env::var(EnvFilter::DEFAULT_ENV) {
        EnvFilter::builder()
            .with_default_directive(Level::WARN.into())
            .parse(dirs)
            .map_err(|err| format!("Unable to parse {}: {err}", EnvFilter::DEFAULT_ENV))
            .unwrap_or_else(print_exit)
    } else {
        EnvFilter::builder()
            .with_default_directive(LevelFilter::OFF.into())
            .parse(log_level)
            .map_err(|err| format!("Unable to parse `log_level`: {err}"))
            .unwrap_or_else(print_exit)
    };

    let subscriber = FmtSubscriber::builder()
        .with_writer(appender)
        .with_env_filter(filter)
        .finish();

    tracing::subscriber::set_global_default(subscriber).expect("setting default subscriber failed");

    guard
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
    if let Some(shell) = ode.completions {
        clap_complete::generate(shell, &mut Ode::command(), "ode", &mut std::io::stdout());
        return;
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
    let initial_room = ode.uri.as_ref().and_then(|uri| {
        MatrixUri::parse(uri)
            .map(|uri| (uri.id().clone(), uri.via().to_owned()))
            .or_else(|_| {
                MatrixToUri::parse(uri).map(|uri| (uri.id().clone(), uri.via().to_owned()))
            })
            .ok()
    });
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

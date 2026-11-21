// Command-line interface for ode.
use std::borrow::Cow;
use std::path::PathBuf;

use clap::Parser;

struct OdeVersion;

impl From<OdeVersion> for clap::builder::Str {
    fn from(_: OdeVersion) -> Self {
        let version: Cow<'static, str> = match option_env!("VERGEN_GIT_SHA") {
            None => env!("CARGO_PKG_VERSION").into(),
            Some(sha) => format!("{} ({sha})", env!("CARGO_PKG_VERSION")).into(),
        };

        version.into()
    }
}

#[derive(Parser)]
#[clap(version = OdeVersion, about, long_about = None)]
#[clap(propagate_version = true)]
pub struct Ode {
    /// Open an offline, interactive preview without a Matrix account.
    #[clap(long)]
    pub demo: bool,

    /// Open account setup and sign in through the TUI.
    #[clap(long, conflicts_with = "demo")]
    pub login: bool,

    #[clap(long, value_parser)]
    pub completions: Option<clap_complete::Shell>,

    #[clap(short = 'P', long, value_parser)]
    pub profile: Option<String>,

    /// Load configuration from this exact directory, bypassing normal discovery.
    #[clap(short = 'C', long, value_parser, value_name = "DIRECTORY", global = true, conflicts_with = "config_file")]
    pub config_directory: Option<PathBuf>,

    /// Load this exact configuration file, bypassing normal discovery.
    #[clap(long = "config", value_name = "FILE", global = true)]
    pub config_file: Option<PathBuf>,

    #[clap(subcommand)]
    pub command: Option<Command>,

    /// `matrix:` uri or `https://matrix.to` link to open
    pub uri: Option<String>,
}

#[derive(clap::Subcommand)]
pub enum Command {
    /// Inspect and validate configuration without opening the TUI.
    Config {
        #[clap(subcommand)]
        command: ConfigCommand,
    },
}

#[derive(clap::Subcommand)]
pub enum ConfigCommand {
    /// Show configuration paths in discovery order.
    Path,
    /// Validate configuration without accessing credentials.
    Check,
    /// Show effective configuration, with sensitive values redacted.
    Show {
        #[clap(long)]
        sources: bool,
    },
}

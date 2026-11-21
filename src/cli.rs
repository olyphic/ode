// Command-line interface for ode.
use std::borrow::Cow;
use std::path::PathBuf;
use std::str::FromStr;

use clap::Parser;
use matrix_sdk::ruma::matrix_uri::MatrixId;
use matrix_sdk::ruma::{MatrixToUri, MatrixUri, OwnedServerName};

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

/// A validated Matrix link, parsed before opening the terminal UI.
#[derive(Clone, Debug)]
pub struct MatrixLink {
    pub id: MatrixId,
    pub via: Vec<OwnedServerName>,
}

impl FromStr for MatrixLink {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let parsed = if value.starts_with("matrix:") {
            MatrixUri::parse(value).map(|uri| (uri.id().clone(), uri.via().to_owned()))
        } else if value.starts_with("https://matrix.to/") {
            MatrixToUri::parse(value).map(|uri| (uri.id().clone(), uri.via().to_owned()))
        } else {
            return Err("expected a valid matrix: URI or https://matrix.to link");
        };
        parsed
            .map(|(id, via)| Self { id, via })
            .map_err(|_| "expected a valid matrix: URI or https://matrix.to link")
    }
}

#[derive(Parser)]
#[clap(version = OdeVersion, about, long_about = None)]
#[clap(propagate_version = true, args_conflicts_with_subcommands = true)]
pub struct Ode {
    /// Open an offline, interactive preview without a Matrix account.
    #[clap(long, conflicts_with_all = ["login", "completions", "uri"])]
    pub demo: bool,

    /// Open the account picker and sign in through the TUI.
    #[clap(long, conflicts_with = "completions")]
    pub login: bool,

    /// Print shell completions to standard output and exit.
    #[clap(long, value_parser, conflicts_with_all = ["profile", "uri"])]
    pub completions: Option<clap_complete::Shell>,

    /// Select the named account profile for this launch without changing the default.
    #[clap(short = 'P', long, value_parser)]
    pub profile: Option<String>,

    /// Load this exact directory, bypassing normal configuration discovery.
    #[clap(
        short = 'C',
        long,
        value_name = "DIRECTORY",
        global = true,
        conflicts_with = "config_file"
    )]
    pub config_directory: Option<PathBuf>,

    /// Load this exact TOML or JSON file, bypassing normal configuration discovery.
    #[clap(long = "config", value_name = "FILE", global = true)]
    pub config_file: Option<PathBuf>,

    #[clap(subcommand)]
    pub command: Option<Command>,

    /// Open a matrix: URI or https://matrix.to link.
    pub uri: Option<MatrixLink>,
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
    /// Show effective configuration as JSON, with sensitive values redacted.
    Show {
        /// Include loaded files and the origin of each effective setting.
        #[clap(long)]
        sources: bool,
    },
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn configuration_path_flags_are_exact_and_mutually_exclusive() {
        let cli = Ode::try_parse_from(["ode", "config", "check", "-C", "/tmp/exact"]).unwrap();
        assert_eq!(cli.config_directory, Some(PathBuf::from("/tmp/exact")));
        let cli = Ode::try_parse_from([
            "ode",
            "--config",
            "/tmp/custom.json",
            "config",
            "show",
            "--sources",
        ])
        .unwrap();
        assert_eq!(cli.config_file, Some(PathBuf::from("/tmp/custom.json")));
        assert!(
            Ode::try_parse_from(["ode", "-C", "/tmp/config", "--config", "/tmp/a.toml"]).is_err()
        );
    }

    #[test]
    fn action_modes_do_not_silently_override_one_another() {
        for args in [
            vec!["ode", "--login", "--demo"],
            vec!["ode", "--demo", "--completions", "bash"],
            vec!["ode", "--login", "--completions", "bash"],
            vec!["ode", "--profile", "work", "--completions", "bash"],
            vec!["ode", "--login", "config", "check"],
            vec!["ode", "--demo", "config", "check"],
            vec!["ode", "--completions", "bash", "config", "check"],
            vec!["ode", "--profile", "work", "config", "show"],
        ] {
            assert!(Ode::try_parse_from(&args).is_err(), "accepted incompatible modes: {args:?}");
        }
        assert!(Ode::try_parse_from(["ode", "--login", "-P", "work"]).is_ok());
        assert!(Ode::try_parse_from(["ode", "--demo", "-C", "/tmp/config"]).is_ok());
    }

    #[test]
    fn matrix_links_are_validated_before_launch() {
        for uri in [
            "matrix:r/room:example.org",
            "https://matrix.to/#/#room:example.org",
            "https://matrix.to/#/@alice:example.org",
        ] {
            assert!(Ode::try_parse_from(["ode", uri]).unwrap().uri.is_some());
        }
        for uri in [
            "garbage",
            "https://example.org/",
            "https://matrix.to/",
            "matrix:",
            "http://matrix.to/#/#room:example.org",
        ] {
            assert!(Ode::try_parse_from(["ode", uri]).is_err(), "accepted {uri}");
        }
    }

    #[test]
    fn help_describes_profile_and_completion_behavior() {
        let mut help = Vec::new();
        Ode::command().write_long_help(&mut help).unwrap();
        let help = String::from_utf8(help).unwrap();
        assert!(help.contains("without changing the default"));
        assert!(help.contains("Print shell completions"));
        assert!(help.contains("exact directory"));
    }
}

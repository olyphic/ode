// Command-line interface for ode.
use std::borrow::Cow;
use std::path::PathBuf;
use std::str::FromStr;

use clap::{CommandFactory, Parser};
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
#[clap(propagate_version = true)]
pub struct Ode {
    /// Export the matching native audio source/relink archive and exit without opening an account.
    #[clap(long, value_name = "PATH", conflicts_with_all = ["demo", "login", "completions", "profile", "uri", "config_directory", "config_file"])]
    pub export_audio_source: Option<PathBuf>,

    /// Open an offline, interactive preview without a Matrix account.
    #[clap(long, conflicts_with_all = ["login", "completions", "uri"])]
    pub demo: bool,

    /// Open the account picker and sign in through the TUI.
    #[clap(long, conflicts_with = "completions")]
    pub login: bool,

    /// Print shell completions to standard output and exit.
    #[clap(long, value_parser, conflicts_with_all = ["profile", "uri"])]
    pub completions: Option<clap_complete::Shell>,

    /// Select the saved account alias for this launch (legacy --profile spelling).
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

    /// Load this exact Lua file (TOML/JSON accepted for inspection or migration).
    #[clap(long = "config", value_name = "FILE", global = true)]
    pub config_file: Option<PathBuf>,

    #[clap(subcommand)]
    pub command: Option<Command>,

    /// Open a matrix: URI or https://matrix.to link.
    pub uri: Option<MatrixLink>,
}

impl Ode {
    /// Config path flags are global and may precede subcommands. Validate action
    /// modes separately because Clap's broad subcommand conflict setting also
    /// rejects those legitimate global options.
    pub(crate) fn validate_modes(&self) -> Result<(), clap::Error> {
        if self.command.is_some() &&
            (self.demo ||
                self.login ||
                self.completions.is_some() ||
                self.export_audio_source.is_some() ||
                self.profile.is_some() ||
                self.uri.is_some())
        {
            return Err(Self::command().error(
                clap::error::ErrorKind::ArgumentConflict,
                "config commands cannot be combined with TUI, profile, URI, completion, or audio source export actions",
            ));
        }
        Ok(())
    }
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
    /// List Lua setting paths, types, defaults and keyboard metadata without loading config.
    Schema,
    /// List named actions, contexts and argument signatures without loading config.
    Actions,
    /// Print generated LuaLS annotations; save to an editor library, not the config root.
    LuaTypes {
        #[clap(long, default_value = "ode", value_parser = ["ode", "ode.keys", "ode.environment"])]
        module: String,
    },
    /// Preview legacy TOML/JSON import; --apply publishes Lua and account data.
    Migrate {
        #[clap(long)]
        apply: bool,
    },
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
    fn native_audio_source_export_is_an_explicit_offline_action() {
        let cli = Ode::try_parse_from(["ode", "--export-audio-source", "matching-source.tar.gz"])
            .unwrap();
        assert_eq!(cli.export_audio_source, Some(PathBuf::from("matching-source.tar.gz")));
        assert!(cli.validate_modes().is_ok());
        for action in [
            "--demo",
            "--login",
            "--completions=bash",
            "--profile=saved",
            "--config=ode.lua",
            "--config-directory=private",
        ] {
            assert!(
                Ode::try_parse_from(["ode", "--export-audio-source", "source.tar.gz", action])
                    .is_err(),
                "{action}"
            );
        }
        let cli = Ode::try_parse_from([
            "ode",
            "--export-audio-source",
            "source.tar.gz",
            "config",
            "schema",
        ])
        .unwrap();
        assert!(cli.validate_modes().is_err());
    }

    #[test]
    fn lua_discovery_commands_and_annotation_module_names_are_explicit() {
        for command in ["schema", "actions"] {
            assert!(Ode::try_parse_from(["ode", "config", command]).is_ok());
        }
        for module in ["ode", "ode.keys", "ode.environment"] {
            assert!(
                Ode::try_parse_from(["ode", "config", "lua-types", "--module", module]).is_ok()
            );
        }
        assert!(Ode::try_parse_from(["ode", "config", "lua-types", "--module", "other"]).is_err());
    }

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
        for args in [
            vec!["ode", "-C", "/tmp/exact", "config", "show", "--sources"],
            vec!["ode", "config", "-C", "/tmp/exact", "show", "--sources"],
            vec!["ode", "config", "show", "--sources", "-C", "/tmp/exact"],
            vec![
                "ode",
                "--config",
                "/tmp/custom.json",
                "config",
                "show",
                "--sources",
            ],
            vec![
                "ode",
                "config",
                "--config",
                "/tmp/custom.json",
                "show",
                "--sources",
            ],
            vec![
                "ode",
                "config",
                "show",
                "--sources",
                "--config",
                "/tmp/custom.json",
            ],
        ] {
            let cli = Ode::try_parse_from(&args).unwrap();
            cli.validate_modes().unwrap();
            assert!(matches!(
                cli.command,
                Some(Command::Config { command: ConfigCommand::Show { sources: true } })
            ));
        }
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
            let result = Ode::try_parse_from(&args).and_then(|cli| {
                cli.validate_modes()?;
                Ok(cli)
            });
            assert!(result.is_err(), "accepted incompatible modes: {args:?}");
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
        assert!(help.contains("saved account alias"));
        assert!(help.contains("Lua file"));
        assert!(help.contains("Print shell completions"));
        assert!(help.contains("exact directory"));
    }
}

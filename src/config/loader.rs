//! Read-only configuration discovery, source-aware validation and inheritance.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Directories, OdeConfig, validate_profile_name};
use crate::cli::Ode;

#[derive(Clone, Debug)]
pub(crate) struct ConfigLocation {
    directories: Vec<PathBuf>,
    exact_file: Option<PathBuf>,
    explicit: bool,
}

pub(crate) struct LoadedConfig {
    pub config: OdeConfig,
    pub lua: Option<crate::lua_config::Evaluated>,
    pub sources: Vec<PathBuf>,
    /// Keyboard documents accumulate in source/include order instead of replacing arrays.
    pub keyboard_layers: Vec<crate::keyboard_config::Layer>,
    pub keyboard: crate::keyboard_config::Compiled,
    /// Winning configured leaves and atomic-replacement roots, before profile inheritance.
    pub origins: BTreeMap<String, PathBuf>,
    profile_sources: BTreeMap<String, PathBuf>,
}

impl ConfigLocation {
    pub(crate) fn from_cli(cli: &Ode) -> Result<Self, String> {
        let xdg = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| dirs::home_dir().map(|home| home.join(".config")));
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let native = dirs::config_dir();
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let native = None;
        if let Some(path) = &cli.config_file {
            let path = absolute(path)?;
            supported(&path)?;
            return Ok(Self {
                directories: vec![path.parent().expect("absolute file has a parent").to_owned()],
                exact_file: Some(path),
                explicit: true,
            });
        }
        Self::from_bases(cli.config_directory.clone(), xdg, native)
    }

    pub(crate) fn from_bases(
        explicit_directory: Option<PathBuf>,
        xdg: Option<PathBuf>,
        native: Option<PathBuf>,
    ) -> Result<Self, String> {
        if let Some(directory) = explicit_directory {
            return Ok(Self {
                directories: vec![absolute(&directory)?],
                exact_file: None,
                explicit: true,
            });
        }
        let mut directories = Vec::new();
        for base in [xdg, native].into_iter().flatten() {
            let directory = absolute(&base)?.join("ode");
            if !directories.contains(&directory) {
                directories.push(directory);
            }
        }
        if directories.is_empty() {
            return Err("No configuration directory was found. Specify one with -C.".into());
        }
        Ok(Self { directories, exact_file: None, explicit: false })
    }

    fn file_in(directory: &Path) -> PathBuf {
        let toml = directory.join("config.toml");
        let json = directory.join("config.json");
        if toml.is_file() || !json.is_file() {
            toml
        } else {
            json
        }
    }

    pub(crate) fn paths(&self) -> Vec<PathBuf> {
        if let Some(path) = &self.exact_file {
            return vec![path.clone()];
        }
        self.directories.iter().map(|directory| Self::file_in(directory)).collect()
    }

    pub(crate) fn write_path(&self) -> PathBuf {
        let paths = self.paths();
        paths.iter().rev().find(|path| path.exists()).cloned().unwrap_or_else(|| {
            let index = if cfg!(target_os = "windows") {
                paths.len() - 1
            } else {
                0
            };
            paths[index].clone()
        })
    }

    pub(crate) fn state_path(&self) -> PathBuf {
        if self.explicit {
            return self
                .write_path()
                .parent()
                .expect("config has a parent")
                .join("account-state.json");
        }
        // Discovery already requires a home/config root. The fallback keeps platforms without
        // a local-data root usable, without changing normal Linux/macOS/Windows locations.
        dirs::data_local_dir()
            .map(|base| base.join("ode/account-state.json"))
            .unwrap_or_else(|| {
                self.write_path()
                    .parent()
                    .expect("config has a parent")
                    .join("account-state.json")
            })
    }

    pub(crate) fn lua_path(&self) -> Option<PathBuf> {
        if let Some(path) = &self.exact_file {
            return (path.extension().is_some_and(|extension| extension == "lua"))
                .then(|| path.clone());
        }
        self.directories
            .iter()
            .rev()
            .map(|directory| directory.join("config.lua"))
            .find(|path| path.exists())
    }

    pub(crate) fn lua_write_path(&self) -> PathBuf {
        self.lua_path().unwrap_or_else(|| {
            self.write_path().parent().expect("config parent").join("config.lua")
        })
    }

    pub(crate) fn registry_path(&self, config: &OdeConfig) -> Result<PathBuf, String> {
        Ok(config.global_directories()?.data.join("application.sqlite3"))
    }

    pub(crate) fn cache_identity(&self) -> String {
        format!("{:?}|{:?}", self.directories, self.exact_file)
    }

    pub(crate) fn load(&self) -> Result<LoadedConfig, String> {
        if let Some((path, evaluated)) =
            crate::profile_settings::cached_location(&self.cache_identity())
        {
            return Self::from_lua(evaluated, Some(&path));
        }
        if let Some(path) = self.lua_path() {
            return Self::from_lua(crate::lua_config::load(&path)?, Some(&path));
        }
        let legacy = self.load_legacy()?;
        if !legacy.sources.is_empty() {
            return Ok(legacy);
        }
        Self::from_lua(crate::lua_config::builtins()?, None)
    }

    fn from_lua(
        evaluated: crate::lua_config::Evaluated,
        path: Option<&Path>,
    ) -> Result<LoadedConfig, String> {
        let selected = path
            .and_then(crate::profile_settings::selected_for)
            .filter(|id| evaluated.profiles.contains_key(id))
            .or_else(|| evaluated.default_profile.clone())
            .unwrap_or_else(|| "default".into());
        let profile = evaluated.profiles.get(&selected).ok_or("Unknown preference profile")?;
        let mut config = evaluated.process.clone();
        config.settings =
            Some(profile.settings.clone().merge(config.settings.take().unwrap_or_default()));
        config.global_directories()?;
        config.logging_values()?;
        Ok(LoadedConfig {
            sources: evaluated.sources.clone(),
            keyboard_layers: profile.keyboard_layers.clone(),
            keyboard: profile.keyboard.clone(),
            config,
            lua: Some(evaluated),
            origins: BTreeMap::new(),
            profile_sources: BTreeMap::new(),
        })
    }

    pub(crate) fn load_legacy(&self) -> Result<LoadedConfig, String> {
        let mut loaded = LoadedConfig {
            config: OdeConfig::default(),
            lua: None,
            sources: Vec::new(),
            keyboard_layers: Vec::new(),
            keyboard: crate::keyboard_config::compile(&[])?,
            origins: BTreeMap::new(),
            profile_sources: BTreeMap::new(),
        };
        for path in self.paths() {
            match fs::metadata(&path) {
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound &&
                        self.exact_file.is_none() =>
                {
                    continue;
                },
                Err(error) => return Err(format!("Could not read {}: {error}", path.display())),
                Ok(_) => {},
            }
            load_layer(&path, true, &mut loaded)?;
        }
        for name in loaded.config.profiles.keys() {
            if !validate_profile_name(name) {
                return Err(format!(
                    "Invalid profile name {name:?}; use letters, numbers, dots, and hyphens, starting with a letter or number"
                ));
            }
        }
        // Validate merged profiles only: included/layered fragments may be incomplete.
        loaded.config.global_directories()?;
        loaded.config.logging_values().map_err(|error| {
            let field = if error.starts_with("logging.max_files") {
                "logging.max_files"
            } else {
                "logging.level"
            };
            let source = loaded.origins.get(field);
            source.map_or_else(|| error.clone(), |source| format!("{}: {error}", source.display()))
        })?;
        for (name, profile) in &loaded.config.profiles {
            if profile.user_id.is_none() {
                let source = loaded
                    .profile_sources
                    .get(name)
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                return Err(format!("{source}: profiles.{name}.user_id: missing required field"));
            }
            if let Some(url) = &profile.url &&
                (!matches!(url.scheme(), "http" | "https") ||
                    url.host_str().is_none() ||
                    !url.username().is_empty() ||
                    url.password().is_some() ||
                    url.query().is_some() ||
                    url.fragment().is_some())
            {
                let field = format!("profiles.{name}.url");
                let source = loaded
                    .origins
                    .get(&field)
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                return Err(format!(
                    "{source}: {field}: must be an HTTP(S) homeserver URL without credentials, query, or fragment"
                ));
            }
            profile
                .dirs
                .clone()
                .unwrap_or_default()
                .merge(loaded.config.dirs.clone().unwrap_or_default())
                .try_values()
                .map_err(|_| format!("Profile {name:?}: unable to resolve directories"))?;
        }
        loaded.keyboard = crate::keyboard_config::compile(&loaded.keyboard_layers)?;
        Ok(loaded)
    }
}

fn absolute(path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute() {
        Ok(path.to_owned())
    } else {
        std::env::current_dir()
            .map(|directory| directory.join(path))
            .map_err(|error| format!("Could not resolve configuration path: {error}"))
    }
}

fn supported(path: &Path) -> Result<(), String> {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("toml" | "json" | "lua") => Ok(()),
        _ => {
            Err(format!(
                "Unsupported configuration file {}: use .lua (or .toml/.json for migration)",
                path.display()
            ))
        },
    }
}

fn load_layer(
    path: &Path,
    includes_allowed: bool,
    loaded: &mut LoadedConfig,
) -> Result<(), String> {
    let (mut config, value) = read(path)?;
    for name in config.profiles.keys() {
        loaded.profile_sources.insert(name.clone(), path.to_owned());
    }
    if !includes_allowed && !config.include.is_empty() {
        return Err(format!("{}: include: nested includes are not supported", path.display()));
    }
    let includes = std::mem::take(&mut config.include);
    resolve_paths(&mut config, path)?;
    let mut leaves = BTreeMap::new();
    collect_origins(&value, "", path, &mut leaves);
    // Atomic replacement resets omitted fields too. Keep a root marker, even for an
    // empty table, so inspection can attribute those resets without inheriting old origins.
    for key in replacement_roots(&value) {
        loaded
            .origins
            .retain(|name, _| name != &key && !name.starts_with(&format!("{key}.")));
        leaves.insert(key, path.to_owned());
    }
    loaded.origins.extend(leaves);
    loaded.sources.push(path.to_owned());
    if let Some(document) = &config.keyboard {
        loaded.keyboard_layers.push(crate::keyboard_config::Layer {
            origins: Default::default(),
            source: path.display().to_string(),
            document: document.clone(),
        });
    }
    loaded.config = config.merge(std::mem::take(&mut loaded.config));
    for (index, include) in includes.iter().enumerate() {
        let expanded = shellexpand::full(include)
            .map_err(|_| format!("{}: include[{index}]: unable to expand path", path.display()))?;
        let include_path = path.parent().expect("source has a parent").join(expanded.as_ref());
        let metadata = fs::metadata(&include_path).map_err(|error| {
            format!(
                "{}: include[{index}]: could not read {}: {error}",
                path.display(),
                include_path.display()
            )
        })?;
        if metadata.is_dir() {
            let mut files = fs::read_dir(&include_path)
                .map_err(|error| {
                    format!("Could not read include directory {}: {error}", include_path.display())
                })?
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| {
                    format!(
                        "Could not enumerate include directory {}: {error}",
                        include_path.display()
                    )
                })?;
            files.sort_unstable();
            for file in files {
                if matches!(
                    file.extension().and_then(|value| value.to_str()),
                    Some("toml" | "json")
                ) {
                    load_layer(&file, false, loaded)?;
                }
            }
        } else {
            load_layer(&include_path, false, loaded)?;
        }
    }
    Ok(())
}

fn replacement_roots(value: &Value) -> Vec<String> {
    fn settings_roots(value: &Value, prefix: &str, roots: &mut Vec<String>) {
        let Some(settings) = value.get("settings").and_then(Value::as_object) else {
            return;
        };
        for field in ["proxy", "security"] {
            if settings.get(field).is_some_and(|value| !value.is_null()) {
                roots.push(format!("{prefix}settings.{field}"));
            }
        }
        // User/room override maps merge entries, but each entry replaces its old value.
        for field in ["users", "rooms"] {
            if let Some(entries) = settings.get(field).and_then(Value::as_object) {
                roots.extend(entries.keys().map(|key| format!("{prefix}settings.{field}.{key}")));
            }
        }
    }
    let mut roots = Vec::new();
    settings_roots(value, "", &mut roots);
    if let Some(profiles) = value.get("profiles").and_then(Value::as_object) {
        for (name, value) in profiles {
            settings_roots(value, &format!("profiles.{name}."), &mut roots);
        }
    }
    roots
}

fn collect_origins(
    value: &Value,
    prefix: &str,
    source: &Path,
    origins: &mut BTreeMap<String, PathBuf>,
) {
    if value.is_null() {
        return;
    }
    if let Some(object) = value.as_object() {
        for (name, value) in object {
            if prefix.is_empty() && name == "include" {
                continue;
            }
            // HeaderMap lowercases field names; provenance must use its effective spelling.
            let name = if prefix.ends_with("settings.proxy.headers") {
                name.to_ascii_lowercase()
            } else {
                name.clone()
            };
            let key = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}.{name}")
            };
            collect_origins(value, &key, source, origins);
        }
    } else {
        origins.insert(prefix.to_owned(), source.to_owned());
    }
}

/// Do not render parser source excerpts or invalid values: they can contain credentials.
fn safe_message(message: &str) -> String {
    if message.starts_with("unknown field `") ||
        message.starts_with("missing field `") ||
        message.starts_with("duplicate field `")
    {
        message.lines().next().unwrap_or("invalid configuration").to_owned()
    } else {
        "invalid configuration value or syntax; check the field type and supported values".into()
    }
}

fn read(path: &Path) -> Result<(OdeConfig, Value), String> {
    supported(path)?;
    let source = fs::read_to_string(path)
        .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
    match path.extension().and_then(|value| value.to_str()) {
        Some("json") => {
            let config = serde_json::from_str(&source).map_err(|error: serde_json::Error| {
                format!(
                    "{}:{}:{}: {}",
                    path.display(),
                    error.line(),
                    error.column(),
                    safe_message(&error.to_string())
                )
            })?;
            let value = serde_json::from_str(&source).expect("typed JSON already validated");
            Ok((config, value))
        },
        _ => {
            let config = toml::from_str(&source).map_err(|error: toml::de::Error| {
                let offset = error.span().map(|span| span.start).unwrap_or(0).min(source.len());
                let prefix = &source[..source.floor_char_boundary(offset)];
                let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
                let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
                format!("{}:{line}:{column}: {}", path.display(), safe_message(error.message()))
            })?;
            let raw: toml::Value = toml::from_str(&source).expect("typed TOML already validated");
            let value = serde_json::to_value(raw).expect("configuration TOML maps to JSON");
            Ok((config, value))
        },
    }
}

fn resolve_paths(config: &mut OdeConfig, source: &Path) -> Result<(), String> {
    let base = source.parent().expect("config source has a parent");
    let resolve = |field: &str, value: &mut Option<String>| -> Result<(), String> {
        if let Some(raw) = value {
            let expanded = shellexpand::full(raw)
                .map_err(|_| format!("{}: {field}: unable to expand path", source.display()))?;
            *raw = base.join(expanded.as_ref()).to_string_lossy().into_owned();
        }
        Ok(())
    };
    let dirs = |prefix: &str, dirs: &mut Directories| -> Result<(), String> {
        resolve(&format!("{prefix}.cache"), &mut dirs.cache)?;
        resolve(&format!("{prefix}.data"), &mut dirs.data)?;
        resolve(&format!("{prefix}.downloads"), &mut dirs.downloads)
    };
    if let Some(values) = &mut config.dirs {
        dirs("dirs", values)?;
    }
    for (name, profile) in &mut config.profiles {
        if let Some(values) = &mut profile.dirs {
            dirs(&format!("profiles.{name}.dirs"), values)?;
        }
    }
    if let Some(logging) = &mut config.logging {
        resolve("logging.directory", &mut logging.directory)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    fn scope(directory: &Path) -> ConfigLocation {
        ConfigLocation::from_bases(Some(directory.to_owned()), None, None).unwrap()
    }

    #[test]
    fn exact_directory_file_and_state_scopes_bypass_discovery() {
        let root = tempfile::tempdir().unwrap();
        let location = scope(root.path());
        assert_eq!(location.paths(), vec![root.path().join("config.toml")]);
        assert_eq!(location.write_path(), root.path().join("config.toml"));
        assert_eq!(location.state_path(), root.path().join("account-state.json"));
        let cli = Ode::try_parse_from([
            "ode",
            "--config",
            root.path().join("custom.json").to_str().unwrap(),
        ])
        .unwrap();
        let location = ConfigLocation::from_cli(&cli).unwrap();
        assert_eq!(location.paths(), vec![root.path().join("custom.json")]);
        assert!(location.load().is_err());
    }

    #[test]
    fn includes_are_sorted_typed_and_keep_source_relative_paths_and_origins() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("parts")).unwrap();
        fs::write(
            root.path().join("config.toml"),
            "include=['parts']\n[settings]\nrequest_timeout=1\n[dirs]\ndata='root-data'",
        )
        .unwrap();
        fs::write(
            root.path().join("parts/01.toml"),
            "[settings]\nrequest_timeout=2\ntyping_notice_send=false\n[dirs]\ncache='part-cache'",
        )
        .unwrap();
        fs::write(root.path().join("parts/02.json"), r#"{"settings":{"request_timeout":3}}"#)
            .unwrap();
        let loaded = scope(root.path()).load().unwrap();
        let values = loaded.config.global_tunables();
        assert_eq!(values.request_timeout, 3);
        assert!(!values.typing_notice_send);
        let dirs = loaded.config.global_directories().unwrap();
        assert_eq!(dirs.data, root.path().join("root-data"));
        assert_eq!(dirs.cache, root.path().join("parts/part-cache"));
        assert_eq!(loaded.origins["settings.request_timeout"], root.path().join("parts/02.json"));
        assert_eq!(loaded.sources.len(), 3);
        assert!(!dirs.data.exists());
        assert!(!dirs.cache.exists());
    }

    #[test]
    fn keyboard_documents_accumulate_across_sorted_toml_and_json_includes() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("parts")).unwrap();
        fs::write(
            root.path().join("config.toml"),
            "include=['parts']\n[keyboard]\nversion=1\n[[keyboard.bind]]\ncontext='composer'\nkeys=['ctrl+enter']\naction='composer.send'",
        )
        .unwrap();
        fs::write(
            root.path().join("parts/01.toml"),
            "[keyboard]\nversion=1\n[[keyboard.unbind]]\ncontext='composer'\naction='composer.send'",
        )
        .unwrap();
        fs::write(
            root.path().join("parts/02.json"),
            r#"{"keyboard":{"version":1,"bind":[{"context":"composer","keys":["alt+enter"],"action":"composer.send"}]}}"#,
        )
        .unwrap();
        let loaded = scope(root.path()).load().unwrap();
        assert_eq!(loaded.keyboard_layers.len(), 3);
        assert_eq!(
            loaded.keyboard_layers[0].source,
            root.path().join("config.toml").display().to_string()
        );
        assert_eq!(
            loaded.keyboard_layers[1].source,
            root.path().join("parts/01.toml").display().to_string()
        );
        assert_eq!(
            loaded.keyboard_layers[2].source,
            root.path().join("parts/02.json").display().to_string()
        );
        assert_eq!(loaded.keyboard_layers[0].document.bind.len(), 1);
        assert_eq!(loaded.keyboard_layers[1].document.unbind.len(), 1);
        assert_eq!(loaded.keyboard_layers[2].document.bind.len(), 1);
    }

    #[test]
    fn keyboard_is_global_only_and_parser_diagnostics_do_not_echo_values() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        for source in [
            "[profiles.work]\nuser_id='@me:example.org'\n[profiles.work.keyboard]\nversion=1",
            "[keyboard]\nversion=1\nunknown_keyboard_field='keyboard-secret-canary'",
            "[keyboard]\nversion='keyboard-secret-canary'",
        ] {
            fs::write(&path, source).unwrap();
            let error = scope(root.path()).load().err().unwrap();
            assert!(error.contains("config.toml"), "{error}");
            assert!(!error.contains("keyboard-secret-canary"), "{error}");
        }
    }

    #[test]
    fn keyboard_static_validation_reports_source_table_without_argument_contents() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        fs::write(
            &path,
            "[keyboard]\n[[keyboard.bind]]\ncontext='composer'\nkeys=['ctrl+enter']\naction='composer.send'\nargument='keyboard-argument-secret-canary'",
        )
        .unwrap();
        let error = scope(root.path()).load().err().unwrap();
        assert!(error.contains("config.toml: keyboard.bind[0]"), "{error}");
        assert!(!error.contains("keyboard-argument-secret-canary"), "{error}");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn include_failures_and_unknown_fields_are_visible_and_source_aware() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        for (source, expected) in [
            ("include=['missing.toml']", "include[0]"),
            ("[settings]\nrequest_timout=1", "request_timout"),
            ("[opentui]\ndefault_profile='work'", "opentui"),
        ] {
            fs::write(&path, source).unwrap();
            let error = scope(root.path()).load().err().unwrap();
            assert!(error.contains(expected), "{error}");
            assert!(error.contains("config.toml"));
        }
        fs::write(&path, "include=['part.toml']").unwrap();
        fs::write(root.path().join("part.toml"), "include=['nested.toml']").unwrap();
        assert!(scope(root.path()).load().err().unwrap().contains("nested includes"));
    }

    #[test]
    fn diagnostic_errors_do_not_echo_secret_values_or_source_lines() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        for source in [
            "[settings.proxy]\nurl='secret-canary'",
            "[settings.proxy]\nauth=['secret-canary']",
            "[settings.proxy]\nauth = 'secret-canary' invalid",
        ] {
            fs::write(&path, source).unwrap();
            let error = scope(root.path()).load().err().unwrap();
            assert!(!error.contains("secret-canary"), "{error}");
            assert!(error.contains("config.toml:"));
        }
        fs::remove_file(&path).unwrap();
        fs::write(
            root.path().join("config.json"),
            r#"{"settings":{"proxy":{"url":"secret-canary"}}}"#,
        )
        .unwrap();
        let error = scope(root.path()).load().err().unwrap();
        assert!(!error.contains("secret-canary"), "{error}");
        assert!(error.contains("config.json:"));
    }

    #[test]
    fn invalid_proxy_schemes_are_rejected_before_startup() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        for url in [
            "file:///private-proxy-secret",
            "mailto:private-proxy-secret@example.org",
        ] {
            fs::write(&path, format!("[settings.proxy]\nurl = '{url}'\n")).unwrap();
            let error = scope(root.path()).load().err().unwrap();
            assert!(error.contains("config.toml:"));
            assert!(!error.contains("private-proxy-secret"));
        }
    }

    #[test]
    fn missing_profile_identity_diagnostic_names_its_defining_file() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("config.toml"), "include=['unrelated.toml']\n[profiles.work]\n")
            .unwrap();
        fs::write(root.path().join("unrelated.toml"), "[settings]\nrequest_timeout=30\n").unwrap();
        let error = scope(root.path()).load().err().unwrap();
        assert!(error.starts_with(root.path().join("config.toml").to_str().unwrap()));
        assert!(error.contains("profiles.work.user_id"));
    }

    #[test]
    fn resolved_directory_values_do_not_expand_literal_dollar_names_again() {
        let values = super::super::Directories {
            data: Some("/synthetic/$literal/data".into()),
            cache: Some("/synthetic/$literal/cache".into()),
            downloads: Some("/synthetic/$literal/downloads".into()),
        }
        .try_values()
        .unwrap();
        assert_eq!(values.data, PathBuf::from("/synthetic/$literal/data"));
        let logging = super::super::Logging {
            directory: Some("/synthetic/$literal/logs".into()),
            ..Default::default()
        }
        .values()
        .unwrap();
        assert_eq!(logging.directory, PathBuf::from("/synthetic/$literal/logs"));
    }

    #[test]
    fn empty_atomic_overrides_keep_root_markers_and_header_origins_use_effective_case() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("config.toml"),
            r#"
            [settings.proxy.headers]
            X-Secret = "synthetic"
            [profiles.work]
            user_id = "@alice:example.org"
            [profiles.work.settings.proxy]
            [profiles.work.settings.security]
            [profiles.work.settings.users."@alice:example.org"]
            [profiles.work.settings.rooms."!room:example.org"]
        "#,
        )
        .unwrap();
        let loaded = scope(root.path()).load().unwrap();
        let source = root.path().join("config.toml");
        for key in [
            "profiles.work.settings.proxy",
            "profiles.work.settings.security",
            "profiles.work.settings.users.@alice:example.org",
            "profiles.work.settings.rooms.!room:example.org",
            "settings.proxy.headers.x-secret",
        ] {
            assert_eq!(loaded.origins.get(key), Some(&source), "{key}");
        }
        assert!(!loaded.origins.contains_key("settings.proxy.headers.X-Secret"));
    }

    #[test]
    fn proxy_origins_drop_inherited_auth_and_headers() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("config.toml"), "include=['proxy.toml']\n[settings.proxy]\nurl='https://example.org'\nauth='synthetic'\n[settings.proxy.headers]\nAuthorization='synthetic'").unwrap();
        fs::write(
            root.path().join("proxy.toml"),
            "[settings.proxy]\nurl='socks5://localhost:1080'",
        )
        .unwrap();
        let loaded = scope(root.path()).load().unwrap();
        assert!(!loaded.origins.contains_key("settings.proxy.auth"));
        assert!(!loaded.origins.contains_key("settings.proxy.headers.Authorization"));
        assert!(loaded.config.global_tunables().proxy.auth.is_none());
    }
}

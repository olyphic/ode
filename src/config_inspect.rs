//! Read-only, redacted views of the same configuration used by account startup.
use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use url::Url;

use crate::cli::{ConfigCommand, Ode};
use crate::config::{
    ApplicationSettings,
    ConfigLocation,
    DirectoryValues,
    LoadedConfig,
    MarkupFormat,
    NotifyVia,
    OdeConfig,
    ProxyUrl,
    TunableValues,
    UserDisplayStyle,
};

pub(crate) fn run(cli: &Ode, command: &ConfigCommand) -> Result<String, String> {
    // Discovery must remain available even when the active configuration is invalid.
    let discovery = match command {
        ConfigCommand::Schema => Some(crate::lua_schema::schema()?),
        ConfigCommand::Actions => Some(crate::lua_schema::actions()),
        ConfigCommand::LuaTypes { module } => return crate::lua_schema::lua_types(module),
        _ => None,
    };
    if let Some(discovery) = discovery {
        return serde_json::to_string_pretty(&discovery)
            .map(|value| value + "\n")
            .map_err(|_| "Could not format configuration metadata".into());
    }
    let location = ConfigLocation::from_cli(cli)?;
    if let ConfigCommand::Migrate { apply } = command {
        return crate::config_migration::run(&location, *apply);
    }
    let loaded = location.load()?;
    // Resolve every profile even for `check`, without opening stores or preparing directories.
    let mut effective = effective_config(&loaded.config)?;
    effective["keyboard"] = loaded.keyboard.inspection();
    let mut inspection_profile = None;
    if let Some(evaluated) = &loaded.lua {
        effective["custom_actions"] = crate::lua_schema::custom_actions(&evaluated.actions);
        let mut profiles = Map::new();
        for (id, profile) in &evaluated.profiles {
            let config = evaluated.apply_profile(id)?;
            let mut value = effective_config(&config)?;
            value["label"] = json!(profile.label);
            value["keyboard"] = profile.keyboard.inspection();
            profiles.insert(id.clone(), value);
        }
        effective["profiles"] = profiles.into();
        effective["default_profile"] =
            json!(evaluated.default_profile.as_deref().unwrap_or("default"));
        effective["account_storage"] = json!("application registry (not opened)");
        let entry = crate::profile_settings::cached_location(&location.cache_identity())
            .map(|(path, _)| path)
            .or_else(|| location.lua_path());
        let selected = entry
            .as_deref()
            .and_then(crate::profile_settings::selected_for)
            .filter(|id| evaluated.profiles.contains_key(id))
            .or_else(|| evaluated.default_profile.clone())
            .unwrap_or_else(|| crate::lua_config::DEFAULT_PROFILE.into());
        effective["inspection_profile"] = json!(selected);
        inspection_profile = Some(selected);
    }
    let output = match command {
        ConfigCommand::Migrate { .. } => unreachable!("handled before loading"),
        ConfigCommand::Schema | ConfigCommand::Actions | ConfigCommand::LuaTypes { .. } => {
            unreachable!("handled before loading")
        },
        ConfigCommand::Path => {
            if loaded.lua.is_some() {
                let selected = loaded.sources.first().cloned();
                let paths = location.paths();
                let candidates = paths
                    .iter()
                    .map(|path| {
                        if path.extension().is_some_and(|extension| extension == "lua") {
                            path.clone()
                        } else {
                            path.parent().expect("configuration parent").join("config.lua")
                        }
                    })
                    .collect::<Vec<_>>();
                let target = selected.clone().unwrap_or_else(|| location.lua_write_path());
                json!({
                    "format":"lua",
                    "selected_entry":selected,
                    "paths":candidates,
                    "discovery_order":"lowest to highest priority; one entry selected",
                    "loaded":loaded.sources,
                    "write_path":target,
                    "registry_path":location.registry_path(&loaded.config)?,
                    "legacy_migration":{
                        "paths":paths.into_iter().filter(|path|path.extension().is_some_and(|extension|extension=="toml"||extension=="json")).collect::<Vec<_>>(),
                        "account_state_path":location.state_path(),
                    },
                })
            } else {
                json!({
                    "paths": location.paths(),
                    "loaded": loaded.sources,
                    "write_path": location.write_path(),
                    "state_path": location.state_path(),
                })
            }
        },
        ConfigCommand::Check => return Ok("Configuration is valid.\n".into()),
        ConfigCommand::Show { sources: false } => effective,
        ConfigCommand::Show { sources: true } => {
            let origins = effective_origins(&effective, &loaded, inspection_profile.as_deref());
            let mut output =
                json!({ "config": effective, "sources": loaded.sources, "origins": origins });
            if loaded.lua.is_some() {
                output["provenance"] = json!({
                    "scalar_granularity":"declaration setters retain file/line; legacy computed/copied table values retain evaluation entry and scope",
                    "keymap_granularity":"declaration operations retain file/line; legacy typed helpers retain their helper call origin",
                    "selection":"read-only inspection uses configured/default profile unless an in-process selection is already active; account registry is not opened",
                });
            }
            output
        },
    };
    serde_json::to_string_pretty(&output)
        .map(|output| output + "\n")
        .map_err(|_| "Could not format configuration output.".into())
}

pub(crate) fn effective_config(config: &OdeConfig) -> Result<Value, String> {
    if let Some(default) = &config.default_profile &&
        !config.profiles.contains_key(default)
    {
        return Err(format!("default_profile refers to an unknown profile {default:?}."));
    }
    let logging = config.logging_values()?;
    let mut profiles = Map::new();
    for name in config.profiles.keys() {
        let settings = ApplicationSettings::from_config(config.clone(), name)
            .map_err(|error| error.to_string())?;
        let tunables = settings.tunables.clone();
        let merged = config.profiles[name]
            .settings
            .clone()
            .unwrap_or_default()
            .merge(config.settings.clone().unwrap_or_default());
        let cache_policy = merged.cache_policy.unwrap_or_default().inspection();
        profiles.insert(
            name.clone(),
            json!({
                "user_id": settings.user_id.as_str(),
                "url": settings.profile.url.as_ref().map(redact_url),
                "dirs": directories(&settings.dirs),
                "settings": tunables_json(tunables, cache_policy),
            }),
        );
    }
    Ok(json!({
        "default_profile": config.default_profile,
        "logging": {
            "level": logging.level,
            "max_files": logging.max_files,
            "directory": logging.directory,
        },
        "dirs": directories(&config.global_directories()?),
        "settings": tunables_json(config.global_tunables(), config.global_cache_policy()),
        "profiles": profiles,
    }))
}

fn directories(dirs: &DirectoryValues) -> Value {
    json!({ "cache": dirs.cache, "data": dirs.data, "downloads": dirs.downloads })
}

fn tunables_json(settings: TunableValues, cache_policy: Value) -> Value {
    let users: Map<_, _> = settings
        .users
        .into_iter()
        .map(|(id, value)| (id.to_string(), json!({ "name": value.name })))
        .collect();
    let rooms: Map<_, _> = settings
        .rooms
        .rooms
        .into_iter()
        .map(|(id, value)| (id.to_string(), json!({ "name": value.name })))
        .chain(
            settings
                .rooms
                .aliases
                .into_iter()
                .map(|(id, value)| (id.to_string(), json!({ "name": value.name }))),
        )
        .chain(
            settings
                .rooms
                .dms
                .into_iter()
                .map(|(id, value)| (id.to_string(), json!({ "name": value.name }))),
        )
        .collect();
    let proxy_url = match settings.proxy.url {
        ProxyUrl::System => Value::Null,
        ProxyUrl::Disabled => json!(""),
        ProxyUrl::Endpoint(url) => {
            let mut redacted = url.clone();
            if !matches!(redacted.path(), "" | "/") {
                redacted.set_path("/redacted");
            }
            json!(redact_url(&redacted))
        },
    };
    let headers: Map<_, _> = settings
        .proxy
        .headers
        .keys()
        .map(|name| (name.to_string(), json!("[redacted]")))
        .collect();
    json!({
        "default_markup": match settings.default_markup {
            MarkupFormat::Html => "html", MarkupFormat::Markdown => "markdown", MarkupFormat::Plaintext => "plaintext",
        },
        "proxy": { "url": proxy_url, "auth": settings.proxy.auth.map(|_| "[redacted]"), "headers": headers },
        "read_receipt_send": settings.read_receipt_send,
        "read_receipt_display": settings.read_receipt_display,
        "request_timeout": settings.request_timeout,
        "state_event_display": settings.state_event_display,
        "sync_retry_delay_ms": settings.sync_retry_delay_ms,
        "typing_notice_send": settings.typing_notice_send,
        "typing_notice_display": settings.typing_notice_display,
        "users": users,
        "rooms": rooms,
        "username_display": match settings.username_display {
            UserDisplayStyle::Username => "username", UserDisplayStyle::LocalPart => "localpart", UserDisplayStyle::DisplayName => "displayname",
        },
        "default_room": settings.default_room,
        "notifications": {
            "enabled": settings.notifications.enabled,
            "via": notify_via(settings.notifications.via),
            "show_message": settings.notifications.show_message,
            "sound_hint": settings.notifications.sound_hint,
        },
        "ssl_verify": settings.ssl_verify,
        "navigation": { "scroll_lines": settings.navigation.scroll_lines },
        "cache_policy": cache_policy,
        "security": { "provider": settings.security.provider },
        "history": {
            "window_events": settings.history.window_events,
            "cached_rooms": settings.history.cached_rooms,
        },
    })
}

fn notify_via(via: NotifyVia) -> String {
    let mut destinations = Vec::new();
    if via.bell {
        destinations.push("bell");
    }
    #[cfg(feature = "desktop")]
    if via.desktop {
        destinations.push("desktop");
    }
    destinations.join("|")
}

fn redact_url(url: &Url) -> String {
    let mut value = url.clone();
    if !value.username().is_empty() || value.password().is_some() {
        let _ = value.set_username("redacted");
        let _ = value.set_password(None);
    }
    if value.query().is_some() {
        value.set_query(Some("redacted"));
    }
    if value.fragment().is_some() {
        value.set_fragment(Some("redacted"));
    }
    value.to_string()
}

fn effective_origins(
    effective: &Value,
    loaded: &LoadedConfig,
    inspection_profile: Option<&str>,
) -> BTreeMap<String, String> {
    if let Some(evaluated) = &loaded.lua {
        return lua_origins(effective, evaluated, inspection_profile);
    }
    fn walk(value: &Value, path: Vec<String>, output: &mut Vec<Vec<String>>) {
        match value {
            Value::Object(fields) if !fields.is_empty() => {
                for (name, value) in fields {
                    let mut path = path.clone();
                    path.push(name.clone());
                    walk(value, path, output);
                }
            },
            _ => output.push(path),
        }
    }
    let mut leaves = Vec::new();
    walk(effective, Vec::new(), &mut leaves);
    let mut origins: BTreeMap<String, String> = leaves
        .into_iter()
        .filter(|path| {
            path.first().is_none_or(|name| name != "keyboard") ||
                path.get(1).is_some_and(|name| name == "version")
        })
        .map(|path| {
            let name = path.join(".");
            // Replacement-root markers cover explicit empty tables and values
            // reset to defaults. Resolve them before considering global fallback.
            let origin = |path: &[String]| {
                (1..=path.len())
                    .rev()
                    .find_map(|length| loaded.origins.get(&path[..length].join(".")))
            };
            let direct = origin(&path);
            let inherited = if path.len() >= 4 &&
                path[0] == "profiles" &&
                matches!(path[2].as_str(), "settings" | "dirs")
            {
                origin(&path[2..])
            } else {
                None
            };
            let source = direct
                .or(inherited)
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|| "<default>".into());
            (name, source)
        })
        .collect();
    if let Some(rules) = effective["keyboard"]["rules"].as_array() {
        for (index, rule) in rules.iter().enumerate() {
            if let Some(source) = rule["source"].as_str() {
                origins.insert(format!("keyboard.rules[{index}]"), source.to_owned());
            }
        }
    }
    origins
}

fn lua_origins(
    effective: &Value,
    evaluated: &crate::lua_config::Evaluated,
    selected: Option<&str>,
) -> BTreeMap<String, String> {
    fn lookup(map: &BTreeMap<String, String>, path: &[String]) -> Option<String> {
        (1..=path.len())
            .rev()
            .find_map(|length| map.get(&path[..length].join(".")).cloned())
    }
    fn walk(value: &Value, path: Vec<String>, output: &mut Vec<Vec<String>>) {
        match value {
            Value::Object(fields) if !fields.is_empty() => {
                for (name, value) in fields {
                    let mut path = path.clone();
                    path.push(name.clone());
                    walk(value, path, output);
                }
            },
            _ => output.push(path),
        }
    }
    fn keyboard(value: &Value, prefix: &str, output: &mut BTreeMap<String, String>) {
        output.insert(format!("{prefix}.version"), "<derived keyboard schema>".into());
        if let Some(rules) = value["rules"].as_array() {
            for (index, rule) in rules.iter().enumerate() {
                if let Some(source) = rule["source"].as_str() {
                    output.insert(format!("{prefix}.rules[{index}]"), source.into());
                }
            }
        }
    }
    let mut leaves = Vec::new();
    walk(effective, Vec::new(), &mut leaves);
    let active = selected.and_then(|id| evaluated.profiles.get(id));
    let mut output = BTreeMap::new();
    for path in leaves {
        if path.iter().any(|part| part == "keyboard") {
            continue;
        }
        let name = path.join(".");
        let origin = if path.first().is_some_and(|part| part == "profiles") && path.len() >= 3 {
            let profile = evaluated.profiles.get(&path[1]);
            profile
                .and_then(|profile| lookup(&profile.origins, &path[2..]))
                .or_else(|| lookup(&evaluated.origins, &path[2..]))
        } else {
            active
                .and_then(|profile| lookup(&profile.origins, &path))
                .or_else(|| lookup(&evaluated.origins, &path))
        };
        let origin = origin.unwrap_or_else(|| {
            match name.as_str() {
                "account_storage" => "<application registry policy>".into(),
                "custom_actions" => "<registered Lua action metadata>".into(),
                "inspection_profile" => {
                    "<profile chosen for read-only inspection; registry not opened>".into()
                },
                "profiles.default.label" => "<built-in preference profile>".into(),
                _ => "<default>".into(),
            }
        });
        output.insert(name, origin);
    }
    keyboard(&effective["keyboard"], "keyboard", &mut output);
    if let Some(profiles) = effective["profiles"].as_object() {
        for (id, profile) in profiles {
            keyboard(&profile["keyboard"], &format!("profiles.{id}.keyboard"), &mut output);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    fn inspect(directory: &std::path::Path, command: ConfigCommand) -> Result<String, String> {
        let cli = Ode::try_parse_from(["ode", "-C", directory.to_str().unwrap()]).unwrap();
        run(&cli, &command)
    }

    #[test]
    fn discovery_does_not_load_even_an_invalid_configuration_or_create_application_data() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.lua");
        let source = "error('private-discovery-canary', 0)";
        std::fs::write(&path, source).unwrap();
        let cli = Ode::try_parse_from(["ode", "--config", path.to_str().unwrap()]).unwrap();
        for command in [
            ConfigCommand::Schema,
            ConfigCommand::Actions,
            ConfigCommand::LuaTypes { module: "ode".into() },
            ConfigCommand::LuaTypes { module: "ode.keys".into() },
            ConfigCommand::LuaTypes { module: "ode.environment".into() },
        ] {
            let output = run(&cli, &command).unwrap();
            assert!(!output.contains("private-discovery-canary"));
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn inspection_is_read_only_and_resolves_profile_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let source = r#"
default_profile = "work"
[dirs]
cache = "cache"
data = "data"
downloads = "downloads"
[logging]
directory = "logs"
[settings.notifications]
enabled = true
via = "bell"
[settings.history]
window_events = 1200
cached_rooms = 5
[profiles.work]
user_id = "@alice:example.org"
[profiles.work.settings.notifications]
show_message = false
[profiles.work.settings.history]
cached_rooms = 3
"#;
        std::fs::write(directory.path().join("config.toml"), source).unwrap();
        let output = inspect(directory.path(), ConfigCommand::Show { sources: true }).unwrap();
        let output: Value = serde_json::from_str(&output).unwrap();
        let profile = &output["config"]["profiles"]["work"];
        assert_eq!(profile["settings"]["notifications"]["enabled"], true);
        assert_eq!(profile["settings"]["notifications"]["show_message"], false);
        assert_eq!(profile["settings"]["request_timeout"], 120);
        assert_eq!(output["config"]["settings"]["history"]["window_events"], 1200);
        assert_eq!(output["config"]["settings"]["history"]["cached_rooms"], 5);
        assert_eq!(profile["settings"]["history"]["window_events"], 1200);
        assert_eq!(profile["settings"]["history"]["cached_rooms"], 3);
        assert_eq!(
            output["origins"]["profiles.work.settings.history.window_events"],
            directory.path().join("config.toml").to_str().unwrap()
        );
        assert_eq!(
            output["origins"]["profiles.work.settings.history.cached_rooms"],
            directory.path().join("config.toml").to_str().unwrap()
        );
        assert_eq!(output["origins"]["profiles.work.settings.request_timeout"], "<default>");
        assert_eq!(
            output["origins"]["profiles.work.settings.notifications.enabled"],
            directory.path().join("config.toml").to_str().unwrap()
        );
        assert_eq!(std::fs::read_to_string(directory.path().join("config.toml")).unwrap(), source);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        assert!(inspect(directory.path(), ConfigCommand::Check).unwrap().contains("valid"));
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn keyboard_check_and_show_are_read_only_before_any_account_exists() {
        let directory = tempfile::tempdir().unwrap();
        let source = "[keyboard]\nversion=1\n[[keyboard.bind]]\ncontext='composer'\nkeys=['ctrl+enter']\naction='composer.send'\n";
        let path = directory.path().join("config.toml");
        std::fs::write(&path, source).unwrap();
        assert_eq!(
            inspect(directory.path(), ConfigCommand::Check).unwrap(),
            "Configuration is valid.\n"
        );
        let loaded = ConfigLocation::from_bases(Some(directory.path().to_owned()), None, None)
            .unwrap()
            .load()
            .unwrap();
        for sources in [false, true] {
            let output: Value = serde_json::from_str(
                &inspect(directory.path(), ConfigCommand::Show { sources }).unwrap(),
            )
            .unwrap();
            let effective = if sources { &output["config"] } else { &output };
            assert_eq!(effective["keyboard"], loaded.keyboard.inspection());
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn keyboard_sources_name_each_file_and_source_local_declaration() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("config.toml");
        let included = directory.path().join("keyboard.json");
        std::fs::write(
            &root,
            "include=['keyboard.json']\n[keyboard]\n[[keyboard.bind]]\ncontext='composer'\nkeys=['ctrl+enter']\naction='composer.send'\n",
        )
        .unwrap();
        std::fs::write(
            &included,
            r#"{"keyboard":{"block":[{"context":"composer","keys":["alt+enter"]}]}}"#,
        )
        .unwrap();
        let output: Value = serde_json::from_str(
            &inspect(directory.path(), ConfigCommand::Show { sources: true }).unwrap(),
        )
        .unwrap();
        let rules = output["config"]["keyboard"]["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0]["source"], format!("{}: keyboard.bind[0]", root.display()));
        assert_eq!(rules[1]["source"], format!("{}: keyboard.block[0]", included.display()));
        assert_eq!(output["origins"]["keyboard.rules[0]"], rules[0]["source"]);
        assert_eq!(output["origins"]["keyboard.rules[1]"], rules[1]["source"]);
        assert!(output["origins"].get("keyboard.rules").is_none());
    }

    #[test]
    fn proxy_and_url_secrets_are_redacted_including_sources_output() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("config.toml"),
            r#"
[settings.proxy]
url = "https://proxy-user:proxy-password@proxy.example.org/proxy-path-secret?token=proxy-query#proxy-fragment"
auth = "Bearer proxy-auth-secret"
[settings.proxy.headers]
X-Secret = "custom-header-secret"
[profiles.work]
user_id = "@alice:example.org"
url = "https://matrix.example.org/"
"#,
        )
        .unwrap();
        for sources in [false, true] {
            let output = inspect(directory.path(), ConfigCommand::Show { sources }).unwrap();
            for secret in [
                "proxy-user",
                "proxy-password",
                "proxy-path-secret",
                "proxy-query",
                "proxy-fragment",
                "proxy-auth-secret",
                "custom-header-secret",
            ] {
                assert!(!output.contains(secret), "leaked {secret}");
            }
            assert!(output.contains("[redacted]"));
        }
    }

    #[test]
    fn origins_follow_empty_replacements_and_case_insensitive_headers() {
        let directory = tempfile::tempdir().unwrap();
        let globals = directory.path().join("global.toml");
        let root = directory.path().join("config.toml");
        std::fs::write(
            &globals,
            r#"
[settings.proxy]
url = "https://proxy.example.org/"
auth = "Bearer private-proxy-auth"
[settings.proxy.headers]
X-Secret = "private-header-value"
[settings.security]
provider = "passphrase"
[settings.users."@alice:example.org"]
name = "Alice global"
[settings.users."@bob:example.org"]
name = "Bob global"
[settings.rooms."!room:example.org"]
name = "Room global"
[settings.rooms."!other:example.org"]
name = "Other global"
[settings.notifications]
enabled = true
"#,
        )
        .unwrap();
        std::fs::write(
            &root,
            r#"
include = ["global.toml"]
[profiles.work]
user_id = "@alice:example.org"
[profiles.work.settings]
proxy = {}
security = {}
users = { "@alice:example.org" = {} }
rooms = { "!room:example.org" = {} }
[profiles.reader]
user_id = "@reader:example.org"
"#,
        )
        .unwrap();
        let output = inspect(directory.path(), ConfigCommand::Show { sources: true }).unwrap();
        let output: Value = serde_json::from_str(&output).unwrap();
        let settings = &output["config"]["profiles"]["work"]["settings"];
        assert_eq!(settings["security"]["provider"], "keyring");
        assert!(settings["proxy"]["url"].is_null());
        assert!(settings["proxy"]["auth"].is_null());
        assert!(settings["users"]["@alice:example.org"]["name"].is_null());
        assert!(settings["rooms"]["!room:example.org"]["name"].is_null());
        for field in [
            "profiles.work.settings.proxy.url",
            "profiles.work.settings.proxy.auth",
            "profiles.work.settings.proxy.headers",
            "profiles.work.settings.security.provider",
            "profiles.work.settings.users.@alice:example.org.name",
            "profiles.work.settings.rooms.!room:example.org.name",
        ] {
            assert_eq!(output["origins"][field], root.to_str().unwrap(), "{field}");
        }
        for field in [
            "profiles.work.settings.users.@bob:example.org.name",
            "profiles.work.settings.rooms.!other:example.org.name",
            "profiles.work.settings.notifications.enabled",
            "settings.proxy.headers.x-secret",
            "profiles.reader.settings.proxy.headers.x-secret",
        ] {
            assert_eq!(output["origins"][field], globals.to_str().unwrap(), "{field}");
        }
    }

    #[test]
    fn invalid_secret_bearing_profile_urls_are_rejected_without_echoing_values() {
        let directory = tempfile::tempdir().unwrap();
        for url in [
            "https://private-user:private-password@matrix.example.org/",
            "https://matrix.example.org/?token=private-query#private-fragment",
        ] {
            let source =
                format!("[profiles.work]\nuser_id = '@alice:example.org'\nurl = '{url}'\n");
            std::fs::write(directory.path().join("config.toml"), source).unwrap();
            let error = inspect(directory.path(), ConfigCommand::Check).unwrap_err();
            for secret in [
                "private-user",
                "private-password",
                "private-query",
                "private-fragment",
            ] {
                assert!(!error.contains(secret), "invalid config error leaked {secret}");
            }
        }
    }

    #[test]
    fn inspection_without_profiles_shows_effective_defaults_and_paths() {
        let directory = tempfile::tempdir().unwrap();
        let output = inspect(directory.path(), ConfigCommand::Show { sources: false }).unwrap();
        let output: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(output["settings"]["sync_retry_delay_ms"], 250);
        assert_eq!(output["logging"]["level"], "off");
        assert_eq!(output["logging"]["max_files"], 7);
        let paths = inspect(directory.path(), ConfigCommand::Path).unwrap();
        assert!(paths.contains("config.toml"));
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    #[test]
    fn invalid_configuration_fails_all_inspection_commands() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("config.toml"), "typo = true\n").unwrap();
        for command in [
            ConfigCommand::Path,
            ConfigCommand::Check,
            ConfigCommand::Show { sources: true },
        ] {
            assert!(inspect(directory.path(), command).is_err());
        }
        std::fs::write(directory.path().join("config.toml"), "default_profile = 'missing'\n")
            .unwrap();
        assert!(
            inspect(directory.path(), ConfigCommand::Check)
                .unwrap_err()
                .contains("unknown profile")
        );
    }

    #[test]
    fn lua_origins_distinguish_explicit_values_inheritance_and_builtins() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.lua");
        std::fs::write(
            &path,
            r#"
return {
  default_profile = 'c',
  storage = { data_directory = 'data', cache_directory = 'cache' },
  network = { request_timeout = 42, proxy = {} },
  profile_defaults = { notifications = { enabled = false, via = 'bell' } },
  profiles = { c = { notifications = { show_message = false } } },
}
"#,
        )
        .unwrap();
        let original = std::fs::read(&path).unwrap();
        let output: Value = serde_json::from_str(
            &inspect(directory.path(), ConfigCommand::Show { sources: true }).unwrap(),
        )
        .unwrap();
        let origins = &output["origins"];
        for (field, scope) in [
            ("settings.request_timeout", "network.request_timeout"),
            ("profiles.c.settings.request_timeout", "network.request_timeout"),
            ("profiles.c.settings.notifications.enabled", "profile_defaults.notifications.enabled"),
            (
                "profiles.c.settings.notifications.show_message",
                "profiles.c.notifications.show_message",
            ),
            (
                "profiles.default.settings.notifications.enabled",
                "profile_defaults.notifications.enabled",
            ),
            ("settings.proxy.auth", "network.proxy"),
            ("dirs.data", "storage.data_directory"),
        ] {
            let value = origins[field].as_str().unwrap();
            assert!(
                value.contains(path.file_name().unwrap().to_str().unwrap()),
                "{field}: {value}"
            );
            assert!(value.contains(scope), "{field}: {value}");
            assert!(value.contains("assignment module/line unavailable"), "{field}: {value}");
        }
        assert_eq!(origins["profiles.c.settings.typing_notice_send"], "<default>");
        assert_eq!(output["config"]["inspection_profile"], "c");
        assert!(
            output["provenance"]["scalar_granularity"]
                .as_str()
                .unwrap()
                .contains("computed/copied")
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        assert!(!directory.path().join("data").exists());
        assert!(!directory.path().join("cache").exists());
    }

    #[test]
    fn lua_binding_sources_keep_module_helper_locations_for_every_profile() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("shared.lua"),
            r#"
local keys = require('ode.keys')
return keys.map {message = {['alt+y'] = keys.action('message.copy')}}
"#,
        )
        .unwrap();
        std::fs::write(
            directory.path().join("config.lua"),
            r#"
return {
  profile_defaults = { keys = require('shared') },
  profiles = { c = {} },
}
"#,
        )
        .unwrap();
        let output: Value = serde_json::from_str(
            &inspect(directory.path(), ConfigCommand::Show { sources: true }).unwrap(),
        )
        .unwrap();
        for path in [
            "keyboard.rules[0]",
            "profiles.default.keyboard.rules[0]",
            "profiles.c.keyboard.rules[0]",
        ] {
            let origin = output["origins"][path].as_str().unwrap();
            assert!(origin.contains("shared.lua:"), "{path}: {origin}");
            assert!(!origin.contains("<default>"));
        }
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
    }

    #[test]
    fn lua_path_reports_selected_entry_target_and_registry_without_creating_directories() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("custom.lua");
        std::fs::write(&path, "return {storage={data_directory='data',cache_directory='cache'}}")
            .unwrap();
        let cli = Ode::try_parse_from(["ode", "--config", path.to_str().unwrap()]).unwrap();
        let output: Value =
            serde_json::from_str(&run(&cli, &ConfigCommand::Path).unwrap()).unwrap();
        let selected = path.canonicalize().unwrap();
        assert_eq!(output["format"], "lua");
        assert_eq!(output["selected_entry"], selected.to_str().unwrap());
        assert_eq!(output["write_path"], selected.to_str().unwrap());
        assert_eq!(output["paths"], json!([path]));
        assert_eq!(
            output["registry_path"],
            directory
                .path()
                .canonicalize()
                .unwrap()
                .join("data/application.sqlite3")
                .to_str()
                .unwrap()
        );
        assert!(output.get("state_path").is_none());
        assert!(
            output["legacy_migration"]["account_state_path"]
                .as_str()
                .unwrap()
                .ends_with("account-state.json")
        );
        run(&cli, &ConfigCommand::Check).unwrap();
        assert!(!directory.path().join("data").exists());
        assert!(!directory.path().join("cache").exists());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn missing_config_path_uses_lua_target_and_labels_legacy_paths_explicitly() {
        let directory = tempfile::tempdir().unwrap();
        let output: Value =
            serde_json::from_str(&inspect(directory.path(), ConfigCommand::Path).unwrap()).unwrap();
        assert_eq!(output["format"], "lua");
        assert!(output["selected_entry"].is_null());
        assert_eq!(output["write_path"], directory.path().join("config.lua").to_str().unwrap());
        assert_eq!(output["paths"], json!([directory.path().join("config.lua")]));
        assert_eq!(
            output["legacy_migration"]["paths"],
            json!([directory.path().join("config.toml")])
        );
        assert!(output["registry_path"].as_str().unwrap().ends_with("application.sqlite3"));
        assert!(inspect(directory.path(), ConfigCommand::Check).unwrap().contains("valid"));
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    }
}

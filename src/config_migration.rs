//! Explicit, restartable import. Reading/checking configuration never calls this writer.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::account_registry::{AccountRegistry, StoredAccount};
use crate::config::{
    ApplicationSettings,
    ConfigLocation,
    ProxyUrl,
    ProxyValues,
    validate_profile_name,
};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyState {
    #[serde(default)]
    last_used: Option<String>,
    #[serde(default)]
    removed_profiles: BTreeSet<String>,
}

/// Lua source generation uses quoted strings, never interpolation as executable code.
fn lua(value: &Value) -> String {
    match value {
        Value::Null => "nil".into(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => {
            let mut output = String::from("\"");
            for ch in value.chars() {
                match ch {
                    '\\' => output.push_str("\\\\"),
                    '"' => output.push_str("\\\""),
                    ch if ch.is_control() => {
                        let mut encoded = [0_u8; 4];
                        for byte in ch.encode_utf8(&mut encoded).as_bytes() {
                            output.push_str(&format!("\\{byte:03}"));
                        }
                    },
                    ch => output.push(ch),
                }
            }
            output.push('"');
            output
        },
        Value::Array(values) => {
            format!("{{ {} }}", values.iter().map(lua).collect::<Vec<_>>().join(", "))
        },
        Value::Object(values) => {
            format!(
                "{{ {} }}",
                values
                    .iter()
                    .filter(|(_, value)| !value.is_null())
                    .map(|(key, value)| format!("[{}] = {}", lua(&json!(key)), lua(value)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        },
    }
}

fn preferences(settings: &Value) -> Value {
    let mut notifications = settings["notifications"].clone();
    notifications["name_format"] = settings["username_display"].clone();
    json!({
        "messaging": {
            "default_markup":settings["default_markup"],
            "typing_notices":{"send":settings["typing_notice_send"],"display":settings["typing_notice_display"]},
            "read_receipts":{"send":settings["read_receipt_send"],"display":settings["read_receipt_display"]},
        },
        "notifications":notifications,
        "navigation":settings["navigation"],
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MigrationStep {
    BeforeCommit,
    AfterCommit,
}

fn read_state(location: &ConfigLocation) -> Result<LegacyState, String> {
    let state: LegacyState = match fs::read(location.state_path()) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "Invalid legacy account state.")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => LegacyState::default(),
        Err(_) => return Err("Could not read legacy account state.".into()),
    };
    if state
        .last_used
        .iter()
        .chain(state.removed_profiles.iter())
        .any(|name| !validate_profile_name(name))
    {
        return Err("Legacy account state contains an invalid account name.".into());
    }
    Ok(state)
}

fn source_identity(sources: &[std::path::PathBuf], state: &LegacyState) -> Result<String, String> {
    let mut digest = Sha256::new();
    for path in sources {
        let bytes = fs::read(path).map_err(|_| "Could not read migration source.")?;
        let path = path.to_string_lossy();
        digest.update((path.len() as u64).to_le_bytes());
        digest.update(path.as_bytes());
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }
    digest.update(
        serde_json::to_vec(&json!({"last_used":state.last_used,"removed":state.removed_profiles}))
            .map_err(|_| "Could not identify legacy account state.")?,
    );
    Ok(format!("{:x}", digest.finalize()))
}

fn proxy_value(proxy: &ProxyValues) -> Result<Value, String> {
    let mut value = serde_json::Map::new();
    match &proxy.url {
        ProxyUrl::System => {},
        ProxyUrl::Disabled => {
            value.insert("url".into(), json!(""));
        },
        ProxyUrl::Endpoint(url) => {
            value.insert("url".into(), json!(url.as_str()));
        },
    }
    if let Some(auth) = &proxy.auth {
        let auth = std::str::from_utf8(auth.as_bytes())
            .map_err(|_| "Legacy proxy authorization cannot be encoded in Lua.")?;
        value.insert("auth".into(), json!(auth));
    }
    if !proxy.headers.is_empty() {
        let headers =
            http_serde::header_map::serialize(&proxy.headers, serde_json::value::Serializer)
                .map_err(|_| "Legacy proxy headers cannot be encoded in Lua.")?;
        value.insert("headers".into(), headers);
    }
    Ok(if value.is_empty() {
        Value::Null
    } else {
        Value::Object(value)
    })
}

pub(crate) fn run(location: &ConfigLocation, apply: bool) -> Result<String, String> {
    run_with_hook(location, apply, &mut |_| Ok(()))
}

fn run_with_hook(
    location: &ConfigLocation,
    apply: bool,
    hook: &mut impl FnMut(MigrationStep) -> Result<(), String>,
) -> Result<String, String> {
    let loaded = location.load_legacy()?;
    if loaded.sources.is_empty() {
        return Err("No legacy TOML/JSON configuration was found.".into());
    }
    let state = read_state(location)?;
    let migration_id = source_identity(&loaded.sources, &state)?;
    // Reload between matching source fingerprints, so a concurrently edited document
    // cannot silently combine one set of parsed values with another source identity.
    let loaded = location.load_legacy()?;
    let state = read_state(location)?;
    if source_identity(&loaded.sources, &state)? != migration_id {
        return Err("Legacy configuration changed while preparing migration; retry without changing the source files.".into());
    }
    let effective = crate::config_inspect::effective_config(&loaded.config)?;
    let global = &effective["settings"];
    let mut base = preferences(global);
    let mut key_code = "keys.compose()".to_owned();
    if !loaded.keyboard_layers.is_empty() {
        let parts = loaded
            .keyboard_layers
            .iter()
            .map(|layer| {
                serde_json::to_value(&layer.document)
                    .map(|value| {
                        format!(
                            "-- Legacy keymap source: {}\nkeys.records({})",
                            lua(&json!(layer.source)),
                            lua(&value)
                        )
                    })
                    .map_err(|_| "Could not encode legacy keyboard declarations.")
            })
            .collect::<Result<Vec<_>, _>>()?;
        key_code = format!("keys.compose({})", parts.join(", "));
    }
    // Keep generated values separate from the expression holding immutable key layers.
    base.as_object_mut().unwrap().remove("keys");
    let mut local_state: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut global_state = BTreeMap::new();
    for key in ["users", "rooms"] {
        global_state.insert(
            key.into(),
            serde_json::to_string(&global[key])
                .map_err(|_| "Could not encode legacy naming overrides.")?,
        );
    }
    if let Some(room) = global["default_room"].as_str() {
        global_state.insert("last_room".into(), room.into());
    }
    local_state.insert("global".into(), global_state);
    let mut accounts = Vec::new();
    let mut profile_lines = Vec::new();
    let mut notices = Vec::new();
    let raw = loaded.config.global_tunables();
    let mut policy_conflicts: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (name, profile) in &loaded.config.profiles {
        let removed = state.removed_profiles.contains(name);
        let settings = ApplicationSettings::from_config(loaded.config.clone(), name)
            .map_err(|_| "Could not resolve legacy account settings.")?;
        let mut stored = StoredAccount::from_settings(name, &settings);
        stored.removed = removed;
        accounts.push(stored);
        if removed {
            continue;
        }
        let values = &effective["profiles"][name]["settings"];
        let mut local = BTreeMap::new();
        for key in ["users", "rooms"] {
            let delta = values[key]
                .as_object()
                .map(|values| {
                    values
                        .iter()
                        .filter(|(name, value)| global[key].get(*name) != Some(*value))
                        .map(|(name, value)| (name.clone(), value.clone()))
                        .collect::<serde_json::Map<_, _>>()
                })
                .unwrap_or_default();
            local.insert(
                key.into(),
                serde_json::to_string(&delta)
                    .map_err(|_| "Could not encode account naming overrides.")?,
            );
        }
        if let Some(room) = values["default_room"].as_str() {
            local.insert("last_room".into(), room.into());
        }
        local_state.insert(format!("account:{name}"), local);
        let prefs = preferences(values);
        if prefs != base {
            let id = format!("imported-{name}");
            profile_lines.push(format!(
                "[{}] = imported_profile({}, {})",
                lua(&json!(id)),
                lua(&json!(format!("Imported {name}"))),
                lua(&prefs)
            ));
            notices.push("Account-specific preferences were preserved as selectable imported preference profiles; account switching will not select them automatically.");
        }
        if profile.settings.is_some() {
            for field in [
                "proxy",
                "request_timeout",
                "sync_retry_delay_ms",
                "ssl_verify",
                "cache_policy",
                "history",
                "security",
                "state_event_display",
            ] {
                let differs = if field == "proxy" {
                    settings.tunables.proxy.url != raw.proxy.url ||
                        settings.tunables.proxy.auth != raw.proxy.auth ||
                        settings.tunables.proxy.headers != raw.proxy.headers
                } else {
                    values[field] != global[field]
                };
                if differs {
                    policy_conflicts.entry(name.clone()).or_default().push(field);
                }
            }
        }
    }
    let unsupported = !policy_conflicts.is_empty();
    if unsupported {
        notices.push("Account-specific process policy differs. Resolve the reported field names before applying; original files and stores are unchanged.");
    }
    let proxy = proxy_value(&raw.proxy)?;
    let root = json!({
        "storage":{"data_directory":effective["dirs"]["data"],"cache_directory":effective["dirs"]["cache"],"downloads_directory":effective["dirs"]["downloads"],"new_vault_provider":global["security"]["provider"]},
        "network":{"request_timeout":global["request_timeout"],"sync_retry_delay_ms":global["sync_retry_delay_ms"],"verify_tls":global["ssl_verify"],"proxy":proxy},
        "events":{"show_state_events":global["state_event_display"]},
        "logging":effective["logging"],
        "cache":global["cache_policy"],"history":global["history"],
    });
    let mut source = String::from(
        "-- Imported explicitly by ode; original TOML/JSON files are retained.\nlocal keys = require('ode.keys')\n",
    );
    source.push_str(&format!("local shared = {key_code}\nlocal root = {}\n", lua(&root)));
    source.push_str(&format!(
        "root.profile_defaults = {}\nroot.profile_defaults.keys = shared\n",
        lua(&base)
    ));
    source.push_str(
        "local function imported_profile(label, prefs) prefs.label = label; return prefs end\n",
    );
    source.push_str(&format!("root.profiles = {{ {} }}\nreturn root\n", profile_lines.join(",\n")));
    let target = location.lua_write_path();
    crate::lua_config::evaluate_source(&target, &source)?;
    let registry = location.registry_path(&loaded.config)?;
    let report = json!({"source_files":loaded.sources,"output":target,"registry":registry,"accounts":accounts.iter().filter(|account|!account.removed).count(),"reserved_removed_accounts":accounts.iter().filter(|account|account.removed).count(),"imported_preference_profiles":profile_lines.len(),"notices":notices,"policy_conflicts":policy_conflicts,"keyboard_sources":loaded.keyboard_layers.iter().map(|layer|layer.source.as_str()).collect::<Vec<_>>(),"can_apply":!unsupported,"applied":apply && !unsupported});
    if !apply {
        return serde_json::to_string_pretty(&report)
            .map(|value| value + "\n")
            .map_err(|_| "Could not format migration report.".into());
    }
    if unsupported {
        return Err("Migration needs a decision about conflicting account-specific process policy; run config migrate to inspect the report.".into());
    }
    let parent = target.parent().ok_or("Migration output has no parent.")?;
    let mut directory = fs::DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        directory.mode(0o700);
    }
    directory
        .create(parent)
        .map_err(|_| "Could not prepare migration directory.")?;
    let lock_path = parent.join(".ode-lua-migration.lock");
    let mut lock_options = fs::OpenOptions::new();
    lock_options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        lock_options.mode(0o600);
    }
    let lock = lock_options
        .open(lock_path)
        .map_err(|_| "Could not open migration lock.")?;
    lock.lock().map_err(|_| "Could not lock migration.")?;
    if target.exists() &&
        fs::read_to_string(&target).map_err(|_| "Could not read existing Lua configuration.")? !=
            source
    {
        return Err(
            "Lua configuration already exists with different content; it was not overwritten."
                .into(),
        );
    }
    let mut staged = tempfile::Builder::new()
        .prefix(".ode-lua-import-")
        .suffix(".lua")
        .tempfile_in(parent)
        .map_err(|_| "Could not stage Lua configuration.")?;
    staged
        .write_all(source.as_bytes())
        .and_then(|_| staged.as_file().sync_all())
        .map_err(|_| "Could not write staged Lua configuration.")?;
    crate::lua_config::load(staged.path())?;
    let available =
        |name: &&str| accounts.iter().any(|account| !account.removed && account.name == *name);
    let last_used = state
        .last_used
        .as_deref()
        .filter(available)
        .or_else(|| loaded.config.default_profile.as_deref().filter(available));
    hook(MigrationStep::BeforeCommit)?;
    let current = location.load_legacy()?;
    if current.sources != loaded.sources ||
        source_identity(&current.sources, &read_state(location)?)? != migration_id
    {
        return Err("Legacy configuration changed before import; nothing was imported. Retry with unchanged source files.".into());
    }
    AccountRegistry::open(&registry)?.import_with_state(
        &accounts,
        last_used,
        &state.removed_profiles,
        &local_state,
        &migration_id,
    )?;
    hook(MigrationStep::AfterCommit).map_err(|_| "Accounts imported; Lua publication was interrupted. Retry the same migration to finish safely.".to_owned())?;
    if !target.exists() {
        staged.persist_noclobber(&target).map_err(|_|"Accounts imported; Lua publication failed. Retry the same migration to finish safely.")?;
    }
    #[cfg(unix)]
    {
        fs::File::open(parent).and_then(|directory|directory.sync_all())
            .map_err(|_| "Accounts imported and Lua published, but directory synchronization failed. Retry the same migration to verify completion.".to_owned())?;
    }
    serde_json::to_string_pretty(&report)
        .map(|value| value + "\n")
        .map_err(|_| "Could not format migration report.".into())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    struct Fixture {
        root: tempfile::TempDir,
    }

    impl Fixture {
        fn new(extra: &str) -> Self {
            let root = tempfile::tempdir().unwrap();
            fs::create_dir(root.path().join("config")).unwrap();
            let source = format!(
                "{extra}\n[dirs]\ndata={:?}\ncache={:?}\ndownloads={:?}\n",
                root.path().join("data").to_str().unwrap(),
                root.path().join("cache").to_str().unwrap(),
                root.path().join("downloads").to_str().unwrap(),
            );
            fs::write(root.path().join("config/config.toml"), source).unwrap();
            Self { root }
        }

        fn location(&self) -> ConfigLocation {
            ConfigLocation::from_bases(Some(self.root.path().join("config")), None, None).unwrap()
        }

        fn config(&self) -> PathBuf {
            self.root.path().join("config/config.toml")
        }
        fn lua(&self) -> PathBuf {
            self.root.path().join("config/config.lua")
        }
        fn registry(&self) -> PathBuf {
            self.root.path().join("data/application.sqlite3")
        }
        fn state(&self, value: Value) {
            fs::write(
                self.root.path().join("config/account-state.json"),
                serde_json::to_vec(&value).unwrap(),
            )
            .unwrap();
        }
        fn preview(&self) -> Value {
            serde_json::from_str(&run(&self.location(), false).unwrap()).unwrap()
        }
        fn apply(&self) -> Value {
            serde_json::from_str(&run(&self.location(), true).unwrap()).unwrap()
        }
    }

    fn alice() -> &'static str {
        "[profiles.work]\nuser_id='@alice:example.org'\nurl='https://example.org'\n"
    }

    #[test]
    fn string_generation_preserves_unicode_controls_and_cannot_execute_values() {
        let value = "quote\"\\line\n\u{0085}\0\r123; error('private-canary') --";
        let runtime = mlua::Lua::new();
        let decoded: String =
            runtime.load(format!("return {}", lua(&json!(value)))).eval().unwrap();
        assert_eq!(decoded, value);
    }

    #[test]
    fn preview_validates_generated_lua_without_creating_data_or_modifying_sources() {
        let fixture = Fixture::new(alice());
        let source = fs::read(fixture.config()).unwrap();
        let report = fixture.preview();
        assert_eq!(report["accounts"], 1);
        assert_eq!(report["can_apply"], true);
        assert_eq!(report["applied"], false);
        assert!(!fixture.registry().exists());
        assert!(!fixture.lua().exists());
        assert!(!fixture.root.path().join("data").exists());
        assert_eq!(fs::read(fixture.config()).unwrap(), source);
    }

    #[test]
    fn import_preserves_identity_paths_originals_and_idempotent_account_ids() {
        let fixture = Fixture::new(&format!("default_profile='work'\n{}", alice()));
        let source = fs::read(fixture.config()).unwrap();
        assert_eq!(fixture.apply()["applied"], true);
        let before = AccountRegistry::read(&fixture.registry()).unwrap();
        assert_eq!(before.last_used.as_deref(), Some("work"));
        assert_eq!(before.accounts[0].storage_name, "work");
        assert_eq!(before.accounts[0].data_root, fixture.root.path().join("data"));
        assert_eq!(before.accounts[0].cache_root, fixture.root.path().join("cache"));
        assert!(before.accounts[0].id.len() == 32);
        let evaluated = crate::lua_config::load(&fixture.lua()).unwrap();
        assert!(evaluated.default_profile.is_none()); // Legacy default selected an account.
        assert!(evaluated.process.profiles.is_empty());
        fixture.apply();
        assert_eq!(AccountRegistry::read(&fixture.registry()).unwrap(), before);
        assert_eq!(fs::read(fixture.config()).unwrap(), source);
    }

    #[test]
    fn stale_remembered_account_falls_back_to_legacy_default_without_importing_it_as_profile() {
        let fixture = Fixture::new(&format!("default_profile='work'\n{}", alice()));
        fixture.state(json!({"last_used":"missing","removed_profiles":[]}));
        fixture.apply();
        assert_eq!(
            AccountRegistry::read(&fixture.registry()).unwrap().last_used.as_deref(),
            Some("work")
        );
    }

    #[test]
    fn removed_accounts_remain_reserved_and_cannot_become_last_used() {
        let fixture = Fixture::new(&format!(
            "default_profile='work'\n{}\n[profiles.personal]\nuser_id='@bob:example.org'",
            alice()
        ));
        fixture.state(json!({"last_used":"work","removed_profiles":["work"]}));
        let report = fixture.apply();
        assert_eq!(report["accounts"], 1);
        assert_eq!(report["reserved_removed_accounts"], 1);
        let snapshot = AccountRegistry::read(&fixture.registry()).unwrap();
        assert!(
            snapshot
                .accounts
                .iter()
                .find(|account| account.name == "work")
                .unwrap()
                .removed
        );
        assert!(snapshot.last_used.is_none());
    }

    #[test]
    fn global_names_and_initial_room_survive_import_without_any_accounts() {
        let fixture = Fixture::new(
            "[settings]\ndefault_room='#team:example.org'\n[settings.users]\n'@alex:example.org'.name='Alex'\n[settings.rooms]\n'#team:example.org'.name='Team'",
        );
        fixture.apply();
        let snapshot = AccountRegistry::read(&fixture.registry()).unwrap();
        assert_eq!(snapshot.local_state["global"]["last_room"], "#team:example.org");
        let users: Value = serde_json::from_str(&snapshot.local_state["global"]["users"]).unwrap();
        assert_eq!(users["@alex:example.org"]["name"], "Alex");
        assert!(snapshot.accounts.is_empty());
    }

    #[test]
    fn account_preference_overrides_become_named_profiles_but_process_policy_does_not() {
        let fixture = Fixture::new(&format!(
            "{}\n[profiles.work.settings]\ndefault_markup='plaintext'\ntyping_notice_send=false\n[settings]\ndefault_markup='markdown'",
            alice()
        ));
        let report = fixture.apply();
        assert_eq!(report["imported_preference_profiles"], 1);
        let evaluated = crate::lua_config::load(&fixture.lua()).unwrap();
        let work = evaluated.apply_profile("imported-work").unwrap().global_tunables();
        assert_eq!(work.default_markup, crate::config::MarkupFormat::Plaintext);
        assert!(!work.typing_notice_send);
        assert!(evaluated.default_profile.is_none());
    }

    #[test]
    fn raw_proxy_auth_and_path_conflicts_are_reported_without_private_values() {
        let fixture = Fixture::new(&format!(
            "{}\n[settings.proxy]\nurl='https://proxy.example.org/global-private-canary'\nauth='Bearer global-private-canary'\n[profiles.work.settings.proxy]\nurl='https://proxy.example.org/account-private-canary'\nauth='Bearer account-private-canary'",
            alice()
        ));
        let output = run(&fixture.location(), false).unwrap();
        assert!(!output.contains("private-canary"));
        let report: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(report["can_apply"], false);
        assert_eq!(report["policy_conflicts"]["work"], json!(["proxy"]));
        assert!(run(&fixture.location(), true).is_err());
        assert!(!fixture.registry().exists());
        assert!(!fixture.lua().exists());
    }

    #[test]
    fn global_proxy_authorization_and_headers_are_preserved_in_private_lua() {
        let fixture = Fixture::new(&format!(
            "{}\n[settings.proxy]\nurl='socks5://localhost:1080'\nauth='Bearer private-canary'\nheaders.X-Proxy-Config='header-private-canary'",
            alice()
        ));
        let report = fixture.apply();
        assert!(!report.to_string().contains("private-canary"));
        let evaluated = crate::lua_config::load(&fixture.lua()).unwrap();
        let proxy = evaluated.process.global_tunables().proxy;
        assert_eq!(proxy.auth.unwrap().to_str().unwrap(), "Bearer private-canary");
        assert_eq!(proxy.headers["X-Proxy-Config"], "header-private-canary");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(fixture.lua()).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn state_event_ingestion_override_is_an_explicit_process_policy_conflict() {
        let fixture = Fixture::new(&format!(
            "{}\n[settings]\nstate_event_display=true\n[profiles.work.settings]\nstate_event_display=false",
            alice()
        ));
        let report = fixture.preview();
        assert_eq!(report["can_apply"], false);
        assert_eq!(report["policy_conflicts"]["work"], json!(["state_event_display"]));
        assert!(run(&fixture.location(), true).is_err());
    }

    #[test]
    fn committed_registry_can_finish_lua_publication_after_interruption() {
        let fixture = Fixture::new(alice());
        let original = fs::read(fixture.config()).unwrap();
        let error = run_with_hook(&fixture.location(), true, &mut |step| {
            if step == MigrationStep::AfterCommit {
                Err("injected interruption".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert!(error.contains("Retry the same migration"));
        assert!(!fixture.lua().exists());
        let committed = AccountRegistry::read(&fixture.registry()).unwrap();
        assert_eq!(committed.accounts.len(), 1);
        fixture.apply();
        assert!(fixture.lua().is_file());
        assert_eq!(AccountRegistry::read(&fixture.registry()).unwrap(), committed);
        assert_eq!(fs::read(fixture.config()).unwrap(), original);
    }

    #[test]
    fn source_edits_before_commit_are_detected_without_import_or_publication() {
        let fixture = Fixture::new(alice());
        let error = run_with_hook(&fixture.location(), true, &mut |step| {
            if step == MigrationStep::BeforeCommit {
                fs::write(
                    fixture.config(),
                    format!(
                        "{}\n# Concurrent user edit\n",
                        fs::read_to_string(fixture.config()).unwrap()
                    ),
                )
                .unwrap();
            }
            Ok(())
        })
        .unwrap_err();
        assert!(error.contains("changed before import"));
        assert!(!fixture.registry().exists());
        assert!(!fixture.lua().exists());
        assert!(
            fs::read_to_string(fixture.config())
                .unwrap()
                .contains("Concurrent user edit")
        );
    }

    #[test]
    fn existing_lua_is_never_overwritten_and_newer_registry_is_not_reset() {
        let fixture = Fixture::new(alice());
        fs::write(fixture.lua(), "return { logging = {level='debug'} }").unwrap();
        let existing = fs::read(fixture.lua()).unwrap();
        assert!(run(&fixture.location(), true).unwrap_err().contains("different content"));
        assert_eq!(fs::read(fixture.lua()).unwrap(), existing);
        assert!(!fixture.registry().exists());
        fs::remove_file(fixture.lua()).unwrap();
        AccountRegistry::open(&fixture.registry()).unwrap();
        let connection = rusqlite::Connection::open(fixture.registry()).unwrap();
        connection.pragma_update(None, "user_version", 99).unwrap();
        drop(connection);
        let before = fs::read(fixture.registry()).unwrap();
        assert!(run(&fixture.location(), true).is_err());
        assert_eq!(fs::read(fixture.registry()).unwrap(), before);
        assert!(!fixture.lua().exists());
    }

    #[test]
    fn includes_and_per_account_storage_roots_are_preserved() {
        let fixture = Fixture::new("include=['account.json']");
        let custom_data = fixture.root.path().join("separate-data");
        let custom_cache = fixture.root.path().join("separate-cache");
        fs::write(fixture.root.path().join("config/account.json"),serde_json::to_vec(&json!({"profiles":{"work":{"user_id":"@alice:example.org","dirs":{"data":custom_data,"cache":custom_cache}}}})).unwrap()).unwrap();
        let include = fs::read(fixture.root.path().join("config/account.json")).unwrap();
        fixture.apply();
        let snapshot = AccountRegistry::read(&fixture.registry()).unwrap();
        assert_eq!(snapshot.accounts[0].data_root, custom_data);
        assert_eq!(snapshot.accounts[0].cache_root, custom_cache);
        assert_eq!(fs::read(fixture.root.path().join("config/account.json")).unwrap(), include);
        assert!(!custom_data.exists());
        assert!(!custom_cache.exists());
    }

    #[test]
    fn migration_writes_no_account_vault_session_or_sdk_database() {
        let fixture = Fixture::new(alice());
        fixture.apply();
        assert!(!fixture.root.path().join("data/profiles").exists());
        assert!(!fixture.root.path().join("cache").exists());
        fn has_private_file(path: &Path) -> bool {
            fs::read_dir(path).unwrap().any(|entry| {
                let path = entry.unwrap().path();
                path.is_dir() && has_private_file(&path) ||
                    matches!(
                        path.file_name().and_then(|name| name.to_str()),
                        Some("vault.json" | "session.json" | "device.json")
                    )
            })
        }
        assert!(!has_private_file(fixture.root.path()));
    }
}

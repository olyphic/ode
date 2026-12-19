//! Authoritative Lua setting paths and editor/discovery views of validated metadata.
//!
//! Declaration validation and discovery share this table. Leaf values still use
//! the configuration owner's serde types, so policy parsing has one owner.
use std::collections::BTreeSet;
use std::fmt::Write;

use serde_json::{Value, json};

use crate::config::{Directories, Logging, OdeConfig, Tunables};
use crate::frontend::keyboard_catalogue;
use crate::keyboard_config::Signature;

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Boolean,
    IntegerOrAuto { min: u64, max: u64 },
    Integer { min: u64, max: u64 },
    String,
    Choices(&'static [&'static str]),
    Headers,
    Channels,
}

pub(crate) struct Setting {
    pub path: &'static str,
    /// Canonical effective inspection path, also the typed configuration target.
    pub target: &'static str,
    pub profile: bool,
    pub kind: Kind,
    pub expected: &'static str,
}

const U64: Kind = Kind::Integer { min: 0, max: u64::MAX };
pub(crate) fn settings() -> &'static [Setting] {
    static SETTINGS: &[Setting] = &[
        Setting {
            path: "appearance.accent",
            target: "settings.appearance.accent",
            profile: true,
            kind: Kind::String,
            expected: "terminal, a standard ANSI color name, or #RRGGBB",
        },
        Setting {
            path: "navigation.scroll_lines",
            target: "settings.navigation.scroll_lines",
            profile: true,
            kind: Kind::IntegerOrAuto { min: 1, max: 10000 },
            expected: "integer from 1 to 10000 or 'auto'",
        },
        Setting {
            path: "default_profile",
            target: "default_profile",
            profile: false,
            kind: Kind::String,
            expected: "a preference-profile ID (the configured fallback)",
        },
        Setting {
            path: "storage.data_directory",
            target: "dirs.data",
            profile: false,
            kind: Kind::String,
            expected: "a directory path string",
        },
        Setting {
            path: "storage.cache_directory",
            target: "dirs.cache",
            profile: false,
            kind: Kind::String,
            expected: "a directory path string",
        },
        Setting {
            path: "storage.downloads_directory",
            target: "dirs.downloads",
            profile: false,
            kind: Kind::String,
            expected: "a directory path string",
        },
        Setting {
            path: "storage.new_vault_provider",
            target: "settings.security.provider",
            profile: false,
            kind: Kind::Choices(&["keyring", "passphrase"]),
            expected: "keyring or passphrase",
        },
        Setting {
            path: "network.request_timeout",
            target: "settings.request_timeout",
            profile: false,
            kind: U64,
            expected: "a nonnegative integer number of seconds",
        },
        Setting {
            path: "network.sync_retry_delay_ms",
            target: "settings.sync_retry_delay_ms",
            profile: false,
            kind: U64,
            expected: "a nonnegative integer number of milliseconds",
        },
        Setting {
            path: "network.verify_tls",
            target: "settings.ssl_verify",
            profile: false,
            kind: Kind::Boolean,
            expected: "a boolean",
        },
        Setting {
            path: "network.proxy.url",
            target: "settings.proxy.url",
            profile: false,
            kind: Kind::String,
            expected: "a supported proxy URL string, or an empty string to disable proxying",
        },
        Setting {
            path: "network.proxy.auth",
            target: "settings.proxy.auth",
            profile: false,
            kind: Kind::String,
            expected: "a valid HTTP header value string",
        },
        Setting {
            path: "network.proxy.headers",
            target: "settings.proxy.headers",
            profile: false,
            kind: Kind::Headers,
            expected: "a table of HTTP header names to strings or lists of strings",
        },
        Setting {
            path: "logging.level",
            target: "logging.level",
            profile: false,
            kind: Kind::String,
            expected: "a valid tracing filter string",
        },
        Setting {
            path: "logging.max_files",
            target: "logging.max_files",
            profile: false,
            kind: Kind::Integer { min: 1, max: usize::MAX as u64 },
            expected: "an integer greater than zero",
        },
        Setting {
            path: "logging.directory",
            target: "logging.directory",
            profile: false,
            kind: Kind::String,
            expected: "a directory path string",
        },
        Setting {
            path: "cache.max_size",
            target: "settings.cache_policy.max_size",
            profile: false,
            kind: Kind::String,
            expected: "a positive size with a supported unit, or unlimited",
        },
        Setting {
            path: "cache.max_file_size",
            target: "settings.cache_policy.max_file_size",
            profile: false,
            kind: Kind::String,
            expected: "a positive size with a supported unit, or unlimited",
        },
        Setting {
            path: "cache.max_idle",
            target: "settings.cache_policy.max_idle",
            profile: false,
            kind: Kind::String,
            expected: "a positive duration with a supported unit, or unlimited",
        },
        Setting {
            path: "cache.cleanup_interval",
            target: "settings.cache_policy.cleanup_interval",
            profile: false,
            kind: Kind::String,
            expected: "a positive duration with a supported unit, or disabled",
        },
        Setting {
            path: "history.window_events",
            target: "settings.history.window_events",
            profile: false,
            kind: Kind::Integer { min: 256, max: 65_535 },
            expected: "an integer from 256 through 65535",
        },
        Setting {
            path: "history.cached_rooms",
            target: "settings.history.cached_rooms",
            profile: false,
            kind: Kind::Integer { min: 1, max: 1_024 },
            expected: "an integer from 1 through 1024",
        },
        Setting {
            path: "events.show_state_events",
            target: "settings.state_event_display",
            profile: false,
            kind: Kind::Boolean,
            expected: "a boolean",
        },
        Setting {
            path: "messaging.default_markup",
            target: "settings.default_markup",
            profile: true,
            kind: Kind::Choices(&["markdown", "html", "plaintext"]),
            expected: "markdown, html or plaintext",
        },
        Setting {
            path: "messaging.typing_notices.send",
            target: "settings.typing_notice_send",
            profile: true,
            kind: Kind::Boolean,
            expected: "a boolean",
        },
        Setting {
            path: "messaging.typing_notices.display",
            target: "settings.typing_notice_display",
            profile: true,
            kind: Kind::Boolean,
            expected: "a boolean",
        },
        Setting {
            path: "messaging.read_receipts.send",
            target: "settings.read_receipt_send",
            profile: true,
            kind: Kind::Boolean,
            expected: "a boolean",
        },
        Setting {
            path: "messaging.read_receipts.display",
            target: "settings.read_receipt_display",
            profile: true,
            kind: Kind::Boolean,
            expected: "a boolean",
        },
        Setting {
            path: "notifications.enabled",
            target: "settings.notifications.enabled",
            profile: true,
            kind: Kind::Boolean,
            expected: "a boolean",
        },
        Setting {
            path: "notifications.channels",
            target: "settings.notifications.channels",
            profile: true,
            kind: Kind::Channels,
            expected: "a dense list of unique supported notification channels",
        },
        Setting {
            path: "notifications.show_message",
            target: "settings.notifications.show_message",
            profile: true,
            kind: Kind::Boolean,
            expected: "a boolean",
        },
        Setting {
            path: "notifications.sound_hint",
            target: "settings.notifications.sound_hint",
            profile: true,
            kind: Kind::String,
            expected: "a sound hint string",
        },
        Setting {
            path: "notifications.name_format",
            target: "settings.username_display",
            profile: true,
            kind: Kind::Choices(&["username", "localpart", "displayname"]),
            expected: "username, localpart or displayname",
        },
    ];
    SETTINGS
}

pub(crate) fn setting(path: &str) -> Option<&'static Setting> {
    settings().iter().find(|setting| setting.path == path)
}

pub(crate) fn effective_path(path: &str) -> Option<&'static str> {
    setting(path).map(|setting| setting.target)
}

/// Immediate allowed field names for legacy tables and declaration scopes alike.
pub(crate) fn fields(prefix: &str) -> Vec<&'static str> {
    let prefix = format!("{prefix}.");
    settings()
        .iter()
        .filter_map(|setting| {
            setting
                .path
                .strip_prefix(&prefix)
                .and_then(|suffix| suffix.split('.').next())
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn nested(path: &str, value: Value) -> Value {
    path.rsplit('.').fold(value, |value, key| json!({ key: value }))
}

/// Errors only contain trusted schema names, never caller-controlled values.
pub(crate) fn validate_setting(path: &str, value: &Value, profile: bool) -> Result<(), String> {
    if path == "notifications.via" {
        return Err("notifications.via was removed; use ode.set(\"notifications.channels\", { \"terminal\" })".into());
    }
    let setting = setting(path).ok_or_else(|| {
        "unknown setting path; use `ode config schema` to list valid paths".to_owned()
    })?;
    if profile && !setting.profile {
        return Err(format!("{} is process policy and cannot be set in a profile", setting.path));
    }
    let valid_type = match setting.kind {
        Kind::Boolean => value.is_boolean(),
        Kind::IntegerOrAuto { min, max } => {
            value.as_str() == Some("auto") ||
                value.as_u64().is_some_and(|value| (min..=max).contains(&value))
        },
        Kind::Integer { min, max } => {
            value.as_u64().is_some_and(|value| (min..=max).contains(&value))
        },
        Kind::String | Kind::Choices(_) => value.is_string(),
        Kind::Headers => value.is_object(),
        Kind::Channels => value.is_array(),
    };
    let invalid = || format!("{}: expected {}", setting.path, setting.expected);
    if !valid_type {
        return Err(invalid());
    }
    if setting.path == "default_profile" {
        return if crate::config::validate_profile_name(value.as_str().unwrap()) {
            Ok(())
        } else {
            Err(invalid())
        };
    }
    if setting.path == "logging.level" &&
        tracing_subscriber::EnvFilter::try_new(value.as_str().unwrap()).is_err()
    {
        return Err(invalid());
    }
    let valid = if let Some(target) = setting.target.strip_prefix("settings.") {
        serde_json::from_value::<Tunables>(nested(target, value.clone())).is_ok()
    } else if let Some(target) = setting.target.strip_prefix("logging.") {
        serde_json::from_value::<Logging>(nested(target, value.clone())).is_ok()
    } else if let Some(target) = setting.target.strip_prefix("dirs.") {
        serde_json::from_value::<Directories>(nested(target, value.clone())).is_ok()
    } else {
        false
    };
    if valid { Ok(()) } else { Err(invalid()) }
}

pub(crate) fn argument_schema(signature: &Signature) -> Value {
    match signature {
        Signature::None => json!({"type":"none"}),
        Signature::Integer { min, max } => json!({"type":"integer","minimum":min,"maximum":max}),
        Signature::OptionalInteger { min, max } => {
            json!({"type":"integer","minimum":min,"maximum":max,"optional":true})
        },
        Signature::RoomId => json!({"type":"string","format":"matrix-room-id"}),
        Signature::Text => json!({"type":"string","max_bytes":32768}),
    }
}

pub(crate) fn custom_actions(runtime: &crate::lua_actions::Runtime) -> Value {
    use crate::frontend::keyboard::Argument;
    runtime.definitions().into_iter().map(|definition| {
        let default = match definition.default_argument {
            Argument::None => Value::Null,
            Argument::Integer(_) | Argument::Text(_) => json!("[redacted]"),
        };
        json!({"id":definition.id,"title":definition.title,"description":definition.description,
            "context":definition.context,"argument":argument_schema(&definition.signature),"default_argument":default,"countable":false})
    }).collect()
}

pub(crate) fn actions() -> Value {
    let catalogue = keyboard_catalogue::catalogue();
    let actions: Vec<_> = catalogue.actions.into_iter().map(|(id, metadata)| {
        let mut argument = argument_schema(&metadata.signature);
        if matches!(id.as_str(), "selection.next" | "selection.previous") {
            argument["default"] = json!(1);
        } else if matches!(id.as_str(), "viewport.scroll_up" | "viewport.scroll_down") {
            argument["default"] = json!("navigation.scroll_lines or half of the current viewport, minimum one line");
        }
        json!({"id":id,"declared_contexts":metadata.contexts,"argument":argument,"capability_selectors":metadata.selectors,"countable":metadata.countable})
    }).collect();
    json!({"version":1,"actions":actions})
}

pub(crate) fn schema() -> Result<Value, String> {
    let defaults = crate::config_inspect::effective_config(&OdeConfig::default())?;
    let settings: Vec<_> = settings()
        .iter()
        .map(|setting| {
            let pointer = format!("/{}", setting.target.replace('.', "/"));
            let default = if setting.path == "default_profile" {
                json!(crate::lua_config::DEFAULT_PROFILE)
            } else {
                defaults.pointer(&pointer).cloned().unwrap_or(Value::Null)
            };
            let mut value = json!({
                "path":setting.path,"effective_path":setting.target,
                "scope":if setting.profile {"profile_preference"} else {"process"},
                "default":default,"expected":setting.expected,
            });
            match setting.kind {
                Kind::Channels => { value["type"] = json!("array"); value["uniqueItems"] = json!(true); value["items"] = json!({"enum": if cfg!(feature="desktop") { vec!["desktop", "terminal", "bell"] } else { vec!["terminal", "bell"] }}); },
                Kind::Boolean => value["type"] = json!("boolean"),
                Kind::IntegerOrAuto { min, max } => {
                    value["type"] = json!(["integer", "string"]);
                    value["minimum"] = json!(min);
                    value["maximum"] = json!(max);
                    value["canonical_values"] = json!(["auto"]);
                },
                Kind::Integer { min, max } => {
                    value["type"] = json!("integer");
                    value["minimum"] = json!(min);
                    value["maximum"] = json!(max);
                },
                Kind::String => value["type"] = json!("string"),
                Kind::Choices(choices) => {
                    value["type"] = json!("string");
                    value["canonical_values"] = json!(choices);
                },
                Kind::Headers => {
                    value["type"] = json!("object");
                    value["values"] = json!("string or string[]");
                },
            }
            value
        })
        .collect();
    let contexts: Vec<_> = keyboard_catalogue::PUBLIC_CONTEXTS
        .iter()
        .map(|id| json!({"id":id,"interaction_paths":keyboard_catalogue::interaction_paths(id)}))
        .collect();
    Ok(json!({
        "version":1,"settings":settings,"actions":actions()["actions"],"contexts":contexts,
        "conditions":keyboard_catalogue::PUBLIC_CONDITIONS,"capabilities":keyboard_catalogue::PUBLIC_CAPABILITIES,
        "counts":{"automatic":"navigation actions accept positive numeric prefixes in navigation contexts", "contexts":keyboard_catalogue::PUBLIC_CONTEXTS.iter().filter(|context| crate::frontend::keyboard::count_context(context)).collect::<Vec<_>>(), "disabled":"count=false preserves a fixed binding argument", "legacy":"keys.count remains supported for compatibility"},
        "keymap_layers":{"use_keymaps":"append in declaration order; shared defaults precede profile maps", "unbind":"remove inherited matches, never bindings in the same named set"},
    }))
}

fn alias(output: &mut String, name: &str, values: impl IntoIterator<Item = impl AsRef<str>>) {
    let values: Vec<_> = values.into_iter().map(|value| format!("{:?}", value.as_ref())).collect();
    writeln!(output, "---@alias {name} {}", values.join("|")).unwrap();
}

fn lua_kind(kind: Kind) -> String {
    match kind {
        Kind::Channels => {
            if cfg!(feature = "desktop") {
                "(\"desktop\"|\"terminal\"|\"bell\")[]".into()
            } else {
                "(\"terminal\"|\"bell\")[]".into()
            }
        },
        Kind::Boolean => "boolean".into(),
        Kind::IntegerOrAuto { .. } => "integer|\"auto\"".into(),
        Kind::Integer { .. } => "integer".into(),
        Kind::String => "string".into(),
        Kind::Choices(values) => {
            values
                .iter()
                .map(|value| format!("{value:?}"))
                .collect::<Vec<_>>()
                .join("|")
        },
        Kind::Headers => "table<string, string|string[]>".into(),
    }
}

pub(crate) fn lua_types(module: &str) -> Result<String, String> {
    let mut output = String::from(
        "---@meta\n-- Generated by ode config lua-types; do not edit.\n-- Editor library only; never place this file in the runtime configuration module path.\nerror('ode annotations are editor-only and must not be executed')\n\n",
    );
    match module {
        "ode" => {
            alias(&mut output, "OdeSettingPath", settings().iter().map(|setting| setting.path));
            alias(
                &mut output,
                "OdeProfileSettingPath",
                settings()
                    .iter()
                    .filter(|setting| setting.profile)
                    .map(|setting| setting.path),
            );
            alias(&mut output, "OdeContext", keyboard_catalogue::PUBLIC_CONTEXTS);
            alias(&mut output, "OdeCondition", keyboard_catalogue::PUBLIC_CONDITIONS);
            alias(&mut output, "OdeCapability", keyboard_catalogue::PUBLIC_CAPABILITIES);
            alias(
                &mut output,
                "OdeBuiltinActionId",
                keyboard_catalogue::catalogue().actions.keys(),
            );
            output.push_str("---@alias OdeActionId OdeBuiltinActionId|string\n");
            output.push_str(
                r#"
---@class OdeBindingOptions
---@field argument? integer|string
---@field count? false|OdeCount
---@field when? table<OdeCondition, boolean>
---@field capability? OdeCapability

---@class OdeUnbindOptions
---@field action? OdeActionId
---@field keys? string|string[]

---@class OdeBlockOptions
---@field when? table<OdeCondition, boolean>

---@class OdeMap
local map = {}
---@param context OdeContext
---@param key string
---@param action OdeActionId|OdeActionValue
---@param options? OdeBindingOptions|integer|string|OdeCount
function map:bind(context, key, action, options) end
---@param context OdeContext
---@param selector OdeUnbindOptions
function map:unbind(context, selector) end
---@param context OdeContext
---@param key string
---@param options? OdeBlockOptions
function map:block(context, key, options) end

---@class OdeProfile
local profile = {}
---@param label string
function profile:label(label) end
---@param ... string
function profile:use_keymaps(...) end
"#,
            );
            for setting in settings().iter().filter(|setting| setting.profile) {
                writeln!(
                    output,
                    "---@overload fun(self: OdeProfile, path: {:?}, value: {})",
                    setting.path,
                    lua_kind(setting.kind)
                )
                .unwrap();
            }
            output.push_str(
                r#"---@param path OdeProfileSettingPath
---@param value boolean|integer|string
function profile:set(path, value) end

---@class OdeActionArgument
---@field type 'string'|'integer'
---@field default string|integer
---@field min? integer
---@field max? integer

---@class OdeActionOptions
---@field title string
---@field context 'composer'
---@field description? string
---@field argument? OdeActionArgument

---@class OdeComposerContext
local composer_context = {}
---@param text string
function composer_context:insert(text) end

---@class OdeInvocationContext
---@field composer OdeComposerContext

---@class OdeModule
---@field keys OdeKeys
local ode = {}
"#,
            );
            for setting in settings() {
                writeln!(
                    output,
                    "---@overload fun(path: {:?}, value: {})",
                    setting.path,
                    lua_kind(setting.kind)
                )
                .unwrap();
            }
            output.push_str(
                r#"---@param path OdeSettingPath
---@param value boolean|integer|string|table<string,string|string[]>
function ode.set(path, value) end
---@param name string
---@param define fun(map: OdeMap)
function ode.keymap(name, define) end
---@param id string Custom action IDs start with user.
---@param run fun(ctx: OdeInvocationContext, argument: any) Argument type/default are validated from options.
---@param options OdeActionOptions
function ode.action(id, run, options) end
---@param name string
---@param define fun(profile: OdeProfile)
function ode.profile(name, define) end
---@param ... string
function ode.use_keymaps(...) end
return ode
"#,
            );
        },
        "ode.keys" => {
            output.push_str(
                r#"---@class OdeCount
---@class OdeActionValue
---@class OdeKeySet

---@class OdeKeys
local keys = {}
---@deprecated Navigation actions accept numeric prefixes automatically.
---@param options? {default?: integer} Legacy signed fallback amount.
---@return OdeCount
function keys.count(options) end
---@param name OdeActionId
---@param argument? integer|string|OdeCount
---@return OdeActionValue
function keys.action(name, argument) end
---@param when table<OdeCondition, boolean>
---@param action OdeActionValue
---@return OdeActionValue
function keys.when(when, action) end
---@param capability OdeCapability
---@param action OdeActionValue
---@return OdeActionValue
function keys.capability(capability, action) end
---@return OdeActionValue
function keys.block() end
---@param definitions table
---@return OdeKeySet
function keys.map(definitions) end
---@param ... OdeKeySet
---@return OdeKeySet
function keys.compose(...) end
---@param context OdeContext
---@param action OdeActionId
---@return OdeKeySet
function keys.unbind_action(context, action) end
---@param selector {context:OdeContext, keys?:string[], action?:OdeActionId}
---@return OdeKeySet
function keys.unbind(selector) end
---@param records table
---@return OdeKeySet
function keys.records(records) end
return keys
"#,
            );
        },
        "ode.environment" => {
            output.push_str(
                r#"---@class OdeEnvironment
---@field os string
---@field arch string
local environment = {}
---@param name string
---@return string?
function environment.getenv(name) end
---@return string
function environment.hostname() end
return environment
"#,
            );
        },
        _ => return Err("Unknown annotation module".into()),
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "desktop")]
    #[test]
    fn packaged_standard_build_annotations_match_generated_metadata() {
        for (module, packaged) in [
            ("ode", include_str!("../docs/lua/ode.lua")),
            ("ode.keys", include_str!("../docs/lua/ode/keys.lua")),
            ("ode.environment", include_str!("../docs/lua/ode/environment.lua")),
        ] {
            assert_eq!(
                lua_types(module).unwrap(),
                packaged,
                "regenerate editor library for {module}"
            );
        }
    }

    #[test]
    fn custom_inspection_redacts_scalar_defaults_and_binding_arguments() {
        let root = tempfile::tempdir().unwrap();
        let source = r#"
            local o=require('ode')
            o.action('user.insert',function(ctx,text) ctx.composer:insert(text) end,
                {title='Insert',context='composer',argument={type='string',default='default-private-canary'}})
            o.keymap('test',function(m) m:bind('composer','alt+s','user.insert',{argument='binding-private-canary'}) end)
            o.use_keymaps('test')
        "#;
        let evaluated =
            crate::lua_config::evaluate_source(&root.path().join("config.lua"), source).unwrap();
        let metadata = custom_actions(&evaluated.actions).to_string();
        let bindings = evaluated.profiles[crate::lua_config::DEFAULT_PROFILE]
            .keyboard
            .inspection()
            .to_string();
        assert!(!metadata.contains("default-private-canary"));
        assert!(!bindings.contains("binding-private-canary"));
        assert!(metadata.contains("[redacted]"));
        assert!(bindings.contains("[redacted]"));
        let effects = evaluated
            .actions
            .invoke("user.insert", &crate::frontend::keyboard::Argument::None)
            .unwrap();
        assert_eq!(effects, vec![crate::lua_actions::Effect::ComposerInsert(
            "default-private-canary".into()
        )]);
    }

    #[test]
    fn schema_paths_have_unique_targets_and_use_configuration_owned_validation() {
        let mut paths = BTreeSet::new();
        for setting in settings() {
            assert!(paths.insert(setting.path));
        }
        assert_eq!(effective_path("network.verify_tls"), Some("settings.ssl_verify"));
        assert_eq!(fields("messaging"), ["default_markup", "read_receipts", "typing_notices"]);
        for (path, value) in [
            ("notifications.enabled", json!(true)),
            ("messaging.default_markup", json!("markdown")),
            ("history.cached_rooms", json!(8)),
            ("cache.max_size", json!("400MiB")),
            ("network.proxy.headers", json!({"X.Example":["one","two"]})),
        ] {
            validate_setting(path, &value, false).unwrap();
        }
        for (path, value) in [
            ("notifications.enabled", json!("private-canary")),
            ("history.cached_rooms", json!(0)),
            ("cache.max_size", json!("0MiB")),
            ("network.proxy.auth", json!("private-canary\n")),
            ("network.proxy.headers", json!({"private-canary\n":"secret"})),
            ("unknown.private-canary", json!(true)),
        ] {
            assert!(
                !validate_setting(path, &value, false)
                    .unwrap_err()
                    .contains("private-canary")
            );
        }
        assert!(validate_setting("network.verify_tls", &json!(false), true).is_err());
    }

    #[test]
    fn discovery_is_derived_from_validation_metadata_and_stubs_are_editor_only() {
        let schema = schema().unwrap();
        assert_eq!(schema["settings"].as_array().unwrap().len(), settings().len());
        for value in schema["settings"].as_array().unwrap() {
            if !value["default"].is_null() {
                validate_setting(value["path"].as_str().unwrap(), &value["default"], false)
                    .unwrap();
            }
        }
        let catalogue = keyboard_catalogue::catalogue();
        assert_eq!(actions()["actions"].as_array().unwrap().len(), catalogue.actions.len());
        for name in ["ode", "ode.keys", "ode.environment"] {
            let types = lua_types(name).unwrap();
            assert!(types.starts_with("---@meta"));
            assert!(types.contains("editor-only"));
            assert!(mlua::Lua::new().load(&types).exec().is_err());
        }
        let types = lua_types("ode").unwrap();
        for setting in settings() {
            assert!(types.contains(setting.path));
        }
        assert!(types.contains("OdeMap"));
        assert!(types.contains("OdeProfile"));
        assert!(
            !lua_types("untrusted-secret-canary")
                .unwrap_err()
                .contains("untrusted-secret-canary")
        );
    }
}

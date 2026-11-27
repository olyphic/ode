//! Public keyboard documents and format-independent, read-only normalization.
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::frontend::keyboard::{self, Argument, Generation, Registry, Rule};

fn version_one() -> u32 {
    1
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Document {
    #[serde(default = "version_one")]
    pub version: u32,
    #[serde(default)]
    pub bind: Vec<Binding>,
    #[serde(default)]
    pub unbind: Vec<Unbinding>,
    #[serde(default)]
    pub block: Vec<Block>,
}
impl Default for Document {
    fn default() -> Self {
        Self {
            version: 1,
            bind: vec![],
            unbind: vec![],
            block: vec![],
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum ValueArgument {
    Integer(i64),
    Text(String),
}
impl ValueArgument {
    fn argument(&self) -> Argument {
        match self {
            Self::Integer(value) => Argument::Integer(*value),
            Self::Text(value) => Argument::Text(value.clone()),
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Count {
    pub default: i64,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub context: String,
    pub keys: Vec<String>,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument: Option<ValueArgument>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<Count>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub when: BTreeMap<String, bool>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Unbinding {
    pub context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub context: String,
    pub keys: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub when: BTreeMap<String, bool>,
}
#[derive(Clone, Debug)]
pub struct Layer {
    pub source: String,
    pub document: Document,
    /// Trusted per-operation Lua callsites; other formats use the layer source.
    pub origins: BTreeMap<String, String>,
}
impl Layer {
    pub fn operation_source(&self, kind: &str, index: usize) -> String {
        let origin = self.origins.get(&format!("{kind}[{index}]")).unwrap_or(&self.source);
        format!("{origin}: keyboard.{kind}[{index}]")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signature {
    None,
    Integer { min: i64, max: i64 },
    RoomId,
    Text,
}
impl Signature {
    pub fn validate(&self, argument: &Argument) -> Result<(), String> {
        match (self, argument) {
            (Self::None, Argument::None) => Ok(()),
            (Self::Integer { min, max }, Argument::Integer(n)) if (*min..=*max).contains(n) => {
                Ok(())
            },
            (Self::Text, Argument::Text(text)) if text.len() <= 32 * 1024 => Ok(()),
            (Self::RoomId, Argument::Text(room))
                if matrix_sdk::ruma::RoomId::parse(room).is_ok() =>
            {
                Ok(())
            },
            (Self::None, _) => Err("this action takes no argument".into()),
            (Self::Integer { min, max }, _) => {
                Err(format!("expected an integer argument from {min} through {max}"))
            },
            (Self::RoomId, _) => Err("expected a Matrix room ID argument".into()),
            (Self::Text, _) => Err("expected a string argument up to 32768 bytes".into()),
        }
    }
}
#[derive(Clone, Debug)]
pub struct ActionMetadata {
    pub contexts: BTreeSet<String>,
    pub signature: Signature,
    pub default_argument: Argument,
    pub selectors: BTreeMap<String, BTreeSet<Option<String>>>,
}
#[derive(Default)]
pub struct Catalogue {
    pub actions: BTreeMap<String, ActionMetadata>,
    pub contexts: BTreeSet<String>,
    pub defaults: Vec<Rule>,
}
impl Catalogue {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn declare(
        &mut self,
        action: &str,
        contexts: impl IntoIterator<Item = String>,
        signature: Signature,
    ) {
        let contexts: BTreeSet<_> = contexts.into_iter().collect();
        self.contexts.extend(contexts.iter().cloned());
        let metadata = self.actions.entry(action.into()).or_insert_with(|| {
            ActionMetadata {
                contexts: BTreeSet::new(),
                signature: signature.clone(),
                default_argument: Argument::None,
                selectors: BTreeMap::new(),
            }
        });
        metadata.contexts.extend(contexts);
        if signature != Signature::None {
            metadata.signature = signature;
        }
    }
    pub fn declare_capability(&mut self, action: &str, context: &str, capability: Option<&str>) {
        if let Some(metadata) = self.actions.get_mut(action) {
            metadata
                .selectors
                .entry(context.into())
                .or_default()
                .insert(capability.map(str::to_owned));
        }
    }
    pub fn add_rules(&mut self, rules: Vec<Rule>) {
        for rule in rules {
            let duplicate = self.defaults.iter().any(|previous| {
                previous.context == rule.context &&
                    previous.action == rule.action &&
                    previous.explicit == rule.explicit &&
                    previous.capability == rule.capability &&
                    previous.facts == rule.facts &&
                    previous.provider == rule.provider &&
                    previous.argument == rule.argument &&
                    previous.count == rule.count &&
                    keyboard::canonical_key(&previous.key).ok() ==
                        keyboard::canonical_key(&rule.key).ok()
            });
            if !duplicate {
                self.defaults.push(rule);
            }
        }
    }
    fn context(&self, context: &str) -> Result<(), String> {
        if PUBLIC_CONTEXTS.contains(&context) {
            Ok(())
        } else {
            Err(format!("unknown or unsupported context {context}"))
        }
    }
    fn supports(
        &self,
        action: &str,
        context: &str,
        capability: Option<&str>,
    ) -> Result<&ActionMetadata, String> {
        let metadata = self
            .actions
            .get(action)
            .ok_or_else(|| format!("unknown action {action}"))?;
        let paths = crate::frontend::keyboard_catalogue::interaction_paths(context);
        if !paths.iter().all(|path| {
            metadata.contexts.iter().any(|base| {
                path.contains(base) &&
                    !(action == "control.activate" &&
                        base == "app" &&
                        capability != Some("activatable"))
            })
        }) {
            return Err(format!(
                "action {action} is not supported in context {context} with this capability selector"
            ));
        }
        Ok(metadata)
    }
}

use crate::frontend::keyboard_catalogue::{
    PUBLIC_CAPABILITIES as CAPABILITIES,
    PUBLIC_CONDITIONS as CONDITIONS,
    PUBLIC_CONTEXTS,
};

#[derive(Clone, Default)]
pub struct Compiled {
    rules: Vec<Rule>,
    removals: Vec<keyboard::Removal>,
    records: Vec<Value>,
    layers: Vec<String>,
}
impl Compiled {
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }
    pub fn removals(&self) -> &[keyboard::Removal] {
        &self.removals
    }
    pub fn inspection(&self) -> Value {
        json!({ "version": 1, "defaults": "builtin", "sources": self.layers, "rules": self.records })
    }
}
fn keys(keys: &[String]) -> Result<Vec<String>, String> {
    if keys.is_empty() {
        return Err("keys must contain at least one sequence".into());
    }
    keys.iter().map(|key| keyboard::normalize_key_sequence(key)).collect()
}
fn conditions(when: &BTreeMap<String, bool>) -> Result<BTreeSet<String>, String> {
    let mut result = BTreeSet::new();
    for (name, enabled) in when {
        if !CONDITIONS.contains(&name.as_str()) {
            return Err(format!("unknown condition {name}"));
        }
        result.insert(if *enabled {
            name.clone()
        } else {
            format!("!{name}")
        });
    }
    Ok(result)
}

pub fn compile(layers: &[Layer]) -> Result<Compiled, String> {
    static CATALOGUE: std::sync::LazyLock<Catalogue> =
        std::sync::LazyLock::new(crate::frontend::keyboard_catalogue::catalogue);
    static DEFAULT: std::sync::LazyLock<Result<Compiled, String>> =
        std::sync::LazyLock::new(|| compile_with(&[], &CATALOGUE));
    if layers.is_empty() {
        DEFAULT.clone()
    } else {
        compile_with(layers, &CATALOGUE)
    }
}
/// Validate a reusable declaration set without assuming its inherited layers.
/// Full profile composition is subsequently validated against built-in defaults.
pub(crate) fn compile_declarations(layers: &[Layer]) -> Result<Compiled, String> {
    static CATALOGUE: std::sync::LazyLock<Catalogue> = std::sync::LazyLock::new(|| {
        let mut catalogue = crate::frontend::keyboard_catalogue::catalogue();
        catalogue.defaults.clear();
        catalogue
    });
    compile_with(layers, &CATALOGUE)
}

/// Extend the same public catalogue with startup-registered Lua actions.
pub(crate) fn compile_actions(
    layers: &[Layer],
    definitions: &[crate::lua_actions::Definition],
    include_defaults: bool,
) -> Result<Compiled, String> {
    if definitions.is_empty() {
        return if include_defaults {
            compile(layers)
        } else {
            compile_declarations(layers)
        };
    }
    let mut catalogue = crate::frontend::keyboard_catalogue::catalogue();
    if !include_defaults {
        catalogue.defaults.clear();
    }
    for definition in definitions {
        if catalogue.actions.contains_key(&definition.id) || definition.context != "composer" {
            return Err("invalid or duplicate custom action metadata".into());
        }
        definition.signature.validate(&definition.default_argument)?;
        catalogue.declare(
            &definition.id,
            [definition.context.clone()],
            definition.signature.clone(),
        );
        catalogue.actions.get_mut(&definition.id).unwrap().default_argument =
            definition.default_argument.clone();
    }
    compile_with(layers, &catalogue)
}

pub fn compile_with(layers: &[Layer], catalogue: &Catalogue) -> Result<Compiled, String> {
    let registry = Registry::default();
    let mut registrations = Vec::new();
    for (name, metadata) in &catalogue.actions {
        let signature = metadata.signature.clone();
        registrations.push(registry.register(name.clone(), keyboard::Action {
            title: name.clone(),
            validate: Rc::new(move |argument| signature.validate(argument)),
            available: Rc::new(|_| Ok(())),
            invoke: Rc::new(|_| Ok(())),
        })?);
    }
    let mut compiled = Compiled::default();
    for (index, layer) in layers.iter().enumerate() {
        let rank = u16::try_from(index)
            .ok()
            .and_then(|index| index.checked_add(100))
            .ok_or("too many keyboard configuration sources")?;
        if layer.document.version != 1 {
            return Err(format!("{}: keyboard.version: unsupported version", layer.source));
        }
        compiled.layers.push(layer.source.clone());
        for (index, binding) in layer.document.bind.iter().enumerate() {
            let source = layer.operation_source("bind", index);
            let prepare = || -> Result<Vec<Rule>, String> {
                catalogue.context(&binding.context)?;
                if binding
                    .capability
                    .as_deref()
                    .is_some_and(|capability| !CAPABILITIES.contains(&capability))
                {
                    return Err("unknown capability selector".into());
                }
                let metadata = catalogue.supports(
                    &binding.action,
                    &binding.context,
                    binding.capability.as_deref(),
                )?;
                let (argument, count) = if let Some(count) = &binding.count {
                    if binding.argument.is_some() {
                        return Err("count and a fixed argument are mutually exclusive".into());
                    }
                    if !keyboard::count_context(&binding.context) {
                        return Err("counts require a navigation context".into());
                    }
                    let Signature::Integer { min, max } = &metadata.signature else {
                        return Err("count requires an action with an integer argument".into());
                    };
                    (
                        Argument::Integer(count.default),
                        Some(keyboard::Count { default: count.default, min: *min, max: *max }),
                    )
                } else {
                    (
                        binding.argument.as_ref().map_or_else(
                            || metadata.default_argument.clone(),
                            ValueArgument::argument,
                        ),
                        None,
                    )
                };
                metadata.signature.validate(&argument)?;
                let facts = conditions(&binding.when)?;
                Ok(keys(&binding.keys)?
                    .into_iter()
                    .map(|key| {
                        let mut rule = Rule::new(&binding.context, &key, &binding.action);
                        rule.explicit = true;
                        rule.capability = binding.capability.clone();
                        rule.argument = argument.clone();
                        rule.count = count;
                        rule.facts = facts.clone();
                        rule.provider = rank;
                        rule.source = source.clone();
                        rule
                    })
                    .collect())
            };
            let rules = prepare().map_err(|error| format!("{source}: {error}"))?;
            for rule in &rules {
                let argument = if binding.action.starts_with("user.") && binding.argument.is_some()
                {
                    json!("[redacted]")
                } else {
                    serde_json::to_value(&binding.argument).expect("argument serialization")
                };
                compiled.records.push(json!({"operation":"bind","source":source,"context":rule.context,"key":rule.key,"action":rule.action,"argument":argument,"count":binding.count,"when":binding.when,"capability":binding.capability}));
            }
            compiled.rules.extend(rules);
        }
        for (index, removal) in layer.document.unbind.iter().enumerate() {
            let source = layer.operation_source("unbind", index);
            let prepare = || -> Result<Vec<keyboard::Removal>, String> {
                catalogue.context(&removal.context)?;
                if removal.action.is_none() && removal.keys.is_none() {
                    return Err("unbind requires keys or action".into());
                }
                if let Some(action) = &removal.action {
                    catalogue.supports(action, &removal.context, Some("activatable"))?;
                }
                let keys = removal.keys.as_ref().map(|items| keys(items)).transpose()?;
                Ok(keys
                    .map_or_else(|| vec![None], |items| items.into_iter().map(Some).collect())
                    .into_iter()
                    .map(|key| {
                        keyboard::Removal {
                            context: removal.context.clone(),
                            provider: rank,
                            action: removal.action.clone(),
                            key,
                        }
                    })
                    .collect())
            };
            let removals = prepare().map_err(|error| format!("{source}: {error}"))?;
            for removal in &removals {
                compiled.records.push(json!({"operation":"unbind","source":source,"context":removal.context,"key":removal.key,"action":removal.action}));
            }
            compiled.removals.extend(removals);
        }
        for (index, block) in layer.document.block.iter().enumerate() {
            let source = layer.operation_source("block", index);
            let prepare = || -> Result<Vec<Rule>, String> {
                catalogue.context(&block.context)?;
                let facts = conditions(&block.when)?;
                Ok(keys(&block.keys)?
                    .into_iter()
                    .map(|key| {
                        let mut rule = Rule::new(&block.context, &key, "");
                        rule.explicit = true;
                        rule.action = None;
                        rule.facts = facts.clone();
                        rule.provider = rank;
                        rule.source = source.clone();
                        rule
                    })
                    .collect())
            };
            let rules = prepare().map_err(|error| format!("{source}: {error}"))?;
            for rule in &rules {
                compiled.records.push(json!({"operation":"block","source":source,"context":rule.context,"key":rule.key,"when":block.when}));
            }
            compiled.rules.extend(rules);
        }
    }
    let mut candidate = catalogue.defaults.clone();
    candidate.extend(compiled.rules.iter().cloned());
    Generation::compile(&registry, candidate, compiled.removals.clone())?;
    Ok(compiled)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::time::Instant;

    use opentui::input::KeyEvent;

    use super::*;

    fn layer(source: &str, document: Value) -> Layer {
        Layer {
            source: source.into(),
            origins: BTreeMap::new(),
            document: serde_json::from_value(document).unwrap(),
        }
    }
    fn simple_catalogue() -> Catalogue {
        let mut catalogue = Catalogue::new();
        for action in ["message.reply", "selection.next", "selection.previous"] {
            catalogue.declare(action, ["message".into()], Signature::None);
        }
        catalogue.add_rules(vec![
            Rule::new("message", "j", "selection.next").condition("text_selected", false),
        ]);
        catalogue
    }

    #[test]
    fn numeric_count_descriptors_are_typed_scoped_and_visible_in_inspection() {
        let source = layer(
            "counts.lua",
            json!({"bind":[{
                "context":"message","keys":["j"],"action":"selection.move","count":{"default":1}
            }]}),
        );
        let compiled = compile(&[source]).unwrap();
        let rule = &compiled.rules()[0];
        assert_eq!(rule.argument, Argument::Integer(1));
        assert_eq!(rule.count, Some(keyboard::Count { default: 1, min: -10000, max: 10000 }));
        assert_eq!(compiled.inspection()["rules"][0]["count"]["default"], 1);
        for binding in [
            json!({"context":"message","keys":["j"],"action":"selection.move","count":{"default":1},"argument":2}),
            json!({"context":"message","keys":["j"],"action":"selection.next","count":{"default":1}}),
            json!({"context":"composer","keys":["j"],"action":"editor.newline","count":{"default":1}}),
            json!({"context":"message","keys":["j"],"action":"selection.move","count":{"default":10001}}),
            json!({"context":"message","keys":["3 j"],"action":"selection.move","count":{"default":1}}),
        ] {
            assert!(compile(&[layer("counts.lua", json!({"bind":[binding]}))]).is_err());
        }
        assert!(serde_json::from_value::<Document>(json!({"bind":[{
            "context":"message","keys":["j"],"action":"selection.move","count":{"default":1,"unknown":true}
        }]})).is_err());
    }

    #[test]
    fn negative_count_defaults_preserve_direction_metadata_and_integer_ranges() {
        let mut catalogue = Catalogue::new();
        catalogue
            .declare("move.backward", ["message".into()], Signature::Integer { min: -10, max: -1 });
        let compiled = compile_with(&[layer("backward.lua", json!({"bind":[{
            "context":"message", "keys":["k"], "action":"move.backward", "count":{"default":-5}
        }]}))], &catalogue).unwrap();
        let rule = &compiled.rules()[0];
        assert_eq!(rule.argument, Argument::Integer(-5));
        assert_eq!(rule.count, Some(keyboard::Count { default: -5, min: -10, max: -1 }));
        assert_eq!(compiled.inspection()["rules"][0]["count"]["default"], -5);
    }

    #[test]
    fn operation_sources_preserve_each_declaration_callsite_with_format_fallback() {
        let mut source = layer(
            "map.lua:2",
            json!({
                "bind":[{"context":"message","keys":["alt+y"],"action":"message.reply"}],
                "unbind":[{"context":"message","action":"selection.previous"}],
                "block":[{"context":"message","keys":["alt+x"]}]
            }),
        );
        for (operation, line) in [("bind", 3), ("unbind", 4), ("block", 5)] {
            source
                .origins
                .insert(format!("{operation}[0]"), format!("bindings.lua:{line}"));
        }
        let compiled = compile_with(&[source], &simple_catalogue()).unwrap();
        for (index, (operation, line)) in
            [("bind", 3), ("unbind", 4), ("block", 5)].into_iter().enumerate()
        {
            assert_eq!(
                compiled.inspection()["rules"][index]["source"],
                format!("bindings.lua:{line}: keyboard.{operation}[0]")
            );
        }
        let fallback = layer("legacy.toml", json!({}));
        assert_eq!(fallback.operation_source("bind", 0), "legacy.toml: keyboard.bind[0]");
    }

    #[test]
    fn documented_toml_normalizes_all_surfaces_without_native_widgets() {
        #[derive(Deserialize)]
        struct Wrapper {
            keyboard: Document,
        }
        let document: Wrapper =
            toml::from_str(include_str!("../docs/examples/keyboard-model.toml")).unwrap();
        let compiled = compile(&[Layer {
            source: "keyboard example.toml".into(),
            origins: BTreeMap::new(),
            document: document.keyboard,
        }])
        .unwrap();
        assert_eq!(compiled.rules().len(), 7); // aliases expand to separate bindings, plus block
        assert_eq!(compiled.removals().len(), 1);
        assert!(
            compiled
                .rules()
                .iter()
                .any(|rule| rule.key == "g 3" && rule.argument == Argument::Integer(3))
        );
        assert_eq!(compiled.inspection()["defaults"], "builtin");
    }

    #[test]
    fn message_override_has_normal_guard_without_copying_internal_facts() {
        let catalogue = simple_catalogue();
        let compiled = compile_with(
            &[layer(
                "keys.toml",
                json!({"bind":[{"context":"message","keys":["j"],"action":"selection.previous"}]}),
            )],
            &catalogue,
        )
        .unwrap();
        let registry = Registry::default();
        let output = Rc::new(RefCell::new(Vec::new()));
        let mut registrations = Vec::new();
        for action in catalogue.actions.keys() {
            let output = output.clone();
            registrations.push(
                registry
                    .register(action.clone(), keyboard::Action {
                        title: action.clone(),
                        validate: Rc::new(|_| Ok(())),
                        available: Rc::new(|_| Ok(())),
                        invoke: Rc::new(move |invocation| {
                            output.borrow_mut().push(invocation.action.clone());
                            Ok(())
                        }),
                    })
                    .unwrap(),
            );
        }
        let mut rules = catalogue.defaults.clone();
        rules.extend_from_slice(compiled.rules());
        let generation =
            Generation::compile(&registry, rules, compiled.removals().to_vec()).unwrap();
        let mut keyboard = keyboard::Keyboard::new(registry, generation);
        let mut origin = keyboard::Interaction {
            path: vec![
                "app".into(),
                "chat".into(),
                "timeline".into(),
                "message".into(),
            ],
            ..Default::default()
        };
        assert_eq!(
            keyboard.dispatch(
                &KeyEvent::from_shortcut("j").unwrap(),
                origin.clone(),
                Instant::now()
            ),
            keyboard::Dispatch::Consumed
        );
        assert_eq!(*output.borrow(), vec!["selection.previous"]);
        origin.facts.insert("text_selected".into());
        assert_eq!(
            keyboard.dispatch(&KeyEvent::from_shortcut("j").unwrap(), origin, Instant::now()),
            keyboard::Dispatch::NoMatch
        );
    }

    #[test]
    fn invalid_documents_report_source_and_never_echo_argument_values() {
        for (document, expected) in [
            (json!({"version":99}), "keyboard.version"),
            (
                json!({"bind":[{"context":"message","keys":[],"action":"message.reply"}]}),
                "keys must",
            ),
            (
                json!({"bind":[{"context":"command_palette","keys":["x"],"action":"message.reply"}]}),
                "context",
            ),
            (
                json!({"bind":[{"context":"message","keys":["x"],"action":"missing.action"}]}),
                "unknown action",
            ),
            (
                json!({"bind":[{"context":"message","keys":["x"],"action":"message.reply","when":{"client.instance:123":true}}]}),
                "unknown condition",
            ),
            (json!({"unbind":[{"context":"message"}]}), "keys or action"),
            (
                json!({"bind":[{"context":"message","keys":["gg"],"action":"message.reply"}]}),
                "separate strokes",
            ),
            (
                json!({"bind":[{"context":"message","keys":["x"],"action":"message.reply","argument":"private-argument-canary"}]}),
                "takes no argument",
            ),
        ] {
            let result = compile_with(&[layer("invalid.toml", document)], &simple_catalogue());
            let error = result.err().expect("invalid candidate must fail");
            assert!(error.contains("invalid.toml"), "{error}");
            assert!(error.contains(expected), "{error}");
            assert!(!error.contains("private-argument-canary"));
        }
    }

    #[test]
    fn aliases_and_explicit_sequences_are_validated_for_conflicts() {
        let catalogue = simple_catalogue();
        for keys in [vec!["enter", "return"], vec!["g", "g g"]] {
            let result = compile_with(
                &[layer(
                    "conflicts.toml",
                    json!({"bind":[{"context":"message","keys":keys,"action":"message.reply"}]}),
                )],
                &catalogue,
            );
            let error = result.err().expect("duplicates and prefixes must fail");
            assert!(error.contains("conflicts.toml"), "{error}");
        }
    }

    #[test]
    fn removals_are_inherited_layer_selectors_and_keep_rule_provenance() {
        let compiled=compile_with(&[
            layer("base.toml",json!({"bind":[{"context":"message","keys":["alt+j"],"action":"selection.next"}]})),
            layer("override.toml",json!({"unbind":[{"context":"message","keys":["alt+j"]}],"bind":[{"context":"message","keys":["alt+j"],"action":"selection.previous"}]})),
        ],&simple_catalogue()).unwrap();
        assert_eq!(compiled.rules()[0].provider, 100);
        assert_eq!(compiled.rules()[1].provider, 101);
        assert_eq!(compiled.removals()[0].action, None);
        assert_eq!(compiled.removals()[0].provider, 101);
        assert_eq!(compiled.inspection()["rules"][1]["source"], "override.toml: keyboard.bind[0]");
    }

    #[test]
    fn unknown_fields_and_non_boolean_predicates_are_errors_in_both_data_formats() {
        for value in [
            json!({"mode":"replace"}),
            json!({"bind":[{"context":"message","keys":["x"],"action":"message.reply","mode":"add"}]}),
            json!({"bind":[{"context":"message","keys":["x"],"action":"message.reply","when":{"editing":"false"}}]}),
            json!({"bind":[{"context":"message","keys":["x"],"action":"message.reply","argument":{"steps":3}}]}),
        ] {
            assert!(serde_json::from_value::<Document>(value).is_err());
        }
        assert!(toml::from_str::<Document>("mode = 'replace'").is_err());
    }
}

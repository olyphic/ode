//! Format-independent actions, contextual binding composition and OpenTUI dispatch.
//!
//! Bindings select before action availability is checked. No application action is
//! installed as a disabled OpenTUI command: an unavailable winner always consumes.
#![allow(
    dead_code,
    reason = "public foundation operations are adopted by surface adapters"
)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use opentui::input::{KeyEvent, KeyEventKind};
use opentui::keymap::{Binding, Disposer, Key, KeyReason, Keymap, Layer, Stroke, addons};

/// Finite selectors. Layout/instance identity never creates a new selector.
pub const CONTEXTS: &[&str] = &[
    "app",
    "chat",
    "space_rail",
    "room_list",
    "room_search",
    "rooms",
    "timeline",
    "message",
    "message.reaction",
    "message.attachment",
    "message_actions",
    "composer",
    "composer.completion",
    "completion",
    "message_find",
    "message_find.query",
    "message_find.results",
    "conversation_search",
    "conversation_search.query",
    "conversation_search.results",
    "room_picker",
    "room_picker.query",
    "room_picker.results",
    "space_picker",
    "space_picker.query",
    "space_picker.results",
    "command_palette",
    "command_palette.query",
    "command_palette.results",
    "palette",
    "palette.query",
    "palette.results",
    "message_details",
    "message_details.body",
    "message_links",
    "reaction_picker",
    "reaction_picker.query",
    "reaction_picker.results",
    "reaction_info",
    "reaction_info.query",
    "reaction_info.body",
    "room_details",
    "room_details.body",
    "read_by",
    "read_by.query",
    "read_by.body",
    "readers",
    "readers.query",
    "readers.body",
    "reactions",
    "reactions.query",
    "reactions.body",
    "details",
    "details.query",
    "details.body",
    "image_viewer",
    "video_viewer",
    "media_gallery",
    "image",
    "gallery",
    "video",
    "help",
    "help.query",
    "help.body",
    "join_room",
    "upload",
    "verification",
    "recovery",
    "logout",
    "dialog",
    "dialog.query",
    "dialog.results",
    "dialog.control",
    "dialog.body",
    "search",
    "account_picker",
    "account_removal",
    "sign_in",
    "login",
    "login.query",
    "login.methods",
    "login.accounts",
    "login.account_removal",
    "unlock",
    "unlock.secret",
    "secret",
    "palette.body",
    "help.results",
    "room_picker.body",
    "image.query",
    "image.results",
    "image.body",
    "video.query",
    "video.results",
    "video.body",
    "gallery.query",
    "gallery.results",
    "gallery.body",
    "message_details.query",
    "message_details.results",
    "readers.results",
    "reactions.results",
    "message_actions.query",
    "message_actions.results",
    "message_actions.body",
    "join_room.query",
    "upload.query",
    "recovery.query",
    "verification.query",
    "logout.query",
    "message_links.results",
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Interaction {
    /// Unique native application lifetime. Zero is reserved for renderer-free
    /// registry/provider tests; real descriptors use App::instance_id().
    pub app_instance: u64,
    /// Root first; only selectors admitted by the active input boundary occur here.
    pub path: Vec<String>,
    pub capabilities: BTreeSet<String>,
    /// True boolean facts only. A rule condition beginning `!` requires absence.
    pub facts: BTreeSet<String>,
    pub instance: u64,
    pub session: u64,
    /// Captured identity only, never text or credentials. Re-resolve live on invocation.
    pub target: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Argument {
    None,
    Integer(i64),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub action: String,
    pub argument: Argument,
    pub origin: Interaction,
    pub target: Option<String>,
}

pub type ArgumentValidator = Rc<dyn Fn(&Argument) -> Result<(), String>>;
pub type InvocationHandler = Rc<dyn Fn(&Invocation) -> Result<(), String>>;
pub struct Action {
    pub title: String,
    pub validate: ArgumentValidator,
    pub available: InvocationHandler,
    pub invoke: InvocationHandler,
}

#[derive(Default)]
struct RegistryState {
    actions: BTreeMap<String, Rc<Action>>,
    revision: u64,
}
#[derive(Clone, Default)]
pub struct Registry(Rc<RefCell<RegistryState>>);
impl Registry {
    pub fn register(&self, name: String, action: Action) -> Result<Disposer, String> {
        if name.is_empty() ||
            !name.bytes().all(|ch| ch.is_ascii_alphanumeric() || b"._-".contains(&ch))
        {
            return Err("action name must contain only letters, digits, '.', '_' or '-'".into());
        }
        let mut state = self.0.borrow_mut();
        if state.actions.contains_key(&name) {
            return Err(format!("duplicate action: {name}"));
        }
        state.actions.insert(name.clone(), Rc::new(action));
        state.revision += 1;
        let weak = Rc::downgrade(&self.0);
        Ok(Disposer::new(move || {
            if let Some(state) = weak.upgrade() {
                let mut state = state.borrow_mut();
                state.actions.remove(&name);
                state.revision += 1;
            }
        }))
    }
    pub fn actions(&self) -> Vec<(String, String)> {
        self.0
            .borrow()
            .actions
            .iter()
            .map(|(id, action)| (id.clone(), action.title.clone()))
            .collect()
    }
    fn action(&self, name: &str) -> Result<Rc<Action>, String> {
        self.0
            .borrow()
            .actions
            .get(name)
            .cloned()
            .ok_or_else(|| format!("unknown action: {name}"))
    }
    pub fn availability(&self, invocation: &Invocation) -> Result<(), String> {
        let action = self.action(&invocation.action)?;
        (action.validate)(&invocation.argument)?;
        (action.available)(invocation)
    }
    pub fn invoke(&self, invocation: &Invocation) -> Result<(), String> {
        let action = self.action(&invocation.action)?;
        (action.validate)(&invocation.argument)?;
        (action.available)(invocation)?;
        (action.invoke)(invocation)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub context: String,
    pub capability: Option<String>,
    /// Boolean conjunction, with `!name` meaning false. Not a user syntax contract.
    pub facts: BTreeSet<String>,
    pub key: String,
    /// None explicitly blocks the key; it never unregisters an action.
    pub action: Option<String>,
    pub argument: Argument,
    pub provider: u16,
    pub source: String,
}
impl Rule {
    pub fn new(context: &str, key: &str, action: &str) -> Self {
        Self {
            context: context.into(),
            capability: None,
            facts: BTreeSet::new(),
            key: key.into(),
            action: Some(action.into()),
            argument: Argument::None,
            provider: 0,
            source: "Rust defaults".into(),
        }
    }
    pub fn condition(mut self, name: &str, expected: bool) -> Self {
        self.facts.insert(if expected {
            name.into()
        } else {
            format!("!{name}")
        });
        self
    }
}
#[derive(Clone, Debug)]
pub struct Removal {
    pub context: String,
    pub provider: u16,
    pub action: String,
    /// None removes every inherited key for the action; Some matches normalized strokes.
    pub key: Option<String>,
}

/// Format-independent provider operations. Provider rank applies within a context,
/// after context/capability/condition specificity, never as global priority.
pub enum Operation {
    Add(Rule),
    Remove(Removal),
    Replace { removal: Removal, binding: Rule },
    Block(Rule),
}
pub struct Provider {
    pub name: String,
    pub rank: u16,
    pub operations: Vec<Operation>,
}

#[derive(Clone)]
pub struct Generation {
    rules: Vec<Rule>,
    removals: Vec<Removal>,
    keys: Vec<Vec<Stroke>>,
}

fn parse_key(parser: &Keymap<String>, key: &str, source: &str) -> Result<Vec<Stroke>, String> {
    let parsed = parser
        .parse_key_sequence(key.to_owned())
        .map_err(|error| format!("{source}: {error}"))?;
    if parsed.is_empty() {
        return Err(format!("{source}: empty key sequence"));
    }
    Ok(parsed
        .into_iter()
        .map(|part| {
            let mut stroke = part.stroke;
            stroke.name = match stroke.name.as_str() {
                "enter" => "return",
                "apps" => "menu",
                "plus" => "+",
                "minus" => "-",
                "equal" => "=",
                "comma" => ",",
                "period" => ".",
                "slash" => "/",
                "backslash" => "\\",
                "semicolon" => ";",
                "quote" => "'",
                "backquote" => "`",
                "leftbracket" => "[",
                "rightbracket" => "]",
                "lt" => "<",
                "gt" => ">",
                name => name,
            }
            .to_owned();
            stroke
        })
        .collect())
}
/// Canonical event strokes shared by dispatch, unbinding and discovery. Display
/// labels and provider source spelling are intentionally excluded from identity.
pub fn canonical_key(key: &str) -> Result<Vec<Stroke>, String> {
    parse_key(&Keymap::<String>::new(), key, "binding")
}

fn conditions_match(conditions: &BTreeSet<String>, facts: &BTreeSet<String>) -> bool {
    conditions.iter().all(|condition| {
        condition
            .strip_prefix('!')
            .map_or_else(|| facts.contains(condition), |name| !facts.contains(name))
    })
}
fn contradictory(a: &BTreeSet<String>, b: &BTreeSet<String>) -> bool {
    a.iter().any(|fact| {
        fact.strip_prefix('!')
            .map_or_else(|| b.contains(&format!("!{fact}")), |name| b.contains(name))
    })
}
fn context_is_ancestor(parent: &str, child: &str) -> bool {
    if parent == child || parent == "app" {
        return true;
    }
    if child.strip_prefix(parent).is_some_and(|suffix| suffix.starts_with('.')) {
        return true;
    }
    // Reusable physical dialog controls can serve independently named semantic
    // surfaces. Their live paths explicitly include the shared adapter selector.
    if matches!(parent, "dialog.query" | "dialog.results" | "dialog.body") &&
        child
            .rsplit_once('.')
            .is_some_and(|(_, leaf)| parent.ends_with(&format!(".{leaf}")))
    {
        return true;
    }
    if matches!(parent, "details.query" | "details.body") &&
        child.rsplit_once('.').is_some_and(|(surface, leaf)| {
            matches!(
                surface,
                "readers" |
                    "read_by" |
                    "reactions" |
                    "reaction_info" |
                    "message_details" |
                    "room_details"
            ) && parent.ends_with(&format!(".{leaf}"))
        })
    {
        return true;
    }
    if parent == "dialog" &&
        matches!(
            child.split('.').next().unwrap_or(child),
            "help" |
                "palette" |
                "command_palette" |
                "room_picker" |
                "space_picker" |
                "message_actions" |
                "message_details" |
                "message_links" |
                "readers" |
                "read_by" |
                "reactions" |
                "reaction_info" |
                "reaction_picker" |
                "join_room" |
                "upload" |
                "verification" |
                "recovery" |
                "logout" |
                "image" |
                "video" |
                "gallery"
        )
    {
        return true;
    }
    let base = child.split('.').next().unwrap_or(child);
    match parent {
        "chat" => {
            matches!(
                base,
                "space_rail" |
                    "room_list" |
                    "room_search" |
                    "rooms" |
                    "timeline" |
                    "message" |
                    "message_actions" |
                    "composer" |
                    "composer.completion" |
                    "details" |
                    "room_details" |
                    "message_details" |
                    "read_by" |
                    "reaction_info"
            )
        },
        "timeline" => child == "message",
        "login" | "sign_in" => {
            matches!(
                child,
                "secret" |
                    "login.query" |
                    "login.methods" |
                    "login.accounts" |
                    "login.account_removal"
            )
        },
        "unlock" => matches!(child, "secret" | "unlock.secret"),
        _ => false,
    }
}
/// Semantic inheritance for adapter/provider validation, independent of instances.
pub fn context_inherits(child: &str, ancestor: &str) -> bool {
    context_is_ancestor(ancestor, child)
}

impl Generation {
    pub fn from_providers(registry: &Registry, providers: Vec<Provider>) -> Result<Self, String> {
        let mut rules = Vec::new();
        let mut removals = Vec::new();
        for provider in providers {
            for operation in provider.operations {
                match operation {
                    Operation::Add(mut rule) => {
                        rule.provider = provider.rank;
                        rule.source = provider.name.clone();
                        rules.push(rule);
                    },
                    Operation::Block(mut rule) => {
                        rule.provider = provider.rank;
                        rule.source = provider.name.clone();
                        rule.action = None;
                        rule.argument = Argument::None;
                        rules.push(rule);
                    },
                    Operation::Remove(mut removal) => {
                        removal.provider = provider.rank;
                        removals.push(removal);
                    },
                    Operation::Replace { mut removal, mut binding } => {
                        if removal.context != binding.context {
                            return Err(format!(
                                "{}: replacement context must match removal",
                                provider.name
                            ));
                        }
                        removal.provider = provider.rank;
                        binding.provider = provider.rank;
                        binding.source = provider.name.clone();
                        removals.push(removal);
                        rules.push(binding);
                    },
                }
            }
        }
        Self::compile(registry, rules, removals)
    }
    pub fn compile(
        registry: &Registry,
        rules: Vec<Rule>,
        removals: Vec<Removal>,
    ) -> Result<Self, String> {
        let parser = Keymap::<String>::new();
        let mut keys = Vec::new();
        for rule in &rules {
            if !CONTEXTS.contains(&rule.context.as_str()) {
                return Err(format!("{}: unknown context {}", rule.source, rule.context));
            }
            if rule.facts.iter().any(|fact| fact.is_empty() || fact == "!") ||
                contradictory(&rule.facts, &rule.facts)
            {
                return Err(format!("{}: contradictory or empty state condition", rule.source));
            }
            let sequence = parse_key(&parser, &rule.key, &rule.source)?;
            if sequence.iter().skip(1).any(|stroke| stroke == &Stroke::new("escape")) {
                return Err(format!(
                    "{}: plain Escape cancels pending input and cannot continue a chord",
                    rule.source
                ));
            }
            keys.push(sequence);
            if let Some(name) = &rule.action {
                let action = registry
                    .action(name)
                    .map_err(|error| format!("{}: {error}", rule.source))?;
                (action.validate)(&rule.argument)
                    .map_err(|error| format!("{}: {error}", rule.source))?;
            } else if rule.argument != Argument::None {
                return Err(format!("{}: a blocked key cannot have arguments", rule.source));
            }
        }
        for removal in &removals {
            if !CONTEXTS.contains(&removal.context.as_str()) {
                return Err(format!("{}: unknown removal context", removal.context));
            }
            registry
                .action(&removal.action)
                .map_err(|error| format!("{} removal: {error}", removal.context))?;
            if let Some(key) = &removal.key {
                parse_key(&parser, key, &format!("{} removal", removal.context))?;
            }
        }
        let candidate = Self {
            rules: rules.clone(),
            removals: removals.clone(),
            keys: keys.clone(),
        };
        for (index, a) in rules.iter().enumerate() {
            for (other, b) in rules.iter().enumerate().skip(index + 1) {
                // Neither duplicates nor prefixes can have different first strokes.
                if keys[index].first() != keys[other].first() {
                    continue;
                }
                if contradictory(&a.facts, &b.facts) {
                    continue;
                }
                let same_priority = a.context == b.context &&
                    a.provider == b.provider &&
                    a.capability.is_some() == b.capability.is_some() &&
                    a.facts.len() == b.facts.len();
                if keys[index] == keys[other] && same_priority {
                    return Err(format!(
                        "{} / {}: ambiguous equal-priority binding",
                        a.source, b.source
                    ));
                }
                // Context-path construction/removal resolution is needed only
                // for a genuine prefix pair, not every pair in a full UI union.
                if keys[index] == keys[other] ||
                    !(keys[index].starts_with(&keys[other]) ||
                        keys[other].starts_with(&keys[index]))
                {
                    continue;
                }
                let child = if context_is_ancestor(&a.context, &b.context) {
                    Some(b.context.as_str())
                } else if context_is_ancestor(&b.context, &a.context) {
                    Some(a.context.as_str())
                } else {
                    CONTEXTS.iter().copied().find(|child| {
                        context_is_ancestor(&a.context, child) &&
                            context_is_ancestor(&b.context, child)
                    })
                };
                let Some(child) = child else {
                    continue;
                };
                let mut overlap = Interaction {
                    path: CONTEXTS
                        .iter()
                        .filter(|context| context_is_ancestor(context, child))
                        .map(|context| (*context).to_owned())
                        .collect(),
                    ..Default::default()
                };
                overlap.path.sort_by(|a, b| {
                    if a == b {
                        std::cmp::Ordering::Equal
                    } else if context_is_ancestor(a, b) {
                        std::cmp::Ordering::Less
                    } else if context_is_ancestor(b, a) {
                        std::cmp::Ordering::Greater
                    } else {
                        a.cmp(b)
                    }
                });
                overlap
                    .capabilities
                    .extend(a.capability.iter().chain(b.capability.iter()).cloned());
                overlap.facts.extend(
                    a.facts
                        .iter()
                        .chain(b.facts.iter())
                        .filter(|fact| !fact.starts_with('!'))
                        .cloned(),
                );
                if !candidate.removed(a, &overlap) && !candidate.removed(b, &overlap) {
                    return Err(format!("{} / {}: sequence prefix conflict", a.source, b.source));
                }
            }
        }
        Ok(candidate)
    }
    fn applies(&self, rule: &Rule, origin: &Interaction) -> bool {
        origin.path.contains(&rule.context) &&
            rule.capability
                .as_ref()
                .is_none_or(|cap| origin.capabilities.contains(cap)) &&
            conditions_match(&rule.facts, &origin.facts)
    }
    fn removed(&self, rule: &Rule, origin: &Interaction) -> bool {
        let position = origin.path.iter().position(|part| part == &rule.context);
        self.removals.iter().any(|removal| {
            origin
                .path
                .iter()
                .position(|part| part == &removal.context)
                .zip(position)
                .is_some_and(|(local, parent)| {
                    local > parent || (local == parent && removal.provider > rule.provider)
                }) &&
                rule.action.as_ref() == Some(&removal.action) &&
                removal.key.as_ref().is_none_or(|key| parser_key_equal(key, &rule.key))
        })
    }
    pub fn effective<'a>(&'a self, origin: &Interaction) -> Vec<&'a Rule> {
        let mut rules: Vec<_> = self
            .rules
            .iter()
            .filter(|rule| self.applies(rule, origin) && !self.removed(rule, origin))
            .collect();
        rules.sort_by(|a, b| {
            self.precedence(b, origin)
                .cmp(&self.precedence(a, origin))
                .then_with(|| a.source.cmp(&b.source))
                .then_with(|| a.key.cmp(&b.key))
        });
        rules
    }
    fn precedence(&self, rule: &Rule, origin: &Interaction) -> (Option<usize>, bool, usize, u16) {
        (
            origin.path.iter().position(|context| context == &rule.context),
            rule.capability.is_none(),
            rule.facts.len(),
            rule.provider,
        )
    }
}
fn parser_key_equal(a: &str, b: &str) -> bool {
    let parser = Keymap::<String>::new();
    match (parse_key(&parser, a, "key"), parse_key(&parser, b, "key")) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindingStatus {
    Effective,
    Shadowed,
    Removed,
    ConditionMismatch,
    ContextMismatch,
}
#[derive(Clone, Debug)]
pub struct Inspection {
    pub rule: Rule,
    pub status: BindingStatus,
    pub available: Result<(), String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Dispatch {
    NoMatch,
    Pending,
    Consumed,
    Unavailable(String),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SequenceToken {
    generation: u64,
    sequence: u64,
}

/// A coordinator may exclude locally eligible rules shadowed by another native
/// adapter's layer. It must query immutable union state, never action availability.
pub type EligibilityFilter = Rc<dyn Fn(&Rule, &Interaction) -> bool>;

pub struct Keyboard {
    registry: Registry,
    generation: Generation,
    map: Keymap<String>,
    layers: Vec<Disposer>,
    _layout_fallback: Disposer,
    interaction: Option<Interaction>,
    eligibility: Option<EligibilityFilter>,
    installed_rules: Vec<Rule>,
    result: Rc<RefCell<Option<Result<(), String>>>>,
    deadline: Option<Instant>,
    generation_id: u64,
    sequence_id: u64,
}
impl Keyboard {
    pub fn new(registry: Registry, generation: Generation) -> Self {
        let map = Keymap::new();
        let layout_fallback = addons::base_layout_fallback(&map);
        Self {
            registry,
            generation,
            map,
            layers: Vec::new(),
            _layout_fallback: layout_fallback,
            interaction: None,
            eligibility: None,
            installed_rules: Vec::new(),
            result: Rc::new(RefCell::new(None)),
            deadline: None,
            generation_id: 1,
            sequence_id: 0,
        }
    }
    pub fn cancel_pending(&mut self) {
        self.map.clear_pending_sequence();
        self.deadline = None;
        self.sequence_id = self.sequence_id.wrapping_add(1);
    }
    pub fn pending_timer(&self) -> Option<(SequenceToken, Instant)> {
        self.deadline.map(|deadline| {
            (
                SequenceToken {
                    generation: self.generation_id,
                    sequence: self.sequence_id,
                },
                deadline,
            )
        })
    }
    /// Stale callbacks are harmless, including callbacks after successful activation.
    pub fn expire(&mut self, token: SequenceToken, now: Instant) {
        if self
            .pending_timer()
            .is_some_and(|(active, deadline)| active == token && now >= deadline)
        {
            self.cancel_pending();
        }
    }
    pub fn effective(&self, origin: &Interaction) -> Vec<&Rule> {
        self.generation.effective(origin)
    }
    pub fn set_eligibility_filter(&mut self, filter: EligibilityFilter) {
        self.eligibility = Some(filter);
        self.layers.clear();
        self.cancel_pending();
        self.interaction = None;
        self.installed_rules.clear();
    }
    fn eligible(&self, origin: &Interaction) -> Vec<&Rule> {
        self.generation
            .effective(origin)
            .into_iter()
            .filter(|rule| self.eligibility.as_ref().is_none_or(|filter| filter(rule, origin)))
            .collect()
    }
    pub fn inspect(&self, origin: &Interaction) -> Vec<Inspection> {
        let mut seen: Vec<Vec<Stroke>> = Vec::new();
        let effective = self.eligible(origin);
        let mut winner_keys = Vec::new();
        for rule in effective {
            let key = parse_key(&self.map, &rule.key, &rule.source).expect("validated key");
            if !seen.contains(&key) {
                seen.push(key);
                winner_keys.push(rule as *const Rule);
            }
        }
        self.generation
            .rules
            .iter()
            .map(|rule| {
                let status = if !origin.path.contains(&rule.context) {
                    BindingStatus::ContextMismatch
                } else if !self.generation.applies(rule, origin) {
                    BindingStatus::ConditionMismatch
                } else if self.generation.removed(rule, origin) {
                    BindingStatus::Removed
                } else if winner_keys.contains(&(rule as *const Rule)) {
                    BindingStatus::Effective
                } else {
                    BindingStatus::Shadowed
                };
                let available = rule.action.as_ref().map_or(Ok(()), |action| {
                    self.registry.availability(&Invocation {
                        action: action.clone(),
                        argument: rule.argument.clone(),
                        origin: origin.clone(),
                        target: origin.target.clone(),
                    })
                });
                Inspection { rule: rule.clone(), status, available }
            })
            .collect()
    }
    pub fn replace(&mut self, generation: Generation) {
        self.layers.clear();
        self.cancel_pending();
        self.interaction = None;
        self.installed_rules.clear();
        self.generation = generation;
        self.generation_id = self.generation_id.wrapping_add(1);
    }
    /// Validation completes before touching active engine/maps/discovery or pending input.
    pub fn replace_rules(
        &mut self,
        rules: Vec<Rule>,
        removals: Vec<Removal>,
    ) -> Result<(), String> {
        let generation = Generation::compile(&self.registry, rules, removals)?;
        self.replace(generation);
        Ok(())
    }
    /// Call on focus/account/entity changes, even when no keyboard event arrives.
    pub fn synchronize(&mut self, interaction: Interaction) {
        let effective = self.eligible(&interaction);
        if self.interaction.as_ref() == Some(&interaction) &&
            effective.len() == self.installed_rules.len() &&
            effective.iter().zip(&self.installed_rules).all(|(new, old)| *new == old)
        {
            return;
        }
        let rules = effective.into_iter().cloned().collect();
        self.layers.clear();
        self.cancel_pending();
        self.installed_rules = rules;
        for (index, rule) in self.installed_rules.iter().enumerate() {
            let invocation = Invocation {
                action: rule.action.clone().unwrap_or_default(),
                argument: rule.argument.clone(),
                origin: interaction.clone(),
                target: interaction.target.clone(),
            };
            let registry = self.registry.clone();
            let result = self.result.clone();
            let blocked = rule.action.is_none();
            let canonical = parse_key(&self.map, &rule.key, &rule.source).expect("validated key");
            let mut registrations = Vec::new();
            let key = if canonical.len() == 1 {
                Key::Stroke(canonical[0].clone())
            } else {
                // Textual punctuation sequences may look like token syntax. Name
                // each already validated stroke instead of reparsing its text.
                let mut sequence = String::new();
                for (part, stroke) in canonical.into_iter().enumerate() {
                    let token = format!("ode.binding.{index}.{part}");
                    registrations.push(self.map.register_token(&token, Key::Stroke(stroke)));
                    sequence.push('<');
                    sequence.push_str(&token);
                    sequence.push('>');
                }
                Key::Text(sequence)
            };
            let binding = Binding::new(key).run(move |_| {
                *result.borrow_mut() = Some(if blocked {
                    Ok(())
                } else {
                    registry.invoke(&invocation)
                });
            });
            registrations.push(
                self.map
                    .register_layer(Layer::new().priority(-(index as i32)).binding(binding)),
            );
            // Dispose the layer before its stroke tokens to avoid transient invalid maps.
            self.layers.push(Disposer::all(registrations));
        }
        self.interaction = Some(interaction);
    }
    pub fn dispatch(
        &mut self,
        event: &KeyEvent,
        interaction: Interaction,
        now: Instant,
    ) -> Dispatch {
        self.synchronize(interaction);
        if let Some((token, _)) = self.pending_timer() {
            self.expire(token, now);
        }
        if event.kind == KeyEventKind::Release {
            return Dispatch::NoMatch;
        }
        if event.kind == KeyEventKind::Repeat {
            if !self.map.pending_sequence().is_empty() {
                return Dispatch::Consumed;
            }
            // Repeats can repeat ordinary operations, but cannot begin a chord.
            let stroke = Stroke::from_event(event);
            let base = event.base_layout.filter(|base| {
                *base as u32 > 32 && *base as u32 != 127 &&
                    (matches!(event.code, opentui::input::KeyCode::Char(character) if !character.is_ascii()) || base.is_ascii_digit())
            }).map(|base| Stroke { name: base.to_ascii_lowercase().to_string(), ..stroke.clone() });
            if self.installed_rules.iter().any(|rule| {
                let key = parse_key(&self.map, &rule.key, &rule.source).expect("validated key");
                key.len() > 1 &&
                    (key.first() == Some(&stroke) ||
                        base.as_ref().is_some_and(|base| key.first() == Some(base)))
            }) {
                return Dispatch::Consumed;
            }
        }
        if event.matches("escape") && !self.map.pending_sequence().is_empty() {
            self.cancel_pending();
            return Dispatch::Consumed;
        }
        self.result.borrow_mut().take();
        let mut result = self.map.handle_key(event);
        // The mismatching event is fresh input; swallowed prefixes are never replayed.
        if result.reason == KeyReason::SequenceMiss {
            result = self.map.handle_key(event);
        }
        if result.reason == KeyReason::SequencePending {
            self.sequence_id = self.sequence_id.wrapping_add(1);
            self.deadline = Some(now + Duration::from_secs(1));
            return Dispatch::Pending;
        }
        self.deadline = None;
        match self.result.borrow_mut().take() {
            Some(Err(reason)) => Dispatch::Unavailable(reason),
            Some(Ok(())) => Dispatch::Consumed,
            None => Dispatch::NoMatch,
        }
    }
}

/// A complete candidate includes caller-owned native maps. Preparing it has no
/// effects. The runtime swaps native adapters and engine/discovery under one
/// exclusive borrow between input events, after every fallible operation finishes.
pub struct PreparedGeneration<A> {
    generation: Generation,
    native: A,
}
impl<A> PreparedGeneration<A> {
    pub fn compile(
        registry: &Registry,
        rules: Vec<Rule>,
        removals: Vec<Removal>,
        prepare_native: impl FnOnce(&Generation) -> Result<A, String>,
    ) -> Result<Self, String> {
        let generation = Generation::compile(registry, rules, removals)?;
        let native = prepare_native(&generation)?;
        Ok(Self { generation, native })
    }
}
pub struct Runtime<A> {
    pub keyboard: Keyboard,
    pub native: A,
}
impl<A> Runtime<A> {
    pub fn new(registry: Registry, prepared: PreparedGeneration<A>) -> Self {
        Self {
            keyboard: Keyboard::new(registry, prepared.generation),
            native: prepared.native,
        }
    }
    pub fn activate(&mut self, prepared: PreparedGeneration<A>) {
        self.keyboard.replace(prepared.generation);
        self.native = prepared.native;
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn rule(context: &str, key: &str, action: &str) -> Rule {
        Rule {
            context: context.into(),
            capability: None,
            facts: BTreeSet::new(),
            key: key.into(),
            action: Some(action.into()),
            argument: Argument::None,
            provider: 0,
            source: "test".into(),
        }
    }
    fn origin(instance: u64) -> Interaction {
        Interaction {
            path: vec!["app".into(), "message".into()],
            instance,
            ..Default::default()
        }
    }
    fn key(key: &str) -> KeyEvent {
        KeyEvent::from_shortcut(key).unwrap()
    }

    #[test]
    fn unavailable_winner_consumes_and_condition_mismatch_skips() {
        let registry = Registry::default();
        let _bad = registry
            .register("edit".into(), Action {
                title: "Edit".into(),
                validate: Rc::new(|_| Ok(())),
                available: Rc::new(|_| Err("Message cannot be edited".into())),
                invoke: Rc::new(|_| panic!("unavailable action executed")),
            })
            .unwrap();
        let count = Rc::new(RefCell::new(0));
        let calls = count.clone();
        let _good = registry
            .register("fallback".into(), Action {
                title: "Fallback".into(),
                validate: Rc::new(|_| Ok(())),
                available: Rc::new(|_| Ok(())),
                invoke: Rc::new(move |_| {
                    *calls.borrow_mut() += 1;
                    Ok(())
                }),
            })
            .unwrap();
        let mut local = rule("message", "x", "edit");
        let rules = vec![rule("app", "x", "fallback"), local.clone()];
        let generation = Generation::compile(&registry, rules, vec![]).unwrap();
        let mut keyboard = Keyboard::new(registry.clone(), generation);
        assert_eq!(
            keyboard.dispatch(&key("x"), origin(1), Instant::now()),
            Dispatch::Unavailable("Message cannot be edited".into())
        );
        assert_eq!(*count.borrow(), 0);
        local.facts.insert("editable".into());
        keyboard.replace(
            Generation::compile(&registry, vec![rule("app", "x", "fallback"), local], vec![])
                .unwrap(),
        );
        assert_eq!(keyboard.dispatch(&key("x"), origin(1), Instant::now()), Dispatch::Consumed);
        assert_eq!(*count.borrow(), 1);
    }

    #[test]
    fn sequence_identity_timeout_and_failed_replacement() {
        let registry = Registry::default();
        let registration = registry
            .register("first".into(), Action {
                title: "First".into(),
                validate: Rc::new(|_| Ok(())),
                available: Rc::new(|_| Ok(())),
                invoke: Rc::new(|_| Ok(())),
            })
            .unwrap();
        let generation =
            Generation::compile(&registry, vec![rule("message", "gg", "first")], vec![]).unwrap();
        let mut keyboard = Keyboard::new(registry.clone(), generation);
        let now = Instant::now();
        assert_eq!(keyboard.dispatch(&key("g"), origin(1), now), Dispatch::Pending);
        assert!(
            Generation::compile(&registry, vec![rule("message", "x", "missing")], vec![]).is_err()
        );
        assert_eq!(keyboard.dispatch(&key("g"), origin(1), now), Dispatch::Consumed);
        assert_eq!(keyboard.dispatch(&key("g"), origin(1), now), Dispatch::Pending);
        assert_eq!(keyboard.dispatch(&key("g"), origin(2), now), Dispatch::Pending);
        assert_eq!(
            keyboard.dispatch(&key("g"), origin(2), now + Duration::from_secs(2)),
            Dispatch::Pending
        );
        drop(registration);
        assert_eq!(
            keyboard.dispatch(&key("g"), origin(2), now + Duration::from_secs(2)),
            Dispatch::Unavailable("unknown action: first".into())
        );
    }

    #[test]
    fn removal_is_local_and_discovery_uses_its_argument() {
        let registry = Registry::default();
        let _registration = registry
            .register("next".into(), Action {
                title: "Next".into(),
                validate: Rc::new(|_| Ok(())),
                available: Rc::new(|_| Ok(())),
                invoke: Rc::new(|_| Ok(())),
            })
            .unwrap();
        let generation =
            Generation::compile(&registry, vec![rule("app", "j", "next")], vec![Removal {
                context: "message".into(),
                provider: 1,
                action: "next".into(),
                key: Some("j".into()),
            }])
            .unwrap();
        let captured = origin(1);
        assert!(generation.effective(&captured).is_empty());
        let sibling = Interaction {
            path: vec!["app".into(), "rooms".into()],
            ..origin(2)
        };
        assert_eq!(generation.effective(&sibling).len(), 1);
        assert!(generation.effective(&captured).is_empty());
    }
    #[test]
    fn actual_input_does_not_insert_or_fall_back_after_unavailable_selection() {
        use opentui::prelude::*;
        use opentui::testing::TestApp;
        let app = TestApp::new(40, 5);
        let input = Input::new(&app);
        app.root().add(&input);
        input.focus();
        let registry = Registry::default();
        let _registration = registry
            .register("edit".into(), Action {
                title: "Edit".into(),
                validate: Rc::new(|_| Ok(())),
                available: Rc::new(|_| Err("Editing unavailable".into())),
                invoke: Rc::new(|_| panic!("unavailable handler ran")),
            })
            .unwrap();
        let generation =
            Generation::compile(&registry, vec![rule("message", "x", "edit")], vec![]).unwrap();
        let mut keyboard = Keyboard::new(registry, generation);
        let failure = Rc::new(RefCell::new(None));
        let reported = failure.clone();
        app.on_key_capture(move |cx, event| {
            match keyboard.dispatch(event, origin(1), Instant::now()) {
                Dispatch::NoMatch => {},
                result => {
                    if let Dispatch::Unavailable(reason) = result {
                        *reported.borrow_mut() = Some(reason);
                    }
                    cx.prevent_default();
                    cx.stop_propagation();
                },
            }
        });
        app.press("x");
        assert_eq!(input.value(), "");
        assert_eq!(failure.borrow().as_deref(), Some("Editing unavailable"));
        app.press("y");
        assert_eq!(input.value(), "y");
    }
    #[test]
    fn extension_validates_arguments_and_disposal_invalidates_invocation() {
        let registry = Registry::default();
        let calls = Rc::new(RefCell::new(Vec::new()));
        let output = calls.clone();
        let registration = registry
            .register("extension.seek".into(), Action {
                title: "Seek".into(),
                validate: Rc::new(|argument| {
                    match argument {
                        Argument::Integer(seconds) if *seconds >= 0 => Ok(()),
                        _ => Err("Expected nonnegative seconds".into()),
                    }
                }),
                available: Rc::new(|_| Ok(())),
                invoke: Rc::new(move |invocation| {
                    output.borrow_mut().push(invocation.argument.clone());
                    Ok(())
                }),
            })
            .unwrap();
        assert_eq!(registry.actions(), vec![("extension.seek".into(), "Seek".into())]);
        let mut invocation = Invocation {
            action: "extension.seek".into(),
            argument: Argument::Text("bad".into()),
            origin: origin(1),
            target: None,
        };
        assert!(registry.invoke(&invocation).is_err());
        assert!(calls.borrow().is_empty());
        invocation.argument = Argument::Integer(10);
        registry.invoke(&invocation).unwrap();
        assert_eq!(*calls.borrow(), vec![Argument::Integer(10)]);
        drop(registration);
        assert!(registry.invoke(&invocation).is_err());
    }

    fn accepting_registry(name: &str) -> (Registry, Disposer) {
        let registry = Registry::default();
        let registration = registry
            .register(name.into(), Action {
                title: name.into(),
                validate: Rc::new(|_| Ok(())),
                available: Rc::new(|_| Ok(())),
                invoke: Rc::new(|_| Ok(())),
            })
            .unwrap();
        (registry, registration)
    }

    #[test]
    fn validates_finite_contexts_aliases_ambiguity_and_condition_exclusivity() {
        let (registry, _registration) = accepting_registry("action");
        assert!(
            Generation::compile(&registry, vec![rule("invented", "x", "action")], vec![]).is_err()
        );
        assert!(
            Generation::compile(
                &registry,
                vec![
                    rule("message", "enter", "action"),
                    rule("message", "return", "action")
                ],
                vec![]
            )
            .is_err()
        );
        let a = rule("message", "x", "action").condition("selected", true);
        let b = rule("message", "x", "action").condition("editable", true);
        assert!(Generation::compile(&registry, vec![a, b], vec![]).is_err());
        let a = rule("message", "x", "action").condition("failed", true);
        let b = rule("message", "x", "action").condition("failed", false);
        let generation = Generation::compile(&registry, vec![a, b], vec![]).unwrap();
        let mut origin = origin(1);
        assert!(generation.effective(&origin)[0].facts.contains("!failed"));
        origin.facts.insert("failed".into());
        assert!(generation.effective(&origin)[0].facts.contains("failed"));
        assert!(
            Generation::compile(
                &registry,
                vec![
                    rule("message", "g", "action"),
                    rule("message", "gg", "action")
                ],
                vec![]
            )
            .is_err()
        );
        // Separate input surfaces cannot produce a sequence prefix collision.
        assert!(
            Generation::compile(
                &registry,
                vec![
                    rule("composer", "g", "action"),
                    rule("room_picker.query", "gg", "action")
                ],
                vec![]
            )
            .is_ok()
        );
    }

    #[test]
    fn coherent_activation_retains_adapters_discovery_and_pending_on_failure() {
        let (registry, _registration) = accepting_registry("action");
        let prepared = PreparedGeneration::compile(
            &registry,
            vec![rule("message", "gg", "action")],
            vec![],
            |_| Ok(vec!["native-old"]),
        )
        .unwrap();
        let mut runtime = Runtime::new(registry.clone(), prepared);
        let now = Instant::now();
        assert_eq!(runtime.keyboard.dispatch(&key("g"), origin(1), now), Dispatch::Pending);
        let old_timer = runtime.keyboard.pending_timer().unwrap().0;
        let candidate = PreparedGeneration::<Vec<&str>>::compile(
            &registry,
            vec![rule("message", "x", "action")],
            vec![],
            |_| Err("native adapter cannot implement action".into()),
        );
        assert!(candidate.is_err());
        assert_eq!(runtime.native, vec!["native-old"]);
        assert_eq!(runtime.keyboard.effective(&origin(1))[0].key, "gg");
        assert_eq!(runtime.keyboard.dispatch(&key("g"), origin(1), now), Dispatch::Consumed);
        let prepared = PreparedGeneration::compile(
            &registry,
            vec![rule("message", "xx", "action")],
            vec![],
            |_| Ok(vec!["native-new"]),
        )
        .unwrap();
        runtime.activate(prepared);
        assert_eq!(runtime.native, vec!["native-new"]);
        assert_eq!(runtime.keyboard.effective(&origin(1))[0].key, "xx");
        assert!(runtime.keyboard.pending_timer().is_none());
        assert_eq!(runtime.keyboard.dispatch(&key("x"), origin(1), now), Dispatch::Pending);
        runtime.keyboard.expire(old_timer, now + Duration::from_secs(2));
        assert_eq!(runtime.keyboard.dispatch(&key("x"), origin(1), now), Dispatch::Consumed);
        assert!(
            PreparedGeneration::<Vec<&str>>::compile(
                &registry,
                vec![rule("message", "x", "missing")],
                vec![],
                |_| Ok(vec![])
            )
            .is_err()
        );
    }

    #[test]
    fn providers_remove_inherited_aliases_replace_locally_and_block() {
        let (registry, _registration) = accepting_registry("action");
        let providers = vec![
            Provider {
                name: "defaults".into(),
                rank: 0,
                operations: vec![Operation::Add(rule("app", "return", "action"))],
            },
            Provider {
                name: "user".into(),
                rank: 1,
                operations: vec![
                    Operation::Replace {
                        removal: Removal {
                            context: "message".into(),
                            provider: 0,
                            action: "action".into(),
                            key: Some("enter".into()),
                        },
                        binding: rule("message", "x", "action"),
                    },
                    Operation::Block(rule("message", "q", "action")),
                ],
            },
        ];
        let generation = Generation::from_providers(&registry, providers).unwrap();
        let effective = generation.effective(&origin(1));
        assert_eq!(effective.len(), 2);
        assert!(effective.iter().all(|rule| rule.key != "return"));
        let sibling = Interaction {
            path: vec!["app".into(), "room_list".into()],
            ..origin(2)
        };
        assert_eq!(generation.effective(&sibling)[0].key, "return");
        let mut keyboard = Keyboard::new(registry, generation);
        assert_eq!(keyboard.dispatch(&key("q"), origin(1), Instant::now()), Dispatch::Consumed);
        assert_eq!(
            keyboard
                .inspect(&origin(1))
                .iter()
                .filter(|row| row.status == BindingStatus::Removed)
                .count(),
            1
        );
    }

    #[test]
    fn releases_repeats_paste_and_identity_changes_never_advance_chords() {
        let (registry, _registration) = accepting_registry("action");
        let generation = Generation::compile(
            &registry,
            vec![
                rule("message", "gg", "action"),
                rule("message", "x", "action"),
            ],
            vec![],
        )
        .unwrap();
        let mut keyboard = Keyboard::new(registry, generation);
        let now = Instant::now();
        let mut event = key("g");
        event.kind = KeyEventKind::Repeat;
        assert_eq!(keyboard.dispatch(&event, origin(1), now), Dispatch::Consumed);
        assert!(keyboard.pending_timer().is_none());
        assert_eq!(keyboard.dispatch(&key("g"), origin(1), now), Dispatch::Pending);
        event.kind = KeyEventKind::Release;
        assert_eq!(keyboard.dispatch(&event, origin(2), now), Dispatch::NoMatch);
        assert!(keyboard.pending_timer().is_none());
        assert_eq!(keyboard.dispatch(&key("g"), origin(2), now), Dispatch::Pending);
        keyboard.cancel_pending(); // bracketed paste adapter entry
        assert_eq!(keyboard.dispatch(&key("g"), origin(2), now), Dispatch::Pending);
        let changed = Interaction { session: 2, ..origin(2) };
        keyboard.synchronize(changed.clone());
        assert_eq!(keyboard.dispatch(&key("g"), changed.clone(), now), Dispatch::Pending);
        assert_eq!(keyboard.dispatch(&key("escape"), changed.clone(), now), Dispatch::Consumed);
        assert_eq!(keyboard.dispatch(&key("g"), changed.clone(), now), Dispatch::Pending);
        // Mismatch starts a fresh eligible operation, never replaying 'g'.
        assert_eq!(keyboard.dispatch(&key("x"), changed, now), Dispatch::Consumed);
    }
    #[test]
    fn normalized_enter_executes_and_scoped_removal_allows_a_new_chord() {
        let (registry, _registration) = accepting_registry("action");
        let generation =
            Generation::compile(&registry, vec![rule("message", "enter", "action")], vec![])
                .unwrap();
        let mut keyboard = Keyboard::new(registry.clone(), generation);
        assert_eq!(keyboard.dispatch(&key("enter"), origin(1), Instant::now()), Dispatch::Consumed);
        let generation = Generation::compile(
            &registry,
            vec![rule("app", "g", "action"), rule("message", "gg", "action")],
            vec![Removal {
                context: "message".into(),
                provider: 1,
                action: "action".into(),
                key: Some("g".into()),
            }],
        );
        assert!(generation.is_ok());
    }
    #[test]
    fn vendored_layout_fallback_preserves_non_latin_shortcuts_without_rewriting_latin_layouts() {
        use opentui::input::{KeyCode, Modifiers};
        let (registry, _registration) = accepting_registry("action");
        let generation =
            Generation::compile(&registry, vec![rule("app", "ctrl+c", "action")], vec![]).unwrap();
        let mut keyboard = Keyboard::new(registry, generation);
        let korean = KeyEvent {
            base_layout: Some('c'),
            ..KeyEvent::new(KeyCode::Char('ㅊ'), Modifiers::CTRL)
        };
        assert_eq!(keyboard.dispatch(&korean, origin(1), Instant::now()), Dispatch::Consumed);
        let latin = KeyEvent {
            base_layout: Some('c'),
            ..KeyEvent::new(KeyCode::Char('j'), Modifiers::CTRL)
        };
        assert_eq!(keyboard.dispatch(&latin, origin(1), Instant::now()), Dispatch::NoMatch);
    }
    #[test]
    fn literal_angle_bracket_chord_is_never_reparsed_as_an_unknown_token() {
        let (registry, _registration) = accepting_registry("action");
        let generation =
            Generation::compile(&registry, vec![rule("message", "ltggt", "action")], vec![])
                .unwrap();
        let mut keyboard = Keyboard::new(registry, generation);
        let now = Instant::now();
        assert_eq!(keyboard.dispatch(&key("<"), origin(1), now), Dispatch::Pending);
        assert_eq!(keyboard.dispatch(&key("g"), origin(1), now), Dispatch::Pending);
        assert_eq!(keyboard.dispatch(&key(">"), origin(1), now), Dispatch::Consumed);
    }
    #[test]
    fn union_eligibility_excludes_shadowed_endpoint_without_resetting_an_unchanged_chord() {
        use std::cell::Cell;
        let (registry, _registration) = accepting_registry("action");
        let generation =
            Generation::compile(&registry, vec![rule("message", "gg", "action")], vec![]).unwrap();
        let mut keyboard = Keyboard::new(registry, generation);
        let allowed = Rc::new(Cell::new(true));
        let check = allowed.clone();
        keyboard.set_eligibility_filter(Rc::new(move |_, _| check.get()));
        let now = Instant::now();
        assert_eq!(keyboard.dispatch(&key("g"), origin(1), now), Dispatch::Pending);
        assert_eq!(keyboard.dispatch(&key("g"), origin(1), now), Dispatch::Consumed);
        allowed.set(false);
        assert_eq!(keyboard.dispatch(&key("g"), origin(1), now), Dispatch::NoMatch);
        allowed.set(true);
        assert_eq!(keyboard.dispatch(&key("g"), origin(1), now), Dispatch::Pending);
        allowed.set(false);
        keyboard.synchronize(origin(1));
        assert!(keyboard.pending_timer().is_none());
    }
    #[test]
    fn shared_native_contexts_inherit_and_prefix_checks_include_common_descendants() {
        assert!(context_inherits("room_picker.query", "dialog.query"));
        assert!(context_inherits("help.query", "dialog.query"));
        assert!(context_inherits("readers.query", "details.query"));
        assert!(context_inherits("reactions.body", "details.body"));
        let (registry, _registration) = accepting_registry("action");
        assert!(
            Generation::compile(
                &registry,
                vec![
                    rule("help", "g", "action"),
                    rule("dialog.query", "gg", "action")
                ],
                vec![]
            )
            .is_err()
        );
    }
    #[test]
    fn reserved_plain_escape_continuation_is_rejected_before_activation() {
        let (registry, _registration) = accepting_registry("action");
        let mut unreachable = rule("message", "gescape", "action");
        unreachable.source = "test provider reserved cancellation".into();
        let error = Generation::compile(&registry, vec![unreachable], vec![])
            .err()
            .expect("unreachable continuation must fail");
        assert!(error.contains("test provider reserved cancellation"));
        assert!(error.contains("Escape"));
        assert!(
            Generation::compile(&registry, vec![rule("message", "escape", "action")], vec![])
                .is_ok()
        );
        assert!(
            Generation::compile(&registry, vec![rule("message", "escapeg", "action")], vec![])
                .is_ok()
        );
        assert!(
            Generation::compile(
                &registry,
                vec![rule("message", "gshift+escape", "action")],
                vec![]
            )
            .is_ok()
        );
    }
}

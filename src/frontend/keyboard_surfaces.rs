//! Typed operation adapter for controls whose native mutation must run with a live Cx.
//! The registry selects an operation; the surface performs it synchronously, without
//! keeping widgets or sensitive values in a command closure.
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use opentui::app::{AppProxy, WeakApp};
use opentui::input::KeyEvent;
use opentui::keymap::Disposer;
use opentui::prelude::{
    App,
    EditorAction,
    Input,
    ScrollAction,
    ScrollBox,
    Select,
    SelectAction,
    Widget,
};
use opentui::widget::WeakWidget;

use super::keyboard::{self, Argument, Generation, Interaction, Removal, Rule};

#[path = "keyboard_arbitration.rs"]
mod arbitration;
pub(super) use arbitration::{begin_event, query_winners};

type CatalogueQuery = Box<dyn Fn(&Interaction) -> Option<Vec<Rule>>>;
type CatalogueAvailability = Box<dyn Fn(&keyboard::Invocation) -> Option<Result<(), String>>>;
type PrepareEndpoint =
    Box<dyn Fn(&[Rule], &[Removal]) -> Result<Option<Box<dyn FnOnce()>>, String>>;
struct CatalogueEntry {
    query: CatalogueQuery,
    availability: CatalogueAvailability,
    app_instance: Rc<Cell<u64>>,
    active_app_instance: Rc<Cell<u64>>,
    admitted: Rc<Cell<bool>>,
    rejected: Rc<RefCell<Option<String>>>,
    live: Box<dyn Fn() -> bool>,
    prepare: PrepareEndpoint,
    actions: BTreeSet<String>,
    contexts: BTreeSet<String>,
    action_contexts: BTreeMap<String, BTreeSet<String>>,
    target: Rc<RefCell<Option<(u32, WeakWidget)>>>,
    active_target: Rc<RefCell<Option<(u32, WeakWidget)>>>,
    defaults: Vec<Rule>,
    cancel: Box<dyn Fn()>,
}

fn supported_context(context: &str, bases: &BTreeSet<String>) -> bool {
    bases.iter().any(|base| keyboard::context_inherits(context, base))
}
fn supports_operation(rule: &Rule, bases: &BTreeSet<String>, targeted: bool) -> bool {
    if !supported_context(&rule.context, bases) {
        return false;
    }
    // A generic button declaration does not imply that an editor or another
    // focused native control knows how to activate it. An explicit capability
    // guard makes that binding participate only on an actual activatable target.
    !(targeted &&
        rule.action.as_deref() == Some("control.activate") &&
        bases.len() == 1 &&
        bases.contains("app")) ||
        rule.capability.as_deref() == Some("activatable")
}

#[derive(Clone, Default)]
struct ProviderState {
    rules: Vec<Rule>,
    removals: Vec<Removal>,
    allow_inactive: bool,
    auxiliary: Option<Generation>,
}
thread_local! {
    static CATALOGUE: RefCell<Vec<CatalogueEntry>> = const { RefCell::new(Vec::new()) };
    static PROVIDERS: RefCell<ProviderState> = RefCell::new(ProviderState::default());
    static TOPOLOGY: Cell<u64> = const { Cell::new(0) };
    static VALIDATED_TOPOLOGY: Cell<u64> = const { Cell::new(u64::MAX) };
    static ACTIVE_READY: Cell<bool> = const { Cell::new(false) };
    static SUBSCRIBERS: RefCell<Vec<(std::rc::Weak<AppProxy>, WeakApp)>> = const { RefCell::new(Vec::new()) };
}

/// Published only after the complete generation commits successfully.
#[derive(Clone, Copy)]
pub(super) struct GenerationChanged;

#[derive(Clone)]
pub(super) struct GenerationRejected(pub String);

fn publish_rejection(reason: String) {
    SUBSCRIBERS.with(|subscribers| {
        subscribers.borrow_mut().retain(|(token, app)| {
            if token.upgrade().is_none() {
                return false;
            }
            let Some(app) = app.upgrade() else {
                return false;
            };
            app.defer_message(GenerationRejected(reason.clone()));
            true
        });
    });
}

/// Retain the returned token for the UI session's subscription lifetime.
pub(super) fn subscribe_generation(app: &App) -> Rc<AppProxy> {
    let token = Rc::new(app.proxy());
    SUBSCRIBERS.with(|subscribers| {
        subscribers.borrow_mut().push((Rc::downgrade(&token), app.downgrade()))
    });
    token
}

fn publish_generation() {
    SUBSCRIBERS.with(|subscribers| {
        subscribers.borrow_mut().retain(|(token, app)| {
            if token.upgrade().is_none() {
                return false;
            }
            let Some(app) = app.upgrade() else {
                return false;
            };
            // UI-local deferred delivery cannot be lost to a full proxy mailbox and
            // runs after all map/discovery commits and the current callback complete.
            app.defer_message(GenerationChanged);
            true
        })
    });
}

/// Every candidate is compiled before any runtime or discovery entry changes.
/// Strong references in prepared commits retain their exact registration lifetime.
pub(super) struct PreparedSurfaces {
    commits: Vec<Box<dyn FnOnce()>>,
    providers: ProviderState,
    topology: u64,
    include_rejected: bool,
}
impl PreparedSurfaces {
    pub fn activate(self) -> Result<(), String> {
        if self.topology != TOPOLOGY.with(Cell::get) {
            // Revalidate new/disposed registrations before changing any map.
            return prepare_with(
                &self.providers.rules,
                &self.providers.removals,
                self.include_rejected,
                self.providers.allow_inactive,
            )?
            .activate();
        }
        for commit in self.commits {
            commit();
        }
        PROVIDERS.with(|providers| *providers.borrow_mut() = self.providers);
        VALIDATED_TOPOLOGY.with(|revision| revision.set(self.topology));
        ACTIVE_READY.with(|ready| ready.set(true));
        arbitration::cancel_pending();
        publish_generation();
        Ok(())
    }
}

pub(super) fn activate_current() -> Result<(), String> {
    let current = PROVIDERS.with(|providers| providers.borrow().clone());
    prepare_with(&current.rules, &current.removals, true, current.allow_inactive)?.activate()
}

pub(super) fn ensure_current() -> Result<(), String> {
    if TOPOLOGY.with(Cell::get) == VALIDATED_TOPOLOGY.with(Cell::get) {
        Ok(())
    } else {
        let current = PROVIDERS.with(|providers| providers.borrow().clone());
        let candidate =
            prepare_with(&current.rules, &current.removals, false, current.allow_inactive)
                .and_then(PreparedSurfaces::activate);
        match candidate {
            Ok(()) => Ok(()),
            Err(reason)
                if ACTIVE_READY.with(Cell::get) &&
                    CATALOGUE.with(|catalogue| {
                        catalogue
                            .borrow()
                            .iter()
                            .any(|entry| entry.admitted.get() && (entry.live)())
                    }) =>
            {
                // Late registrations are candidates, never part of the last valid
                // generation until admission succeeds. Preserve its maps/prefix.
                CATALOGUE.with(|catalogue| {
                    for entry in catalogue.borrow().iter() {
                        if !entry.admitted.get() {
                            *entry.rejected.borrow_mut() = Some(reason.clone());
                        } else {
                            entry.app_instance.set(entry.active_app_instance.get());
                            *entry.target.borrow_mut() = entry.active_target.borrow().clone();
                        }
                    }
                });
                VALIDATED_TOPOLOGY.with(|validated| validated.set(TOPOLOGY.with(Cell::get)));
                publish_rejection(reason);
                Ok(())
            },
            Err(reason) => Err(reason),
        }
    }
}

fn supports_entry_rule(entry: &CatalogueEntry, rule: &Rule) -> bool {
    match &rule.action {
        Some(action) => {
            entry.action_contexts.get(action).is_some_and(|bases| {
                supports_operation(rule, bases, entry.target.borrow().is_some())
            })
        },
        None => supported_context(&rule.context, &entry.contexts),
    }
}

fn validate_scope(
    entries: &[&CatalogueEntry],
    rules: &[Rule],
    removals: &[Removal],
) -> Result<(), String> {
    let union = keyboard::Registry::default();
    let mut registrations = Vec::new();
    let names: BTreeSet<_> =
        entries.iter().flat_map(|entry| entry.actions.iter().cloned()).collect();
    for name in &names {
        registrations.push(union.register(name.clone(), keyboard::Action {
            title: name.clone(),
            validate: Rc::new(|_| Ok(())),
            available: Rc::new(|_| Ok(())),
            invoke: Rc::new(|_| Ok(())),
        })?);
    }
    let mut defaults = BTreeMap::new();
    for rule in entries.iter().flat_map(|entry| &entry.defaults) {
        let canonical = format!("{:?}", keyboard::canonical_key(&rule.key)?);
        let identity = (
            rule.context.clone(),
            rule.capability.clone(),
            rule.explicit,
            rule.facts.clone(),
            rule.provider,
            canonical,
            rule.action.clone(),
            format!("{:?}", (rule.argument.clone(), rule.count)),
        );
        defaults.entry(identity).or_insert_with(|| rule.clone());
    }
    let mut candidate: Vec<_> = defaults.into_values().collect();
    candidate.extend(
        rules
            .iter()
            .filter(|rule| entries.iter().any(|entry| supports_entry_rule(entry, rule)))
            .cloned(),
    );
    let removals = removals
        .iter()
        .filter(|removal| removal.action.as_ref().is_none_or(|action| names.contains(action)))
        .cloned()
        .collect();
    Generation::compile(&union, candidate, removals)?;
    Ok(())
}

#[cfg(test)]
pub(super) fn prepare_all(
    rules: &[Rule],
    removals: &[Removal],
) -> Result<PreparedSurfaces, String> {
    prepare_with(rules, removals, true, false)
}

/// The complete program has already passed the format-independent public catalogue.
/// Its inactive rules remain stored for later surface admission.
pub(super) fn prepare_configuration(
    configuration: &crate::keyboard_config::Compiled,
) -> Result<PreparedSurfaces, String> {
    prepare_with(configuration.rules(), configuration.removals(), true, true)
}

fn trusted_generation(rules: &[Rule], removals: &[Removal]) -> Result<Generation, String> {
    let registry = keyboard::Registry::default();
    let names: BTreeSet<_> = rules
        .iter()
        .filter_map(|rule| rule.action.clone())
        .chain(removals.iter().filter_map(|removal| removal.action.clone()))
        .collect();
    let mut registrations = Vec::new();
    for name in names {
        registrations.push(registry.register(name.clone(), keyboard::Action {
            title: name,
            // Static configuration metadata already validated each invocation.
            validate: Rc::new(|_| Ok(())),
            available: Rc::new(|_| Ok(())),
            invoke: Rc::new(|_| Ok(())),
        })?);
    }
    Generation::compile(&registry, rules.to_vec(), removals.to_vec())
}

fn prepare_with(
    rules: &[Rule],
    removals: &[Removal],
    include_rejected: bool,
    allow_inactive: bool,
) -> Result<PreparedSurfaces, String> {
    let auxiliary = allow_inactive.then(|| trusted_generation(rules, removals)).transpose()?;
    CATALOGUE.with(|catalogue| {
        let mut catalogue = catalogue.borrow_mut();
        let previous = catalogue.len();
        catalogue.retain(|entry| (entry.live)());
        if catalogue.len() != previous {
            TOPOLOGY.with(|revision| revision.set(revision.get().wrapping_add(1)));
        }
        let entries: Vec<_> = catalogue
            .iter()
            .filter(|entry| include_rejected || entry.rejected.borrow().is_none())
            .collect();
        for rule in rules {
            let supported = entries.iter().any(|entry| {
                match &rule.action {
                    Some(action) => {
                        entry.action_contexts.get(action).is_some_and(|bases| {
                            supports_operation(rule, bases, entry.target.borrow().is_some())
                        })
                    },
                    None => supported_context(&rule.context, &entry.contexts),
                }
            });
            if !supported && !allow_inactive {
                return Err(format!("{}: unsupported action/context binding", rule.source));
            }
        }
        for removal in removals {
            if !allow_inactive &&
                removal.action.as_ref().is_some_and(|action| {
                    !entries.iter().any(|entry| entry.actions.contains(action))
                })
            {
                return Err(format!("{}: unknown action {:?}", removal.context, removal.action));
            }
        }
        // Apps have disjoint interaction lifetimes. Validate each native scope
        // with wildcard extension registrations, then commit all scopes together.
        let mut scopes: BTreeSet<_> = entries
            .iter()
            .map(|entry| entry.app_instance.get())
            .filter(|scope| *scope != 0)
            .collect();
        if scopes.is_empty() {
            scopes.insert(0);
        }
        for scope in scopes {
            let scoped_entries: Vec<_> = entries
                .iter()
                .copied()
                .filter(|entry| entry.app_instance.get() == 0 || entry.app_instance.get() == scope)
                .collect();
            validate_scope(&scoped_entries, rules, removals)?;
        }
        let mut commits = Vec::new();
        for entry in &entries {
            if let Some(commit) = (entry.prepare)(rules, removals)? {
                let admitted = entry.admitted.clone();
                let rejected = entry.rejected.clone();
                let active_scope = entry.active_app_instance.clone();
                let scope = entry.app_instance.get();
                let active_target = entry.active_target.clone();
                let target = entry.target.borrow().clone();
                commits.push(Box::new(move || {
                    commit();
                    active_scope.set(scope);
                    *active_target.borrow_mut() = target;
                    admitted.set(true);
                    rejected.borrow_mut().take();
                }) as Box<dyn FnOnce()>);
            }
        }
        Ok(PreparedSurfaces {
            commits,
            providers: ProviderState {
                rules: rules.to_vec(),
                removals: removals.to_vec(),
                allow_inactive,
                auxiliary,
            },
            topology: TOPOLOGY.with(Cell::get),
            include_rejected,
        })
    })
}

pub(super) fn registered_actions() -> BTreeSet<String> {
    CATALOGUE.with(|catalogue| {
        catalogue
            .borrow()
            .iter()
            .filter(|entry| entry.admitted.get() && (entry.live)())
            .flat_map(|entry| entry.actions.iter().cloned())
            .collect()
    })
}

/// Cancel input across every live adapter when the application replaces an
/// account/entity under surviving controls, without changing semantic selectors.
pub(super) fn cancel_all_pending() {
    arbitration::cancel_pending();
    CATALOGUE.with(|catalogue| {
        for entry in catalogue.borrow().iter() {
            (entry.cancel)();
        }
    });
}

fn scope_matches(scope: u64, origin: &Interaction) -> bool {
    scope == 0 || origin.app_instance == 0 || scope == origin.app_instance
}

fn adapter_rank(entry: &CatalogueEntry, invocation: &keyboard::Invocation) -> Option<usize> {
    if !entry.admitted.get() ||
        !(entry.live)() ||
        !scope_matches(entry.active_app_instance.get(), &invocation.origin)
    {
        return None;
    }
    action_context_rank(&entry.action_contexts, &entry.active_target.borrow(), invocation)
}

fn action_context_rank(
    contexts: &BTreeMap<String, BTreeSet<String>>,
    target: &Option<(u32, WeakWidget)>,
    invocation: &keyboard::Invocation,
) -> Option<usize> {
    if target
        .as_ref()
        .is_some_and(|(id, _)| invocation.origin.instance as u32 != *id)
    {
        return None;
    }
    let contexts = contexts.get(&invocation.action)?;
    invocation
        .origin
        .path
        .iter()
        .enumerate()
        .filter(|(_, context)| contexts.contains(*context))
        .map(|(depth, _)| depth)
        .max()
}

fn best_adapter_rank(invocation: &keyboard::Invocation) -> Option<usize> {
    CATALOGUE.with(|catalogue| {
        catalogue
            .borrow()
            .iter()
            .filter_map(|entry| adapter_rank(entry, invocation))
            .max()
    })
}

/// Availability is checked only after the union selects its winning binding.
/// Select the most specific implementation of that same named action first;
/// coarse implementations must not hide a specific control's unavailable reason.
pub(super) fn invocation_availability(invocation: &keyboard::Invocation) -> Result<(), String> {
    CATALOGUE.with(|catalogue| {
        let catalogue = catalogue.borrow();
        let rank = catalogue.iter().filter_map(|entry| adapter_rank(entry, invocation)).max();
        let mut reason = None;
        for entry in catalogue.iter().filter(|entry| {
            let semantic = entry.action_contexts.get(&invocation.action).is_some_and(|contexts| {
                invocation.origin.path.iter().any(|context| contexts.contains(context))
            });
            semantic &&
                entry.admitted.get() &&
                (entry.live)() &&
                scope_matches(entry.active_app_instance.get(), &invocation.origin) &&
                rank.is_none_or(|rank| adapter_rank(entry, invocation) == Some(rank))
        }) {
            match (entry.availability)(invocation) {
                Some(Ok(())) if rank.is_some() => return Ok(()),
                Some(Ok(())) => {},
                Some(Err(error)) if reason.is_none() => reason = Some(error),
                Some(Err(_)) | None => {},
            }
        }
        Err(reason.unwrap_or_else(|| {
            format!("Action {} is unavailable in the current interaction.", invocation.action)
        }))
    })
}

/// Query captured origin descriptors against all live surface generations. Weak
/// catalogue entries neither retain controls nor survive disposed UI sessions.
pub(super) fn query_all(origin: &Interaction) -> Vec<Rule> {
    ensure_current().expect("the complete binding generation must validate before discovery");
    CATALOGUE.with(|catalogue| {
        let mut rules = BTreeMap::new();
        catalogue.borrow_mut().retain(|entry| {
            if !(entry.live)() {
                return false;
            }
            if !entry.admitted.get() {
                return true;
            }
            let Some(effective) = (entry.query)(origin) else {
                return false;
            };
            for rule in effective {
                let identity = (
                    rule.context.clone(),
                    rule.key.clone(),
                    rule.action.clone(),
                    rule.explicit,
                    rule.facts.clone(),
                    rule.provider,
                );
                rules.entry(identity).or_insert(rule);
            }
            true
        });
        PROVIDERS.with(|providers| {
            if let Some(auxiliary) = &providers.borrow().auxiliary {
                for rule in auxiliary.effective(origin) {
                    let identity = (
                        rule.context.clone(),
                        rule.key.clone(),
                        rule.action.clone(),
                        rule.explicit,
                        rule.facts.clone(),
                        rule.provider,
                    );
                    rules.entry(identity).or_insert_with(|| rule.clone());
                }
            }
        });
        rules.into_values().collect()
    })
}

pub(super) struct BindingSpec<A> {
    pub context: &'static str,
    pub action: String,
    pub key: Option<String>,
    pub operation: A,
    pub facts: BTreeSet<String>,
    pub provider: u16,
    pub capability: Option<String>,
}
impl<A> BindingSpec<A> {
    pub fn new(
        context: &'static str,
        action: impl Into<String>,
        key: impl Into<String>,
        operation: A,
    ) -> Self {
        Self {
            context,
            action: action.into(),
            key: Some(key.into()),
            operation,
            facts: BTreeSet::new(),
            provider: 0,
            capability: None,
        }
    }
    pub fn unbound(context: &'static str, action: impl Into<String>, operation: A) -> Self {
        Self {
            context,
            action: action.into(),
            key: None,
            operation,
            facts: BTreeSet::new(),
            provider: 0,
            capability: None,
        }
    }

    pub fn capability(mut self, capability: impl Into<String>) -> Self {
        self.capability = Some(capability.into());
        self
    }

    pub fn provider(mut self, provider: u16) -> Self {
        self.provider = provider;
        self
    }

    pub fn when(mut self, fact: impl Into<String>) -> Self {
        self.facts.insert(fact.into());
        self
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Selection<A> {
    Action(A),
    Pending,
    Blocked,
    Unavailable(String),
    NoMatch,
}
impl<A> Selection<A> {
    pub fn consumed(&self) -> bool {
        !matches!(self, Self::NoMatch)
    }
}

type OperationAvailability<A> = Rc<dyn Fn(&A, &keyboard::Invocation) -> Result<(), String>>;
type ArgumentResolver<A> = Rc<dyn Fn(&Argument) -> Result<A, String>>;
type ArgumentResolvers<A> = Rc<RefCell<BTreeMap<String, ArgumentResolver<A>>>>;

fn resolve_operation<A: Clone>(
    operations: &BTreeMap<String, A>,
    resolvers: &ArgumentResolvers<A>,
    action: &str,
    invocation: &keyboard::Invocation,
) -> Result<A, String> {
    let operation = invocation
        .origin
        .path
        .iter()
        .rev()
        .find_map(|context| operations.get(context))
        .ok_or_else(|| "The originating control is no longer available.".to_owned())?;
    let resolver = resolvers.borrow().get(action).cloned();
    if let Some(resolve) = resolver {
        resolve(&invocation.argument)
    } else if let Some(signature) = crate::keyboard_config::navigation_signature(action) {
        signature.validate(&invocation.argument)?;
        Ok(operation.clone())
    } else if invocation.argument == Argument::None {
        Ok(operation.clone())
    } else {
        Err("This operation takes no arguments".into())
    }
}

struct Inner<A> {
    keyboard: keyboard::Keyboard,
    registry: keyboard::Registry,
    selected: Rc<RefCell<Option<A>>>,
    defaults: Vec<Rule>,
    availability: Rc<RefCell<OperationAvailability<A>>>,
    app_instance: Rc<Cell<u64>>,
    active_app_instance: Rc<Cell<u64>>,
    admitted: Rc<Cell<bool>>,
    rejected: Rc<RefCell<Option<String>>>,
    arguments: ArgumentResolvers<A>,
    action_contexts: BTreeMap<String, BTreeSet<String>>,
    contexts: BTreeSet<String>,
    target: Rc<RefCell<Option<(u32, WeakWidget)>>>,
    active_target: Rc<RefCell<Option<(u32, WeakWidget)>>>,
    _registrations: Vec<Disposer>,
}
#[derive(Clone)]
pub(super) struct SurfaceBindings<A>(Rc<RefCell<Inner<A>>>);

impl<A: Clone + 'static> SurfaceBindings<A> {
    pub fn new(specs: impl IntoIterator<Item = BindingSpec<A>>) -> Self {
        let registry = keyboard::Registry::default();
        let selected = Rc::new(RefCell::new(None));
        let target: Rc<RefCell<Option<(u32, WeakWidget)>>> = Rc::new(RefCell::new(None));
        let app_instance = Rc::new(Cell::new(0));
        let active_app_instance = Rc::new(Cell::new(0));
        let active_target: Rc<RefCell<Option<(u32, WeakWidget)>>> = Rc::new(RefCell::new(None));
        let admitted = Rc::new(Cell::new(false));
        let rejected: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let availability: Rc<RefCell<OperationAvailability<A>>> =
            Rc::new(RefCell::new(Rc::new(|_, _| Ok(()))));
        let arguments: ArgumentResolvers<A> = Rc::new(RefCell::new(BTreeMap::new()));
        let mut operations: BTreeMap<String, BTreeMap<String, A>> = BTreeMap::new();
        let mut registrations = Vec::new();
        let mut rules = Vec::new();
        let mut declared_contexts = BTreeSet::new();
        let mut declared_actions: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for spec in specs {
            declared_contexts.insert(spec.context.to_owned());
            declared_actions
                .entry(spec.action.clone())
                .or_default()
                .insert(spec.context.to_owned());
            operations
                .entry(spec.action.clone())
                .or_default()
                .entry(spec.context.into())
                .or_insert(spec.operation);
            if let Some(key) = spec.key {
                rules.push(Rule {
                    context: spec.context.into(),
                    capability: spec.capability,
                    explicit: false,
                    facts: spec.facts,
                    key,
                    action: Some(spec.action.clone()),
                    argument: Argument::None,
                    count: crate::keyboard_config::navigation_count(
                        &spec.action,
                        spec.context,
                        &Argument::None,
                    ),
                    provider: spec.provider,
                    source: format!("Rust defaults: {}", spec.action),
                });
            }
        }
        for (action, operations) in operations {
            let output = selected.clone();
            let operations = Rc::new(operations);
            let availability_operations = operations.clone();
            let check = availability.clone();
            let invocation_target = active_target.clone();
            let invocation_app = active_app_instance.clone();
            let validation_name = action.clone();
            let validation_arguments = arguments.clone();
            let availability_name = action.clone();
            let availability_arguments = arguments.clone();
            let invocation_name = action.clone();
            let invocation_arguments = arguments.clone();
            registrations.push(
                registry
                    .register(action.clone(), keyboard::Action {
                        title: action,
                        validate: Rc::new(move |argument| {
                            let resolver =
                                validation_arguments.borrow().get(&validation_name).cloned();
                            if let Some(resolve) = resolver {
                                return resolve(argument).map(|_| ());
                            }
                            if let Some(signature) =
                                crate::keyboard_config::navigation_signature(&validation_name)
                            {
                                return signature.validate(argument);
                            }
                            if *argument == Argument::None {
                                Ok(())
                            } else {
                                Err("This operation takes no arguments".into())
                            }
                        }),
                        available: Rc::new(move |invocation| {
                            if !scope_matches(invocation_app.get(), &invocation.origin) {
                                return Err(
                                    "The originating application is no longer available.".into()
                                );
                            }
                            if let Some((id, weak)) = &*invocation_target.borrow() &&
                                (weak.upgrade().is_none_or(|control| {
                                    !control.is_shown() || !control.is_focusable()
                                }) || invocation.origin.instance as u32 != *id)
                            {
                                return Err(
                                    "The originating control is no longer available.".into()
                                );
                            }
                            let operation = resolve_operation(
                                &availability_operations,
                                &availability_arguments,
                                &availability_name,
                                invocation,
                            )?;
                            (check.borrow())(&operation, invocation)
                        }),
                        invoke: Rc::new(move |invocation| {
                            let operation = resolve_operation(
                                &operations,
                                &invocation_arguments,
                                &invocation_name,
                                invocation,
                            )?;
                            *output.borrow_mut() = Some(operation);
                            Ok(())
                        }),
                    })
                    .expect("surface actions must be unique"),
            );
        }
        let defaults = rules.clone();
        let generation =
            Generation::compile(&registry, rules, vec![]).expect("surface defaults must validate");
        let inner = Rc::new(RefCell::new(Inner {
            keyboard: keyboard::Keyboard::new(registry.clone(), generation),
            registry,
            selected,
            defaults,
            availability,
            app_instance,
            active_app_instance,
            admitted,
            rejected,
            arguments,
            action_contexts: declared_actions.clone(),
            contexts: declared_contexts.clone(),
            target,
            active_target,
            _registrations: registrations,
        }));
        let actions: BTreeSet<_> = inner
            .borrow()
            .registry
            .actions()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let contexts = declared_contexts;
        let action_contexts = declared_actions;
        let weak = Rc::downgrade(&inner);
        let query = Box::new(move |origin: &Interaction| {
            let inner = weak.upgrade()?;
            let active = inner.borrow();
            if !scope_matches(active.active_app_instance.get(), origin) {
                return Some(Vec::new());
            }
            let target_matches =
                active.active_target.borrow().as_ref().is_none_or(|(id, weak)| {
                    weak.upgrade().is_some() && origin.instance as u32 == *id
                });
            let rules = active
                .keyboard
                .effective(origin)
                .into_iter()
                .filter(|rule| {
                    // Physical-control defaults are eligible only at their native
                    // focus. Explicit semantic provider rules still select first;
                    // a missing/incompatible target is explained after selection.
                    target_matches || !active.defaults.iter().any(|default| default == *rule)
                })
                .cloned()
                .collect();
            Some(rules)
        });
        let weak = Rc::downgrade(&inner);
        let catalogue_availability = Box::new(move |invocation: &keyboard::Invocation| {
            let inner = weak.upgrade()?;
            let result = inner.borrow().registry.availability(invocation);
            Some(result)
        });
        let weak = Rc::downgrade(&inner);
        let prepare: PrepareEndpoint = Box::new(move |rules, removals| {
            let Some(inner) = weak.upgrade() else {
                return Ok(None);
            };
            let candidate = {
                let active = inner.borrow();
                let actions: BTreeSet<_> =
                    active.registry.actions().into_iter().map(|(name, _)| name).collect();
                let action_contexts = &active.action_contexts;
                let contexts = &active.contexts;
                let mut candidate = active.defaults.clone();
                candidate.extend(
                    rules
                        .iter()
                        .filter(|rule| {
                            match &rule.action {
                                Some(action) => {
                                    action_contexts.get(action).is_some_and(|bases| {
                                        supports_operation(
                                            rule,
                                            bases,
                                            active.target.borrow().is_some(),
                                        )
                                    })
                                },
                                None => supported_context(&rule.context, contexts),
                            }
                        })
                        .cloned(),
                );
                let removals = removals
                    .iter()
                    .filter(|removal| {
                        removal.action.as_ref().is_none_or(|action| actions.contains(action))
                    })
                    .cloned()
                    .collect();
                Generation::compile(&active.registry, candidate, removals)?
            };
            Ok(Some(Box::new(move || inner.borrow_mut().keyboard.replace(candidate))))
        });
        // Registration makes the complete union dirty. Providers are composed
        // by the next coherent gate, after callers install argument adapters.
        let weak = Rc::downgrade(&inner);
        let cancel = Box::new(move || {
            if let Some(inner) = weak.upgrade() {
                inner.borrow_mut().keyboard.cancel_pending();
            }
        });
        let weak = Rc::downgrade(&inner);
        let live = Box::new(move || weak.upgrade().is_some());
        CATALOGUE.with(|catalogue| {
            catalogue.borrow_mut().push(CatalogueEntry {
                query,
                availability: catalogue_availability,
                app_instance: inner.borrow().app_instance.clone(),
                active_app_instance: inner.borrow().active_app_instance.clone(),
                admitted: inner.borrow().admitted.clone(),
                rejected: inner.borrow().rejected.clone(),
                live,
                prepare,
                actions,
                contexts,
                action_contexts,
                target: inner.borrow().target.clone(),
                active_target: inner.borrow().active_target.clone(),
                defaults: inner.borrow().defaults.clone(),
                cancel,
            })
        });
        TOPOLOGY.with(|revision| revision.set(revision.get().wrapping_add(1)));
        Self(inner)
    }

    /// Exact native-control lifetime is separate from its semantic selectors.
    /// Scope registrations to one native App lifetime. Zero is a deliberate
    /// wildcard for renderer-free/global extension registrations.
    pub fn set_app_instance(&self, app_instance: u64) {
        let scope = self.0.borrow().app_instance.clone();
        if scope.replace(app_instance) != app_instance {
            self.0.borrow().rejected.borrow_mut().take();
            TOPOLOGY.with(|revision| revision.set(revision.get().wrapping_add(1)));
        }
    }

    pub fn set_target(&self, target: WeakWidget) {
        if let Some(control) = target.upgrade() {
            let inner = self.0.borrow();
            *inner.target.borrow_mut() = Some((control.id(), target));
            inner.rejected.borrow_mut().take();
            TOPOLOGY.with(|revision| revision.set(revision.get().wrapping_add(1)));
        }
    }

    /// Availability stays live without exposing native widgets to the registry.
    pub fn set_availability(
        &self,
        check: impl Fn(&A, &keyboard::Invocation) -> Result<(), String> + 'static,
    ) {
        *self.0.borrow().availability.borrow_mut() = Rc::new(check);
    }

    /// The pure resolver validates typed arguments and produces the concrete native
    /// operation. Declare the named action (possibly unbound) before installing it.
    pub fn set_argument_handler(
        &self,
        action: &str,
        resolve: impl Fn(&Argument) -> Result<A, String> + 'static,
    ) -> Result<(), String> {
        let inner = self.0.borrow();
        if !inner.action_contexts.contains_key(action) {
            return Err(format!("unknown action: {action}"));
        }
        for rule in inner.defaults.iter().filter(|rule| rule.action.as_deref() == Some(action)) {
            resolve(&rule.argument)?;
        }
        PROVIDERS.with(|providers| {
            for rule in providers
                .borrow()
                .rules
                .iter()
                .filter(|rule| rule.action.as_deref() == Some(action))
            {
                resolve(&rule.argument)?;
            }
            Ok::<(), String>(())
        })?;
        inner.arguments.borrow_mut().insert(action.into(), Rc::new(resolve));
        inner.rejected.borrow_mut().take();
        TOPOLOGY.with(|revision| revision.set(revision.get().wrapping_add(1)));
        Ok(())
    }

    fn admission_error(&self) -> Option<String> {
        let inner = self.0.borrow();
        let rejected = inner.rejected.borrow().clone();
        if inner.admitted.get() {
            None
        } else {
            Some(
                rejected
                    .unwrap_or_else(|| "The binding registration has not been activated.".into()),
            )
        }
    }

    #[cfg(test)]
    pub fn availability(&self, action: &str, origin: Interaction) -> Result<(), String> {
        ensure_current()?;
        if let Some(reason) = self.admission_error() {
            return Err(reason);
        }
        self.0.borrow().registry.availability(&keyboard::Invocation {
            action: action.into(),
            argument: Argument::None,
            target: origin.target.clone(),
            origin,
        })
    }

    pub fn dispatch(&self, key: &KeyEvent, interaction: Interaction) -> Selection<A> {
        match self.dispatch_with_invocation(key, interaction) {
            Selection::Action((operation, _)) => Selection::Action(operation),
            Selection::Pending => Selection::Pending,
            Selection::Blocked => Selection::Blocked,
            Selection::Unavailable(reason) => Selection::Unavailable(reason),
            Selection::NoMatch => Selection::NoMatch,
        }
    }

    pub fn dispatch_with_argument(
        &self,
        key: &KeyEvent,
        interaction: Interaction,
    ) -> Selection<(A, Argument)> {
        match self.dispatch_with_invocation(key, interaction) {
            Selection::Action((operation, invocation)) => {
                Selection::Action((operation, invocation.argument))
            },
            Selection::Pending => Selection::Pending,
            Selection::Blocked => Selection::Blocked,
            Selection::Unavailable(reason) => Selection::Unavailable(reason),
            Selection::NoMatch => Selection::NoMatch,
        }
    }

    /// Keep the typed invocation with its selected native operation; this is not
    /// a second dispatch and never reconstructs arguments from mutable state.
    pub fn dispatch_with_invocation(
        &self,
        key: &KeyEvent,
        interaction: Interaction,
    ) -> Selection<(A, keyboard::Invocation)> {
        let selected = arbitration::selection(key, interaction);
        if let Selection::Unavailable(reason) = &selected {
            return Selection::Unavailable(reason.clone());
        }
        if let Some(reason) = self.admission_error() {
            return Selection::Unavailable(reason);
        }
        match selected {
            Selection::Action(invocation) => {
                let rank = {
                    let inner = self.0.borrow();
                    let target = inner.active_target.borrow();
                    if scope_matches(inner.active_app_instance.get(), &invocation.origin) {
                        action_context_rank(&inner.action_contexts, &target, &invocation)
                    } else {
                        None
                    }
                };
                if rank.is_none() || rank != best_adapter_rank(&invocation) {
                    return Selection::NoMatch;
                }
                match self.invoke(
                    &invocation.action,
                    invocation.argument.clone(),
                    invocation.origin.clone(),
                ) {
                    Selection::Action(operation) => Selection::Action((operation, invocation)),
                    Selection::Pending => Selection::Pending,
                    Selection::Blocked => Selection::Blocked,
                    Selection::Unavailable(reason) => Selection::Unavailable(reason),
                    Selection::NoMatch => Selection::NoMatch,
                }
            },
            Selection::Pending => Selection::Pending,
            Selection::Blocked => Selection::Blocked,
            Selection::Unavailable(reason) => Selection::Unavailable(reason),
            Selection::NoMatch => Selection::NoMatch,
        }
    }

    /// Direct named invocation shares the same argument/availability/handler path
    /// as keys, without replaying an event into the native control.
    pub fn invoke(&self, action: &str, argument: Argument, origin: Interaction) -> Selection<A> {
        if let Err(reason) = ensure_current() {
            return Selection::Unavailable(reason);
        }
        if let Some(reason) = self.admission_error() {
            return Selection::Unavailable(reason);
        }
        let inner = self.0.borrow();
        inner.selected.borrow_mut().take();
        let invocation = keyboard::Invocation {
            action: action.into(),
            argument,
            target: origin.target.clone(),
            origin,
        };
        let result = inner.registry.invoke(&invocation);
        let selected = inner.selected.borrow_mut().take();
        match (result, selected) {
            (Err(reason), _) => Selection::Unavailable(reason),
            (Ok(()), Some(operation)) => Selection::Action(operation),
            (Ok(()), None) => Selection::Blocked,
        }
    }

    #[cfg(test)]
    pub fn replace(&self, rules: Vec<Rule>, removals: Vec<Removal>) -> Result<(), String> {
        ensure_current()?;
        let mut inner = self.0.borrow_mut();
        let candidate = Generation::compile(&inner.registry, rules, removals)?;
        inner.keyboard.replace(candidate);
        Ok(())
    }

    pub fn cancel_pending(&self) {
        arbitration::cancel_pending();
        self.0.borrow_mut().keyboard.cancel_pending();
    }

    pub fn effective(&self, origin: &Interaction) -> Vec<Rule> {
        ensure_current().expect("the complete binding generation must validate before discovery");
        let active = self.0.borrow();
        if !active.admitted.get() || !scope_matches(active.active_app_instance.get(), origin) {
            return Vec::new();
        }
        let target_matches = active
            .active_target
            .borrow()
            .as_ref()
            .is_none_or(|(id, weak)| weak.upgrade().is_some() && origin.instance as u32 == *id);
        active
            .keyboard
            .effective(origin)
            .into_iter()
            .filter(|rule| {
                target_matches || !active.defaults.iter().any(|default| default == *rule)
            })
            .cloned()
            .collect()
    }
}

type OriginResolver = Rc<dyn Fn(&App) -> Interaction>;

fn native_availability<A: Clone + 'static>(
    bindings: &SurfaceBindings<A>,
    app: &App,
    control: WeakWidget,
    origin: OriginResolver,
    focusable: bool,
) {
    let app = app.downgrade();
    bindings.set_availability(move |_, invocation| {
        let app = app
            .upgrade()
            .ok_or_else(|| "The originating application is no longer available.".to_owned())?;
        let control = control
            .upgrade()
            .ok_or_else(|| "The originating control is no longer available.".to_owned())?;
        if !control.is_shown() ||
            (focusable && !control.is_focusable()) ||
            !super::dialog::is_attached(&app, &control)
        {
            return Err("The originating control is no longer available.".into());
        }
        let current = origin(&app);
        if invocation.origin.app_instance != app.instance_id() ||
            invocation.origin.session != current.session
        {
            return Err("The originating session is no longer available.".into());
        }
        if let Some(epoch) = invocation
            .origin
            .target
            .as_deref()
            .filter(|target| target.starts_with("dialog:")) &&
            current.target.as_deref() != Some(epoch)
        {
            return Err("The originating dialog has been replaced.".into());
        }
        Ok(())
    });
}

/// Native defaults are imported as Rust rules and then removed from the widget,
/// so removal never uncovers a second editing keymap. Text and paste remain native.
#[cfg(test)]
pub(super) fn bind_input(
    app: &App,
    input: &Input,
    context: &'static str,
) -> SurfaceBindings<EditorAction> {
    let instance = u64::from(input.id());
    let session = app.instance_id();
    bind_input_with_origin(app, input, context, move |app| {
        Interaction {
            path: vec![context.into()],
            app_instance: app.instance_id(),
            capabilities: ["editable".into()].into_iter().collect(),
            instance: app.focus_generation().rotate_left(32) ^ instance,
            session,
            ..Default::default()
        }
    })
}

/// Pure declarations shared by public metadata and live single-line adapters.
pub(super) fn input_specs(context: &'static str) -> Vec<BindingSpec<EditorAction>> {
    let map = Input::default_keymap()
        .bind("ctrl+z", EditorAction::Undo)
        .bind("ctrl+shift+z", EditorAction::Redo);
    let specs = map.iter().map(|(key, operation)| {
        BindingSpec::new(context, editor_action_name(operation), key.to_string(), operation)
            .capability("editable")
    });
    let specs = specs.chain(std::iter::once(BindingSpec::unbound(
        context,
        "editor.paste",
        EditorAction::Paste,
    )));
    specs.collect()
}

pub(super) fn select_specs(context: &'static str) -> Vec<BindingSpec<SelectAction>> {
    Select::default_keymap()
        .iter()
        .map(|(key, operation)| {
            BindingSpec::new(context, select_action_name(operation), key.to_string(), operation)
        })
        .collect()
}

pub(super) fn scroll_specs(context: &'static str) -> Vec<BindingSpec<ScrollAction>> {
    let mut specs: Vec<_> = ScrollBox::default_keymap()
        .iter()
        .map(|(key, operation)| {
            BindingSpec::new(context, scroll_action_name(operation), key.to_string(), operation)
        })
        .collect();
    specs.push(BindingSpec::unbound(context, "viewport.scroll_up", ScrollAction::Up));
    specs.push(BindingSpec::unbound(context, "viewport.scroll_down", ScrollAction::Down));
    specs
}

pub(super) fn bind_input_with_origin(
    app: &App,
    input: &Input,
    context: &'static str,
    origin: impl Fn(&App) -> Interaction + 'static,
) -> SurfaceBindings<EditorAction> {
    let origin: OriginResolver = Rc::new(origin);
    let bindings = SurfaceBindings::new(input_specs(context));
    bindings.set_app_instance(app.instance_id());
    native_availability(&bindings, app, input.downgrade(), origin.clone(), true);
    bindings.set_target(input.downgrade());
    input.set_keymap(opentui::input::Keymap::new());
    let control = input.downgrade_typed();
    let input_bindings = bindings.clone();
    input.on_paste(move |_, _| input_bindings.cancel_pending());
    let input_bindings = bindings.clone();
    input.on_key(move |cx, key| {
        let Some(control) = control.upgrade() else {
            return;
        };
        let selection = input_bindings.dispatch(key, origin(cx));
        if selection.consumed() {
            if let Selection::Action(operation) = selection {
                control.perform(operation);
            }
            cx.prevent_default();
            cx.stop_propagation();
        }
    });
    bindings
}

pub(super) fn editor_action_name(action: EditorAction) -> String {
    let debug = format!("{action:?}");
    let mut name = String::from("editor.");
    for (index, character) in debug.chars().enumerate() {
        if index > 0 && character.is_ascii_uppercase() {
            name.push('_');
        }
        name.push(character.to_ascii_lowercase());
    }
    name
}

/// Move the entire current native Select map into the configurable foundation.
/// Installing this once after surface setup retains local Rust default additions.
pub(super) fn bind_select_with_origin(
    app: &App,
    select: &Select,
    context: &'static str,
    origin: impl Fn(&App) -> Interaction + 'static,
) -> SurfaceBindings<SelectAction> {
    let origin: OriginResolver = Rc::new(origin);
    let map = select.keymap();
    let specs = map.iter().map(|(key, operation)| {
        BindingSpec::new(context, select_action_name(operation), key.to_string(), operation)
    });
    let bindings = SurfaceBindings::new(specs);
    bindings.set_app_instance(app.instance_id());
    native_availability(&bindings, app, select.downgrade(), origin.clone(), true);
    bindings.set_target(select.downgrade());
    select.set_keymap(opentui::input::Keymap::new());
    let control = select.downgrade_typed();
    let select_bindings = bindings.clone();
    select.on_key(move |cx, key| {
        let Some(control) = control.upgrade() else {
            return;
        };
        let selection = select_bindings.dispatch_with_argument(key, origin(cx));
        if selection.consumed() {
            if let Selection::Action((operation, argument)) = selection {
                perform_select_navigation(&control, operation, &argument);
            }
            cx.prevent_default();
            cx.stop_propagation();
        }
    });
    bindings
}

pub(super) fn bind_scroll_with_origin(
    app: &App,
    scroll: &ScrollBox,
    context: &'static str,
    origin: impl Fn(&App) -> Interaction + 'static,
) -> SurfaceBindings<ScrollAction> {
    bind_scroll_with_navigation(app, scroll, context, origin, |_, _, _| {})
}

/// Notify the owning surface after one winning vertical navigation invocation,
/// including a clamped move that cannot generate a native scroll notification.
pub(super) fn bind_scroll_with_navigation(
    app: &App,
    scroll: &ScrollBox,
    context: &'static str,
    origin: impl Fn(&App) -> Interaction + 'static,
    navigation: impl Fn(&App, ScrollAction, Option<f64>) + 'static,
) -> SurfaceBindings<ScrollAction> {
    let origin: OriginResolver = Rc::new(origin);
    let map = scroll.keymap();
    let specs = map
        .iter()
        .map(|(key, operation)| {
            BindingSpec::new(context, scroll_action_name(operation), key.to_string(), operation)
        })
        .chain([
            BindingSpec::unbound(context, "viewport.scroll_up", ScrollAction::Up),
            BindingSpec::unbound(context, "viewport.scroll_down", ScrollAction::Down),
        ]);
    let bindings = SurfaceBindings::new(specs);
    bindings.set_app_instance(app.instance_id());
    native_availability(&bindings, app, scroll.downgrade(), origin.clone(), false);
    scroll.set_keymap(opentui::input::Keymap::new());
    let control = scroll.downgrade_typed();
    let scroll_bindings = bindings.clone();
    scroll.on_key(move |cx, key| {
        let Some(control) = control.upgrade() else {
            return;
        };
        let selection = scroll_bindings.dispatch_with_invocation(key, origin(cx));
        if selection.consumed() {
            if let Selection::Action((operation, invocation)) = selection {
                let rows;
                if matches!(
                    invocation.action.as_str(),
                    "viewport.scroll_up" | "viewport.scroll_down"
                ) {
                    let amount = match invocation.argument {
                        Argument::Integer(value) => value,
                        _ => {
                            crate::profile_settings::navigation_scroll_lines().unwrap_or_else(
                                || {
                                    (f64::from(control.viewport_rect().height) / 2.0)
                                        .floor()
                                        .max(1.0) as i64
                                },
                            )
                        },
                    };
                    let direction = if invocation.action == "viewport.scroll_up" {
                        -1.0
                    } else {
                        1.0
                    };
                    rows = Some(direction * amount as f64);
                    control.scroll_by(0.0, direction * amount as f64);
                } else {
                    let height = f64::from(control.viewport_rect().height);
                    rows = match operation {
                        ScrollAction::Up => Some(-(height / 5.0).max(1.0)),
                        ScrollAction::Down => Some((height / 5.0).max(1.0)),
                        ScrollAction::PageUp => Some(-(height / 2.0).max(1.0)),
                        ScrollAction::PageDown => Some((height / 2.0).max(1.0)),
                        ScrollAction::Top |
                        ScrollAction::Bottom |
                        ScrollAction::Left |
                        ScrollAction::Right => None,
                    };
                    control.perform(operation);
                }
                if matches!(
                    operation,
                    ScrollAction::Up |
                        ScrollAction::Down |
                        ScrollAction::PageUp |
                        ScrollAction::PageDown |
                        ScrollAction::Top |
                        ScrollAction::Bottom
                ) {
                    navigation(cx, operation, rows);
                }
            }
            cx.prevent_default();
            cx.stop_propagation();
        }
    });
    bindings
}

/// Counted native selection is one clamped edit and emits at most one change.
/// Ordinary uncounted navigation retains the widget's established behavior.
pub(super) fn perform_select_navigation(
    select: &Select,
    operation: SelectAction,
    argument: &Argument,
) {
    let Argument::Integer(amount) = argument else {
        select.perform(operation);
        return;
    };
    if !matches!(operation, SelectAction::MoveUp | SelectAction::MoveDown) {
        select.perform(operation);
        return;
    }
    let current = select.selected();
    let amount = usize::try_from(*amount).unwrap_or(0);
    let last = select.option_count().saturating_sub(1);
    let destination = if operation == SelectAction::MoveUp {
        current.saturating_sub(amount)
    } else {
        current.saturating_add(amount).min(last)
    };
    if destination == current {
        return;
    }
    // select() is silent; the final native step emits exactly one on_change.
    if destination < current {
        select.select(destination + 1).perform(SelectAction::MoveUp);
    } else {
        select.select(destination - 1).perform(SelectAction::MoveDown);
    }
}

pub(super) fn scroll_action_name(action: ScrollAction) -> &'static str {
    match action {
        ScrollAction::Up => "scroll.native_up",
        ScrollAction::Down => "scroll.native_down",
        ScrollAction::Left => "scroll.native_left",
        ScrollAction::Right => "scroll.native_right",
        ScrollAction::PageUp => "scroll.native_page_up",
        ScrollAction::PageDown => "scroll.native_page_down",
        ScrollAction::Top => "scroll.top",
        ScrollAction::Bottom => "scroll.bottom",
    }
}

pub(super) fn select_action_name(action: SelectAction) -> &'static str {
    match action {
        SelectAction::MoveUp => "selection.previous",
        SelectAction::MoveDown => "selection.next",
        SelectAction::MoveUpFast => "selection.previous_fast",
        SelectAction::MoveDownFast => "selection.next_fast",
        SelectAction::PageUp => "selection.page_up",
        SelectAction::PageDown => "selection.page_down",
        SelectAction::First => "selection.first",
        SelectAction::Last => "selection.last",
        SelectAction::SelectCurrent => "control.activate",
    }
}

#[cfg(test)]
mod tests {
    use opentui::prelude::Container;

    use super::*;

    #[test]
    fn automatic_row_scroll_uses_the_padded_native_viewport() {
        use opentui::prelude::*;
        use opentui::testing::TestApp;
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                super::super::preference_profiles::reset_for_test();
                prepare_configuration(&crate::keyboard_config::Compiled::default())
                    .unwrap()
                    .activate()
                    .unwrap();
            }
        }
        let _reset = Reset;
        crate::profile_settings::activate(
            std::path::Path::new("viewport-test"),
            "default",
            &crate::config::Tunables::default(),
        );
        let app = TestApp::new(40, 20);
        let scroll = ScrollBox::new(&app).height(12).width(30).padding(1).scrollbars(false);
        scroll.add(
            &Text::new(
                &app,
                (0..60).map(|row| format!("row {row}")).collect::<Vec<_>>().join("\n"),
            )
            .shrink(0.0),
        );
        app.root().add(&scroll);
        let origin = |app: &App| {
            Interaction {
                path: vec!["details.body".into()],
                app_instance: app.instance_id(),
                instance: app.focus_generation().rotate_left(32) ^
                    app.focused().map_or(0, |widget| u64::from(widget.id())),
                session: app.instance_id(),
                ..Default::default()
            }
        };
        let _bindings = bind_scroll_with_origin(&app, &scroll, "details.body", origin);
        let document = serde_json::from_value(serde_json::json!({"bind":[{
            "context":"details.body","keys":["alt+d"],"action":"viewport.scroll_down"
        }]}))
        .unwrap();
        let compiled = crate::keyboard_config::compile(&[crate::keyboard_config::Layer {
            origins: Default::default(),
            source: "viewport.lua".into(),
            document,
        }])
        .unwrap();
        prepare_configuration(&compiled).unwrap().activate().unwrap();
        app.on_key_capture(move |app, key| begin_event(key, origin(app)));
        scroll.focus();
        app.render();
        let viewport_height = scroll.viewport_rect().height;
        assert!(
            viewport_height < scroll.rect().height,
            "outer padding reduces the scrolling viewport"
        );
        let expected = (f64::from(viewport_height) / 2.0).floor().max(1.0);
        assert_ne!(expected, (f64::from(scroll.rect().height) / 2.0).floor());
        app.press("alt+d");
        app.render();
        assert_eq!(scroll.scroll_position().1, expected);
    }

    #[test]
    fn native_select_implicit_counts_clamp_once_and_reset_between_instances() {
        use opentui::testing::TestApp;
        let app = TestApp::new(40, 12);
        let first = Select::new(&app).options((0..20).map(|i| format!("row {i}"))).height(5);
        let second = Select::new(&app).options((0..20).map(|i| format!("other {i}"))).height(5);
        app.root().add(&first).add(&second);
        let session = Rc::new(Cell::new(1));
        let current = session.clone();
        let origin: Rc<dyn Fn(&App) -> Interaction> = Rc::new(move |app| {
            Interaction {
                path: vec!["dialog.results".into()],
                app_instance: app.instance_id(),
                instance: app.focus_generation().rotate_left(32) ^
                    app.focused().map_or(0, |widget| u64::from(widget.id())),
                session: current.get(),
                ..Default::default()
            }
        });
        let first_origin = origin.clone();
        let _first_bindings =
            bind_select_with_origin(&app, &first, "dialog.results", move |app| first_origin(app));
        let second_origin = origin.clone();
        let _second_bindings =
            bind_select_with_origin(&app, &second, "dialog.results", move |app| second_origin(app));
        let capture = origin.clone();
        app.on_key_capture(move |app, key| begin_event(key, capture(app)));
        let changes = Rc::new(Cell::new(0));
        let output = changes.clone();
        first.on_change(move |_, _, _| output.set(output.get() + 1));
        first.focus();
        app.render();
        for key in ["3", "down"] {
            app.press(key);
        }
        assert_eq!(first.selected(), 3);
        assert_eq!(changes.get(), 1, "a count is one native change event");
        for key in ["9", "9", "down"] {
            app.press(key);
        }
        assert_eq!(first.selected(), 19);
        assert_eq!(changes.get(), 2);
        app.press("down");
        assert_eq!(changes.get(), 2, "clamped movement emits no spurious change");
        app.press("4");
        second.focus();
        app.press("down");
        assert_eq!(
            second.selected(),
            1,
            "equal semantic context does not preserve a different instance's prefix"
        );
        app.press("5");
        session.set(2);
        app.press("down");
        assert_eq!(second.selected(), 2, "session replacement cancels pending prefix");
    }

    #[test]
    fn trusted_rule_without_current_implementation_prevents_native_text_insertion() {
        let app = opentui::testing::TestApp::new(40, 6);
        let input = Input::new(&app);
        input.set_value("keep");
        app.root().add(&input);
        let bindings = SurfaceBindings::new([BindingSpec::unbound("login", "app.quit", ())]);
        bindings.set_app_instance(app.instance_id());
        let mut unavailable = Rule::new("app", "p", "command.palette");
        unavailable.provider = 1;
        prepare_with(&[unavailable], &[], true, true).unwrap().activate().unwrap();
        let reason = Rc::new(RefCell::new(None));
        let report = reason.clone();
        app.on_key_capture(move |cx, key| {
            let origin = Interaction {
                path: vec!["app".into(), "login".into(), "login.query".into()],
                app_instance: cx.instance_id(),
                instance: cx.focus_generation().rotate_left(32) ^
                    cx.focused().map_or(0, |control| u64::from(control.id())),
                ..Default::default()
            };
            begin_event(key, origin.clone());
            let selected = bindings.dispatch(key, origin);
            if selected.consumed() {
                if let Selection::Unavailable(message) = selected {
                    *report.borrow_mut() = Some(message);
                }
                cx.prevent_default();
                cx.stop_propagation();
            }
        });
        input.focus();
        app.press("p");
        assert_eq!(input.value(), "keep");
        assert!(
            reason
                .borrow()
                .as_ref()
                .is_some_and(|reason: &String| reason.contains("command.palette"))
        );
        prepare_all(&[], &[]).unwrap().activate().unwrap();
    }

    #[test]
    fn trusted_global_binding_routes_to_local_named_implementation_and_missing_action_consumes() {
        let bindings = SurfaceBindings::new([BindingSpec::unbound("login", "app.quit", 7)]);
        let mut quit = Rule::new("app", "q", "app.quit");
        quit.provider = 1;
        let mut missing = Rule::new("app", "p", "command.palette");
        missing.provider = 1;
        prepare_with(&[quit, missing], &[], true, true)
            .unwrap()
            .activate()
            .unwrap();
        let origin = Interaction {
            path: vec!["app".into(), "login".into()],
            ..Default::default()
        };
        assert_eq!(
            bindings.dispatch(&KeyEvent::from_shortcut("q").unwrap(), origin.clone()),
            Selection::Action(7)
        );
        assert!(
            matches!(bindings.dispatch(&KeyEvent::from_shortcut("p").unwrap(), origin.clone()),
            Selection::Unavailable(reason) if reason.contains("command.palette") && reason.contains("current interaction"))
        );
        assert_eq!(query_all(&origin).len(), 2);
        drop(bindings);
        prepare_all(&[], &[]).unwrap().activate().unwrap();
    }

    #[test]
    fn failed_trusted_replacement_retains_auxiliary_discovery_and_pending_sequence() {
        let bindings = SurfaceBindings::new([BindingSpec::unbound("login", "app.quit", 7)]);
        let mut quit = Rule::new("app", "q", "app.quit");
        quit.provider = 1;
        let mut chord = Rule::new("app", "g g", "app.quit");
        chord.provider = 1;
        prepare_with(&[quit.clone(), chord.clone()], &[], true, true)
            .unwrap()
            .activate()
            .unwrap();
        let origin = Interaction {
            path: vec!["app".into(), "login".into()],
            ..Default::default()
        };
        let key = KeyEvent::from_shortcut("g").unwrap();
        assert_eq!(bindings.dispatch(&key, origin.clone()), Selection::Pending);
        assert!(prepare_with(&[quit.clone(), quit, chord], &[], true, true).is_err());
        assert!(query_all(&origin).iter().any(|rule| rule.key == "q"));
        assert_eq!(bindings.dispatch(&key, origin), Selection::Action(7));
        drop(bindings);
        prepare_all(&[], &[]).unwrap().activate().unwrap();
    }

    #[test]
    fn trusted_inactive_configuration_is_retained_for_later_adapter_admission() {
        let login = SurfaceBindings::new([BindingSpec::new("login", "login.test", "x", 1)]);
        let mut inactive = Rule::new("message", "z", "message.test");
        inactive.provider = 1;
        assert!(prepare_all(std::slice::from_ref(&inactive), &[]).is_err());
        prepare_with(std::slice::from_ref(&inactive), &[], true, true)
            .unwrap()
            .activate()
            .unwrap();
        assert!(
            query_all(&Interaction { path: vec!["login".into()], ..Default::default() })
                .iter()
                .all(|rule| rule.action.as_deref() != Some("message.test"))
        );
        let message = SurfaceBindings::new([BindingSpec::new("message", "message.test", "j", 2)]);
        activate_current().unwrap();
        assert!(
            message
                .effective(&Interaction { path: vec!["message".into()], ..Default::default() })
                .iter()
                .any(|rule| rule.key == "z")
        );
        drop(message);
        drop(login);
        prepare_all(&[], &[]).unwrap().activate().unwrap();
    }

    #[test]
    fn same_named_operation_uses_the_matching_context_adapter() {
        let bindings = SurfaceBindings::new([
            BindingSpec::new("login.accounts", "selection.next", "down", 1),
            BindingSpec::new("login.methods", "selection.next", "right", 2),
        ]);
        let origin = |context: &str| {
            Interaction {
                path: vec!["login".into(), context.into()],
                ..Default::default()
            }
        };
        assert_eq!(
            bindings.dispatch(&KeyEvent::from_shortcut("down").unwrap(), origin("login.accounts")),
            Selection::Action(1)
        );
        assert_eq!(
            bindings.dispatch(&KeyEvent::from_shortcut("right").unwrap(), origin("login.methods")),
            Selection::Action(2)
        );
    }
    #[test]
    fn native_invocation_checks_live_session_and_dialog_without_retargeting_focus() {
        use opentui::testing::TestApp;
        let app = TestApp::new(40, 6);
        let input = Input::new(&app);
        let other = Input::new(&app);
        app.root().add(&input).add(&other);
        input.focus();
        let session = Rc::new(Cell::new(1));
        let dialog = Rc::new(Cell::new(1));
        let current_session = session.clone();
        let current_dialog = dialog.clone();
        let origin: OriginResolver = Rc::new(move |app| {
            Interaction {
                path: vec!["dialog".into(), "dialog.query".into()],
                app_instance: app.instance_id(),
                capabilities: ["editable".into()].into_iter().collect(),
                instance: app.focus_generation().rotate_left(32) ^
                    app.focused().map_or(0, |control| u64::from(control.id())),
                session: current_session.get(),
                target: Some(format!("dialog:{}", current_dialog.get())),
                ..Default::default()
            }
        });
        let resolver = origin.clone();
        let bindings =
            bind_input_with_origin(&app, &input, "dialog.query", move |app| resolver(app));
        let captured = origin(&app);
        other.focus();
        assert_eq!(
            bindings.invoke("editor.line_home", Argument::None, captured.clone()),
            Selection::Action(EditorAction::LineHome),
            "captured original control may remain applicable while discovery takes focus"
        );
        session.set(2);
        assert!(
            matches!(bindings.invoke("editor.line_home", Argument::None, captured.clone()), Selection::Unavailable(reason) if reason.contains("session"))
        );
        session.set(1);
        dialog.set(2);
        assert!(
            matches!(bindings.invoke("editor.line_home", Argument::None, captured.clone()), Selection::Unavailable(reason) if reason.contains("dialog"))
        );
        dialog.set(1);
        input.detach();
        assert!(
            matches!(bindings.invoke("editor.line_home", Argument::None, captured), Selection::Unavailable(reason) if reason.contains("control"))
        );
    }

    #[test]
    fn generation_notification_is_deferred_even_when_proxy_mailbox_is_full() {
        use opentui::testing::TestApp;
        let app = TestApp::new(20, 4);
        let _subscription = subscribe_generation(&app);
        let delivered = Rc::new(Cell::new(0));
        let messages = delivered.clone();
        app.on_message(move |_, _: &GenerationChanged| messages.set(messages.get() + 1));
        let proxy = app.proxy();
        for _ in 0..opentui::app::PROXY_CAPACITY {
            proxy.send(0u8).unwrap();
        }
        assert_eq!(proxy.send(0u8), Err(opentui::app::ProxyError::Full));
        prepare_all(&[], &[]).unwrap().activate().unwrap();
        assert_eq!(delivered.get(), 0, "activation must not reenter UI handlers");
        app.render();
        assert_eq!(
            delivered.get(),
            1,
            "a full cross-thread mailbox cannot lose the generation refresh"
        );
    }
    #[test]
    fn application_identity_rejects_surviving_control_from_another_native_app() {
        use opentui::testing::TestApp;
        let first = TestApp::new(30, 5);
        let second = TestApp::new(30, 5);
        assert_ne!(first.instance_id(), second.instance_id());
        assert_eq!(first.instance_id(), first.downgrade().upgrade().unwrap().instance_id());
        let first_input = Input::new(&first);
        let second_input = Input::new(&second);
        first.root().add(&first_input);
        second.root().add(&second_input);
        first_input.focus();
        second_input.focus();
        let origin = |app: &App| {
            Interaction {
                path: vec!["room_search".into()],
                capabilities: ["editable".into()].into_iter().collect(),
                app_instance: app.instance_id(),
                instance: app.focus_generation().rotate_left(32) ^
                    app.focused().map_or(0, |control| u64::from(control.id())),
                // Deliberately reused logical descriptor: the underlying App nonce
                // still distinguishes controllers with equal native widget numbers.
                session: 7,
                ..Default::default()
            }
        };
        let _first_bindings = bind_input_with_origin(&first, &first_input, "room_search", origin);
        let second_bindings = bind_input_with_origin(&second, &second_input, "room_search", origin);
        assert!(matches!(
            second_bindings.invoke("editor.line_home", Argument::None, origin(&first)),
            Selection::Unavailable(_)
        ));
        assert_eq!(
            second_bindings.invoke("editor.line_home", Argument::None, origin(&second)),
            Selection::Action(EditorAction::LineHome)
        );
    }
    #[test]
    fn native_adapter_callbacks_do_not_retain_detached_widgets_with_live_bindings() {
        use opentui::testing::TestApp;
        let app = TestApp::new(40, 8);
        let origin = |app: &App, context: &str, id: u32| {
            Interaction {
                path: vec![context.into()],
                app_instance: app.instance_id(),
                capabilities: ["editable".into()].into_iter().collect(),
                instance: app.focus_generation().rotate_left(32) ^ u64::from(id),
                session: app.instance_id(),
                ..Default::default()
            }
        };

        let input = Input::new(&app);
        app.root().add(&input);
        let input_id = input.id();
        let input_weak = input.downgrade_typed();
        let input_bindings = bind_input_with_origin(&app, &input, "room_search", move |app| {
            origin(app, "room_search", input_id)
        });
        input.detach();
        drop(input);
        assert!(
            input_weak.upgrade().is_none(),
            "input callbacks must not own their native control"
        );
        assert!(
            input_bindings
                .availability("editor.undo", origin(&app, "room_search", input_id))
                .is_err(),
            "bindings stay alive and reject the disposed control"
        );

        let select = Select::new(&app);
        app.root().add(&select);
        let select_id = select.id();
        let select_weak = select.downgrade_typed();
        let select_bindings =
            bind_select_with_origin(&app, &select, "dialog.results", move |app| {
                origin(app, "dialog.results", select_id)
            });
        select.detach();
        drop(select);
        assert!(
            select_weak.upgrade().is_none(),
            "select callbacks must not own their native control"
        );
        assert!(
            select_bindings
                .availability("selection.next", origin(&app, "dialog.results", select_id))
                .is_err()
        );

        let scroll = ScrollBox::new(&app);
        app.root().add(&scroll);
        let scroll_id = scroll.id();
        let scroll_weak = scroll.downgrade_typed();
        let scroll_bindings = bind_scroll_with_origin(&app, &scroll, "details.body", move |app| {
            origin(app, "details.body", scroll_id)
        });
        scroll.detach();
        drop(scroll);
        assert!(
            scroll_weak.upgrade().is_none(),
            "scroll callbacks must not own their native control"
        );
        assert!(
            scroll_bindings
                .availability("scroll.native_down", origin(&app, "details.body", scroll_id))
                .is_err()
        );
    }
}

//! Authenticated interaction descriptors and semantic control adapters.
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use super::super::keyboard::Interaction;
use super::super::keyboard_surfaces::{
    BindingSpec,
    Selection,
    SurfaceBindings,
    editor_action_name,
};
use super::*;

static NEXT_CLIENT_SESSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Clone)]
enum Operation {
    Message(message_interaction::Action),
    Next,
    Previous,
    MoveBy(i64),
    First,
    Last,
    HalfUp,
    HalfDown,
    RowsUp(Option<i64>),
    RowsDown(Option<i64>),
    Search,
    Older,
    Compose,
    Actions,
    Select,
    Back,
}

pub(super) struct State {
    messages: SurfaceBindings<Operation>,
    pub(super) custom_actions: Option<Rc<crate::lua_actions::Runtime>>,
    pub(super) app: Option<opentui::app::WeakApp>,
    pub(super) generation_subscription: Option<Rc<opentui::app::AppProxy>>,
    controls: HashMap<u32, (WeakWidget, &'static str)>,
    pub(super) session_epoch: u64,
    pub(super) client_session: u64,
    completion: SurfaceBindings<&'static str>,
    pub(super) shared: SurfaceBindings<Action>,
    references: SurfaceBindings<Operation>,
    routes: SurfaceBindings<&'static str>,
}
impl Default for State {
    fn default() -> Self {
        use Operation::MoveBy;
        let messages = SurfaceBindings::new(message_specs());
        messages
            .set_argument_handler("selection.move", |argument| {
                match argument {
                    super::super::keyboard::Argument::Integer(steps)
                        if (-10_000..=10_000).contains(steps) =>
                    {
                        Ok(MoveBy(*steps))
                    },
                    _ => Err("selection.move expects an integer from -10000 through 10000".into()),
                }
            })
            .expect("built-in argument handler must register");
        for (id, direction) in [("selection.next", 1), ("selection.previous", -1)] {
            messages
                .set_argument_handler(id, move |argument| {
                    let amount = match argument {
                        super::super::keyboard::Argument::None => 1,
                        super::super::keyboard::Argument::Integer(amount)
                            if (1..=10_000).contains(amount) =>
                        {
                            *amount
                        },
                        _ => {
                            return Err(
                                "navigation expects a positive item count from 1 through 10000"
                                    .into(),
                            );
                        },
                    };
                    Ok(MoveBy(direction * amount))
                })
                .expect("built-in directional argument handler must register");
        }
        for (id, down) in [
            ("viewport.scroll_up", false),
            ("viewport.scroll_down", true),
        ] {
            messages
                .set_argument_handler(id, move |argument| {
                    let amount = match argument {
                        super::super::keyboard::Argument::None => None,
                        super::super::keyboard::Argument::Integer(amount)
                            if (1..=10_000).contains(amount) =>
                        {
                            Some(*amount)
                        },
                        _ => {
                            return Err(
                                "scrolling expects a positive row count from 1 through 10000"
                                    .into(),
                            );
                        },
                    };
                    Ok(if down {
                        Operation::RowsDown(amount)
                    } else {
                        Operation::RowsUp(amount)
                    })
                })
                .expect("built-in row scrolling argument handler must register");
        }
        let custom_actions = super::super::preference_profiles::action_runtime();
        let definitions = custom_actions
            .as_ref()
            .map(|runtime| runtime.definitions())
            .unwrap_or_default();
        let mut specs = shared_specs();
        for definition in &definitions {
            specs.push(BindingSpec::unbound("composer", definition.id.clone(), Action::Custom {
                id: definition.id.clone(),
                argument: definition.default_argument.clone(),
            }));
        }
        let shared = SurfaceBindings::new(specs);
        for definition in definitions {
            let id = definition.id.clone();
            shared
                .set_argument_handler(&id, move |argument| {
                    let argument = if *argument == super::super::keyboard::Argument::None {
                        definition.default_argument.clone()
                    } else {
                        argument.clone()
                    };
                    definition.signature.validate(&argument)?;
                    Ok(Action::Custom { id: definition.id.clone(), argument })
                })
                .expect("validated custom action argument handler must register");
        }
        shared
            .set_argument_handler("room.select", |argument| {
                match argument {
                    super::super::keyboard::Argument::Text(room)
                        if matrix_sdk::ruma::RoomId::parse(room).is_ok() =>
                    {
                        Ok(Action::Room(room.clone()))
                    },
                    _ => Err("room.select expects a Matrix room ID string".into()),
                }
            })
            .expect("built-in argument handler must register");
        Self {
            messages,
            custom_actions,
            app: None,
            generation_subscription: None,
            controls: HashMap::new(),
            session_epoch: 0,
            client_session: NEXT_CLIENT_SESSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            routes: SurfaceBindings::new(routes_specs()),
            references: SurfaceBindings::new(references_specs()),
            shared,
            completion: SurfaceBindings::new(completion_specs()),
        }
    }
}

fn message_specs() -> Vec<BindingSpec<Operation>> {
    use Operation::*;
    use message_interaction::Action as M;
    let defaults = [
        ("j", "selection.next", Next),
        ("down", "selection.next", Next),
        ("k", "selection.previous", Previous),
        ("up", "selection.previous", Previous),
        ("gg", "selection.first", First),
        ("shift+g", "selection.last", Last),
        ("ctrl+u", "viewport.scroll_up", RowsUp(None)),
        ("ctrl+d", "viewport.scroll_down", RowsDown(None)),
        ("/", "conversation.search", Search),
        ("p", "conversation.older", Older),
        ("escape", "composer.focus", Compose),
        ("enter", "message.actions.show", Actions),
        ("space", "message.select", Select),
        ("b", "message.reference.back", Back),
        ("i", "message.inspect", Message(M::Inspect)),
        ("o", "message.original", Message(M::Original)),
        ("t", "message.thread", Message(M::Thread)),
        ("r", "message.reply", Message(M::Reply)),
        ("e", "message.react", Message(M::React)),
        ("y", "message.copy", Message(M::Copy)),
        ("v", "message.readers.show", Message(M::ReadBy)),
        ("a", "message.reactions.show", Message(M::ReactionInfo)),
        ("alt+enter", "message.reactions.show", Message(M::ReactionInfo)),
        ("f2", "message.edit", Message(M::Edit)),
    ];
    let mut specs: Vec<_> = defaults
        .into_iter()
        .map(|(key, action, op)| {
            BindingSpec::new("message", action, key, op).when("!text_selected")
        })
        .collect();
    for (id, action) in [
        ("message.download", M::Download),
        ("message.links", M::OpenLink),
        ("message.image.view", M::ViewImage),
        ("message.video.play", M::PlayVideo),
        ("message.audio.play", M::PlayAudio),
        ("message.spoilers.reveal", M::RevealSpoilers),
        ("message.spoilers.hide", M::HideSpoilers),
    ] {
        specs.push(BindingSpec::unbound("message", id, Message(action)));
    }
    specs.push(
        BindingSpec::new("message", "message.send.retry", "r", Message(M::RetryQueued))
            .when("failed_send")
            .when("!text_selected"),
    );
    specs.push(
        BindingSpec::new("message", "message.send.cancel", "x", Message(M::CancelQueued))
            .when("failed_send")
            .when("!text_selected"),
    );
    specs.push(BindingSpec::unbound("message", "selection.move", MoveBy(0)));
    // Historical IDs retain their literal half-window behavior for existing maps.
    specs.push(BindingSpec::unbound("message", "selection.half_page_up", HalfUp));
    specs.push(BindingSpec::unbound("message", "selection.half_page_down", HalfDown));
    specs
}
fn shared_specs() -> Vec<BindingSpec<Action>> {
    let mut shared_specs = shared_defaults();
    for command in commands::registered_commands() {
        shared_specs.push(BindingSpec::unbound(
            if command.scope == commands::Scope::Global {
                "app"
            } else {
                "chat"
            },
            command.id,
            command.action,
        ));
    }
    shared_specs.push(BindingSpec::unbound("chat", "room.select", Action::Room(String::new())));
    shared_specs
}
fn routes_specs() -> Vec<BindingSpec<&'static str>> {
    [
        BindingSpec::new("app", "interaction.cancel", "escape", "cancel"),
        BindingSpec::new("app", "help.shortcuts", "?", "help").when("!editing"),
        BindingSpec::new("app", "focus.next", "tab", "focus.next"),
        BindingSpec::new("app", "focus.previous", "shift+tab", "focus.previous"),
        BindingSpec::new("dialog", "attachment.browse", "ctrl+b", "browse").when("upload"),
        BindingSpec::new("upload.query", "attachment.browse", "ctrl+b", "browse")
            .when("upload")
            .provider(1),
    ]
    .into_iter()
    .collect()
}
fn references_specs() -> Vec<BindingSpec<Operation>> {
    use Operation::*;
    use message_interaction::Action as M;
    [
        BindingSpec::new("chat", "message.inspect", "i", Message(M::Inspect))
            .when("message_target")
            .when("!editing"),
        BindingSpec::new("chat", "message.original", "o", Message(M::Original))
            .when("message_target")
            .when("!editing"),
        BindingSpec::new("chat", "message.reference.back", "b", Back)
            .when("message_target")
            .when("!editing"),
    ]
    .into_iter()
    .collect()
}
fn completion_specs() -> Vec<BindingSpec<&'static str>> {
    [
        BindingSpec::new("composer", "completion.previous", "up", "previous")
            .when("completion_visible"),
        BindingSpec::new("composer", "completion.next", "down", "next").when("completion_visible"),
        BindingSpec::new("composer", "completion.accept", "enter", "accept")
            .when("completion_visible"),
        BindingSpec::new("composer", "completion.accept", "tab", "accept")
            .when("completion_visible"),
        BindingSpec::new("composer", "completion.dismiss", "escape", "dismiss")
            .when("completion_visible"),
        BindingSpec::new("composer", "completion.emoji.close", ":", "colon").when("emoji_exact"),
    ]
    .into_iter()
    .collect()
}

fn composer_specs() -> Vec<BindingSpec<EditorAction>> {
    let native = Textarea::default_keymap()
        .bind("enter", EditorAction::Submit)
        .bind("shift+enter", EditorAction::Newline)
        .bind("ctrl+enter", EditorAction::Submit)
        .bind("alt+enter", EditorAction::Submit)
        .bind("ctrl+z", EditorAction::Undo)
        .bind("ctrl+shift+z", EditorAction::Redo);
    let mut specs: Vec<_> = native
        .iter()
        .map(|(key, action)| {
            BindingSpec::new(
                "composer",
                if action == EditorAction::Submit {
                    "composer.send".into()
                } else {
                    editor_action_name(action)
                },
                key.to_string(),
                action,
            )
            .capability("editable")
        })
        .collect();
    specs.push(
        BindingSpec::unbound("composer", "editor.paste", EditorAction::Paste)
            .capability("editable"),
    );
    specs
}

pub(super) fn catalogue_defaults(catalogue: &mut crate::keyboard_config::Catalogue) {
    use super::super::keyboard_catalogue::add_specs;
    add_specs(catalogue, message_specs());
    add_specs(catalogue, shared_specs());
    add_specs(catalogue, routes_specs());
    add_specs(catalogue, references_specs());
    add_specs(catalogue, completion_specs());
    add_specs(catalogue, composer_specs());
}

fn shared_defaults() -> Vec<BindingSpec<Action>> {
    let mut specs = Vec::new();
    for (action, id, key, scope) in commands::binding_defaults() {
        specs.push(BindingSpec::new(
            if scope == commands::Scope::Global {
                "app"
            } else {
                "chat"
            },
            id,
            key,
            action.clone(),
        ));
        // Explicit application commands own these collisions in chat editors.
        // The inherited native editing operations stay registered and remappable.
        if scope == commands::Scope::Base {
            for context in [
                "composer",
                "room_search",
                "conversation_search.query",
                "timeline",
            ] {
                specs.push(BindingSpec::new(context, id, key, action.clone()).provider(1));
            }
        }
    }
    specs
}

pub(super) fn binding_label(key: &str) -> String {
    if key.split_whitespace().count() > 1 {
        return key.split_whitespace().map(binding_label).collect::<Vec<_>>().join(" ");
    }
    let parts: Vec<_> = key.split('+').collect();
    if parts.len() == 1 {
        return match key {
            "pageup" => "PageUp".into(),
            "pagedown" => "PageDown".into(),
            "f1" => "F1".into(),
            "tab" => "Tab".into(),
            "enter" | "return" => "Enter".into(),
            "escape" => "Esc".into(),
            "up" => "↑".into(),
            "down" => "↓".into(),
            "left" => "←".into(),
            "right" => "→".into(),
            _ => key.into(),
        };
    }
    parts
        .into_iter()
        .map(|part| {
            match part {
                "ctrl" => "Ctrl".into(),
                "alt" | "meta" => "Alt".into(),
                "shift" => "Shift".into(),
                "super" => "Super".into(),
                "up" => "↑".into(),
                "down" => "↓".into(),
                "left" => "←".into(),
                "right" => "→".into(),
                "enter" | "return" => "Enter".into(),
                "plus" => "+".into(),
                "lt" => "<".into(),
                "gt" => ">".into(),
                _ => part.to_uppercase(),
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

pub(super) fn session_identity(
    app: &App,
    view: Option<&ViewKey>,
    epoch: u64,
    client_session: u64,
) -> u64 {
    let mut hash = DefaultHasher::new();
    app.instance_id().hash(&mut hash);
    view.hash(&mut hash);
    epoch.hash(&mut hash);
    client_session.hash(&mut hash);
    hash.finish()
}

impl ClientUi {
    pub(super) fn scope_foundation(&self, app: &App) {
        let state = self.foundation.borrow();
        state.messages.set_app_instance(app.instance_id());
        state.shared.set_app_instance(app.instance_id());
        state.completion.set_app_instance(app.instance_id());
        state.references.set_app_instance(app.instance_id());
        state.routes.set_app_instance(app.instance_id());
        let owner = self.header.downgrade_typed();
        let app = app.downgrade();
        let identity = format!("client.instance:{}", state.client_session);
        let live = Rc::new(move |invocation: &super::super::keyboard::Invocation| {
            if !invocation.origin.facts.contains(&identity) {
                return Err("The originating client scene has been replaced.".into());
            }
            match (owner.upgrade(), app.upgrade()) {
                (Some(owner), Some(app)) if dialog::is_attached(&app, &owner) => Ok(()),
                _ => Err("The originating client scene is no longer available.".into()),
            }
        });
        macro_rules! check_scene {
            ($bindings:expr) => {{
                let live = live.clone();
                $bindings.set_availability(move |_, invocation| live(invocation));
            }};
        }
        check_scene!(state.messages);
        check_scene!(state.references);
        let completion_live = live.clone();
        let model = Rc::downgrade(&self.model);
        state.completion.set_availability(move |operation, invocation| {
            completion_live(invocation)?;
            let model = model
                .upgrade()
                .ok_or_else(|| "The originating composer is no longer available.".to_owned())?;
            let model = model.borrow();
            if *operation == "colon" {
                if invocation.origin.facts.contains("emoji_exact") &&
                    !model.emoji_candidates.is_empty()
                {
                    Ok(())
                } else {
                    Err("There is no exact emoji shortcode to complete.".into())
                }
            } else if !model.emoji_candidates.is_empty() || !model.mention_candidates.is_empty() {
                Ok(())
            } else {
                Err("No completion suggestions are open.".into())
            }
        });
        check_scene!(state.routes);
    }

    pub(super) fn binding_hint(&self, id: &str) -> Result<Option<String>, ()> {
        let app = self
            .foundation
            .try_borrow()
            .map_err(|_| ())?
            .app
            .as_ref()
            .and_then(|app| app.upgrade())
            .ok_or(())?;
        if self.model.try_borrow().is_err() {
            return Err(());
        }
        let origin = self.keyboard_interaction(&app);
        Ok(super::super::keyboard_surfaces::query_winners(&origin)
            .iter()
            .filter(|rule| rule.action.as_deref() == Some(id))
            .map(|rule| binding_label(&rule.key))
            .min_by_key(|label| label.len()))
    }

    pub(super) fn declare_keyboard_control(&self, widget: &impl Widget, context: &'static str) {
        self.foundation
            .borrow_mut()
            .controls
            .insert(widget.id(), (widget.downgrade(), context));
    }

    pub(super) fn keyboard_message_revision(
        &self,
        target: &message_interaction::Target,
    ) -> Option<u64> {
        let (_, message) = self.resolve_message_target(target)?;
        let mut hash = DefaultHasher::new();
        message.body.hash(&mut hash);
        message.edit_body.as_deref().hash(&mut hash);
        message.rich_body.as_ref().map(|body| body.revision).hash(&mut hash);
        message.own.hash(&mut hash);
        message.can_edit.hash(&mut hash);
        Some(hash.finish())
    }

    pub(super) fn keyboard_interaction(&self, app: &App) -> Interaction {
        let within = |root: u32| {
            let mut widget = app.focused();
            while let Some(control) = widget {
                if control.id() == root {
                    return true;
                }
                widget = control.parent();
            }
            false
        };
        let m = self.model.borrow();
        let mut interaction = Interaction {
            app_instance: app.instance_id(),
            instance: app.focus_generation().rotate_left(32) ^
                app.focused().map_or(0, |w| u64::from(w.id())),
            session: u64::from(app.root().id()),
            ..Default::default()
        };
        interaction.session = session_identity(
            app,
            m.view.as_ref(),
            self.foundation.borrow().session_epoch,
            self.foundation.borrow().client_session,
        );
        interaction
            .facts
            .insert(format!("client.instance:{}", self.foundation.borrow().client_session));
        interaction.path.push("app".into());
        if let Some(dialog) = m.dialog {
            interaction.path.push("dialog".into());
            interaction.target = Some(format!("dialog:{}", m.dialog_epoch));
            if dialog == Dialog::Upload {
                interaction.facts.insert("upload".into());
            }
            if dialog == Dialog::Help {
                interaction.facts.insert("help.visible".into());
            }
            let context = match dialog {
                Dialog::Palette => "palette",
                Dialog::Help => "help",
                Dialog::RoomPicker => {
                    if self.space_picker_is_open() {
                        "space_picker"
                    } else {
                        "room_picker"
                    }
                },
                Dialog::Image => "image",
                Dialog::Video => "video",
                Dialog::Audio => "audio",
                Dialog::Gallery => "gallery",
                Dialog::Recovery => "recovery",
                Dialog::Join => "join_room",
                Dialog::DirectMessage => "direct_message",
                Dialog::Upload => "upload",
                Dialog::Verification => "verification",
                Dialog::Logout => "logout",
                Dialog::Reaction => "reaction_picker",
                Dialog::Links => "message_links",
                Dialog::MessageFind => "conversation_search",
                Dialog::MessageDetails => "message_details",
                Dialog::ReadBy => "readers",
                Dialog::ReactionInfo => "reactions",
                Dialog::MessageActions => "message_actions",
            };
            if context != "dialog" {
                interaction.path.push(context.into());
            }
            if self.search.is_focused() {
                interaction.path.extend(["conversation_search.query".into()]);
            } else if self.finder_results.is_focused() {
                interaction.path.extend(["conversation_search.results".into()]);
            } else if self.read_by_filter.is_focused() {
                interaction
                    .path
                    .extend(["details.query".into(), format!("{context}.query")]);
            } else if self.modal_input.is_focused() {
                interaction.path.push("dialog.query".into());
                if context != "dialog" {
                    interaction.path.push(format!("{context}.query"));
                }
            } else if self.modal_list.is_focused() {
                interaction.path.push("dialog.results".into());
                if context != "dialog" {
                    interaction.path.push(format!("{context}.results"));
                }
            } else if self.modal_body.is_focused() {
                interaction.path.push("dialog.body".into());
                if context != "dialog" {
                    interaction.path.push(format!("{context}.body"));
                }
            }
        } else {
            interaction.path.push("chat".into());
            if self.composer.is_focused() {
                interaction.path.push("composer".into());
            } else if self.room_filter.is_focused() {
                interaction.path.push("room_search".into());
            } else if self.rooms.is_focused() {
                interaction.path.push("room_list".into());
                interaction.target = Some(self.rooms.interaction_target());
            } else if self.search.is_focused() {
                interaction.path.extend([
                    "conversation_search".into(),
                    "conversation_search.query".into(),
                ]);
            } else if self.finder_results.is_focused() {
                interaction.path.extend([
                    "conversation_search".into(),
                    "conversation_search.results".into(),
                ]);
            } else if app.focused().is_some_and(|w| {
                self.message_cards
                    .borrow()
                    .values()
                    .any(|card| card.upgrade().is_some_and(|card| card.id() == w.id()))
            }) {
                interaction.path.extend(["timeline".into(), "message".into()]);
            } else if within(self.space_rail.id()) {
                interaction.path.push("space_rail".into());
            } else if within(self.composer_frame.id()) {
                interaction.path.push("composer".into());
            } else if within(self.details.id()) {
                interaction.path.push("details".into());
                let page = if m.read_by_in_panel {
                    if m.reaction_info.is_some() {
                        "reactions"
                    } else {
                        "readers"
                    }
                } else if self.finder.borrow().shown && self.search.is_shown() {
                    "conversation_search"
                } else if self.inspector_visible() {
                    "message_details"
                } else {
                    "room_details"
                };
                interaction.path.push(page.into());
                if self.read_by_filter.is_focused() {
                    interaction.path.push("details.query".into());
                    interaction.path.push(format!("{page}.query"));
                } else if self.details_body.is_focused() {
                    interaction.path.push("details.body".into());
                    interaction.path.push(format!("{page}.body"));
                }
            }
        }
        if m.dialog.is_none() &&
            let Some(control) = app.focused() &&
            let Some((weak, context)) = self.foundation.borrow().controls.get(&control.id()) &&
            weak.upgrade().is_some()
        {
            interaction.path = vec![
                "app".into(),
                "chat".into(),
                "timeline".into(),
                (*context).into(),
            ];
        }
        if self.composer.is_focused() && self.model.borrow().dialog.is_none() {
            if self.mention_list.is_visible() {
                interaction.facts.insert("completion_visible".into());
            }
            if self.emoji_colon_available() {
                interaction.facts.insert("emoji_exact".into());
            }
        }
        if self.modal_list.is_focused() ||
            self.finder_results.is_focused() ||
            self.mention_list.is_focused() ||
            self.rooms.is_focused()
        {
            interaction.capabilities.insert("selectable".into());
        }
        if self.timeline.is_focused() ||
            self.details_body.is_focused() ||
            self.modal_body.is_focused() ||
            self.space_rail.is_focused() ||
            self.rooms.is_focused()
        {
            interaction.capabilities.insert("scrollable".into());
        }
        if app.focused().as_ref().is_some_and(components::is_activatable) {
            interaction.capabilities.insert("activatable".into());
        }
        if self.recovery_field.is_focused() {
            interaction.path.push("secret".into());
            interaction.capabilities.insert("secret_editable".into());
            interaction.facts.insert("editing".into());
        } else if app.focused().is_some_and(|w| w.element().is_editor()) {
            interaction.capabilities.insert("editable".into());
            interaction.facts.insert("editing".into());
        }
        drop(m);
        if app.selected_text().is_some() {
            interaction.facts.insert("text_selected".into());
        }
        if let Some(target) = self.invoking_message_target(app) {
            interaction.target =
                Some(format!("{:?}@{:?}", target, self.keyboard_message_revision(&target)));
            interaction.facts.insert("message_target".into());
            if self.resolve_message_target(&target).is_some_and(|(_, message)| {
                message.send_queue.as_ref().is_some_and(|q| q.error.is_some())
            }) {
                interaction.facts.insert("failed_send".into());
            }
        }
        if self.model.borrow().dialog == Some(Dialog::Image) &&
            let Some(viewer) = self.viewer.borrow().as_ref()
        {
            interaction.facts.insert(viewer.binding_identity());
            if viewer.canvas.is_focused() {
                interaction.facts.insert("image.canvas".into());
                interaction.capabilities.insert("scrollable".into());
            }
        }
        if self.model.borrow().dialog == Some(Dialog::Video) &&
            let Some(viewer) = self.video_viewer.borrow().as_ref()
        {
            interaction.facts.insert(viewer.binding_identity());
            if viewer.canvas.is_focused() {
                interaction.facts.insert("video.canvas".into());
            }
        }
        if self.model.borrow().dialog == Some(Dialog::Audio) &&
            let Some(viewer) = self.audio_viewer.borrow().as_ref()
        {
            interaction.facts.insert(viewer.binding_identity());
            if viewer.canvas.is_focused() {
                interaction.facts.insert("audio.canvas".into());
            }
        }
        self.navigation_facts(app, &mut interaction);
        interaction
    }

    pub(super) fn media_origin_guard(
        &self,
        app: &App,
    ) -> impl Fn(&super::super::keyboard::Invocation) -> Result<(), String> + 'static {
        let app = app.downgrade();
        let model = Rc::downgrade(&self.model);
        let state = Rc::downgrade(&self.foundation);
        move |invocation| {
            // Standalone viewer invocations carry their own media generation.
            let Some(epoch) = invocation
                .origin
                .target
                .as_deref()
                .and_then(|target| target.strip_prefix("dialog:"))
            else {
                return Ok(());
            };
            let app = app
                .upgrade()
                .ok_or("The originating application is no longer available.")?;
            let model = model
                .upgrade()
                .ok_or("The originating conversation is no longer available.")?;
            let state = state
                .upgrade()
                .ok_or("The originating interaction is no longer available.")?;
            let model = model.borrow();
            let state = state.borrow();
            if invocation.origin.session !=
                session_identity(
                    &app,
                    model.view.as_ref(),
                    state.session_epoch,
                    state.client_session,
                )
            {
                return Err("The originating interaction is no longer available.".into());
            }
            if epoch.parse::<u64>().ok() != Some(model.dialog_epoch) {
                return Err("The originating media dialog has been replaced.".into());
            }
            Ok(())
        }
    }

    pub(super) fn foundation_action_availability(
        &self,
        app: &App,
        id: &str,
        origin: &help_ui::Origin,
    ) -> Option<String> {
        if id.starts_with("user.") {
            return self.custom_action_origin_availability(app, origin).err();
        }
        if id.starts_with("editor.") ||
            id.starts_with("selection.") ||
            id.starts_with("control.") ||
            id.starts_with("completion.") ||
            id.starts_with("scroll.") ||
            id.starts_with("image.") ||
            id.starts_with("video.") ||
            id.starts_with("audio.")
        {
            if self.keyboard_interaction(app).session != origin.interaction.session {
                return Some("The originating interaction is no longer available.".into());
            }
            if origin.focus.as_ref().and_then(WeakWidget::upgrade).is_none_or(|control| {
                !dialog::is_attached(app, &control) ||
                    !control.is_shown() ||
                    !control.is_focusable()
            }) {
                return Some("The originating control is no longer available.".into());
            }
            if let Some(epoch) = origin
                .interaction
                .target
                .as_deref()
                .and_then(|target| target.strip_prefix("dialog:")) &&
                epoch.parse::<u64>().ok() != Some(self.model.borrow().dialog_epoch)
            {
                return Some("The originating dialog has been replaced.".into());
            }
        }
        if id.starts_with("image.") &&
            self.viewer.borrow().as_ref().is_none_or(|viewer| {
                !origin.interaction.facts.contains(&viewer.binding_identity())
            })
        {
            return Some("The original image has been replaced.".into());
        }
        if id.starts_with("video.") &&
            self.video_viewer.borrow().as_ref().is_none_or(|viewer| {
                !origin.interaction.facts.contains(&viewer.binding_identity())
            })
        {
            return Some("The original video has been replaced.".into());
        }
        if id.starts_with("audio.") &&
            self.audio_viewer.borrow().as_ref().is_none_or(|viewer| {
                !origin.interaction.facts.contains(&viewer.binding_identity())
            })
        {
            return Some("The original audio has been replaced.".into());
        }
        if id.starts_with("message.") {
            if self.keyboard_interaction(app).session != origin.interaction.session {
                return Some("The originating conversation is no longer available.".into());
            }
            let Some(target) = &origin.message else {
                return Some("Choose a message before invoking this action.".into());
            };
            let Some((_, message)) = self.resolve_message_target(target) else {
                return Some("That message is no longer available.".into());
            };
            if self.keyboard_message_revision(target) != origin.message_revision {
                return Some("That message changed. Open its actions again.".into());
            }
            if let Some(local) =
                commands::action_from_id(id).and_then(|action| commands::message_action(&action)) &&
                let Some(reason) = message_interaction::unavailable_reason(
                    &message,
                    local,
                    self.spoilers_revealed(&message),
                )
            {
                return Some(reason);
            }
        }
        None
    }

    pub(super) fn foundation_effective(
        &self,
        origin: &Interaction,
    ) -> Vec<super::super::keyboard::Rule> {
        super::super::keyboard_surfaces::query_all(origin)
    }

    pub(super) fn foundation_route(&self, app: &App, key: &KeyEvent) -> Selection<&'static str> {
        self.foundation
            .borrow()
            .routes
            .dispatch(key, self.keyboard_interaction(app))
    }

    pub(super) fn foundation_shortcut(&self, app: &App, key: &KeyEvent) -> Selection<Action> {
        let interaction = self.keyboard_interaction(app);
        super::super::keyboard_surfaces::begin_event(key, interaction.clone());
        self.foundation.borrow().shared.dispatch(key, interaction)
    }

    pub(super) fn bind_foundation_editors(&self, app: &App) {
        let bindings = SurfaceBindings::new(composer_specs());
        bindings.set_target(self.composer.downgrade());
        bindings.set_app_instance(app.instance_id());
        let model = Rc::downgrade(&self.model);
        let state = Rc::downgrade(&self.foundation);
        let weak_app = app.downgrade();
        let control = self.composer.downgrade();
        bindings.set_availability(move |_, invocation| {
            let (Some(model), Some(state), Some(app), Some(control)) =
                (model.upgrade(), state.upgrade(), weak_app.upgrade(), control.upgrade())
            else {
                return Err("The originating editor is no longer available.".into());
            };
            if !dialog::is_attached(&app, &control) ||
                !control.is_shown() ||
                invocation.origin.session !=
                    session_identity(
                        &app,
                        model.borrow().view.as_ref(),
                        state.borrow().session_epoch,
                        state.borrow().client_session,
                    )
            {
                return Err("The originating editor session is no longer available.".into());
            }
            Ok(())
        });
        self.composer.set_keymap(opentui::input::Keymap::new());
        let ui = self.clone();
        let pending = bindings.clone();
        self.composer.on_paste(move |_, _| pending.cancel_pending());
        self.composer.on_key(move |cx, key| {
            let selection = bindings.dispatch(key, ui.keyboard_interaction(cx));
            if selection.consumed() {
                match selection {
                    Selection::Action(EditorAction::Submit) => ui.send(cx),
                    Selection::Action(action) => {
                        ui.composer.perform(action);
                    },
                    Selection::Unavailable(reason) => ui.set_status(reason),
                    _ => {},
                }
                cx.prevent_default();
                cx.stop_propagation();
            }
        });
        for (input, context) in [
            (&self.room_filter, "room_search"),
            (&self.search, "conversation_search.query"),
            (&self.modal_input, "dialog.query"),
            (&self.read_by_filter, "details.query"),
        ] {
            let ui = self.clone();
            super::super::keyboard_surfaces::bind_input_with_origin(
                app,
                input,
                context,
                move |app| ui.keyboard_interaction(app),
            );
        }
        for (select, context) in [
            (&self.modal_list, "dialog.results"),
            (&self.finder_results, "conversation_search.results"),
        ] {
            let ui = self.clone();
            super::super::keyboard_surfaces::bind_select_with_origin(
                app,
                select,
                context,
                move |app| ui.keyboard_interaction(app),
            );
        }
        for (scroll, context) in [
            (&self.timeline, "timeline"),
            (&self.details_body, "details.body"),
            (&self.modal_body, "dialog.body"),
            (&self.space_rail, "space_rail"),
        ] {
            let ui = self.clone();
            let navigation_ui = self.clone();
            super::super::keyboard_surfaces::bind_scroll_with_navigation(
                app,
                scroll,
                context,
                move |app| ui.keyboard_interaction(app),
                move |app, operation, rows| {
                    if context != "timeline" {
                        return;
                    }
                    let direction = match operation {
                        ScrollAction::Up | ScrollAction::PageUp | ScrollAction::Top => {
                            HistoryDirection::Older
                        },
                        ScrollAction::Down | ScrollAction::PageDown | ScrollAction::Bottom => {
                            HistoryDirection::Newer
                        },
                        ScrollAction::Left | ScrollAction::Right => return,
                    };
                    if let Some(rows) = rows {
                        navigation_ui.record_history_scroll_delta(rows);
                    } else {
                        navigation_ui.cancel_history_anchor_restore();
                    }
                    navigation_ui.arm_history_scroll(app, direction);
                },
            );
        }
        let ui = self.clone();
        app.on_paste(move |_, _| {
            let state = ui.foundation.borrow();
            state.messages.cancel_pending();
            state.completion.cancel_pending();
            state.shared.cancel_pending();
            state.references.cancel_pending();
            state.routes.cancel_pending();
            ui.cancel_navigation_pending();
        });
    }

    pub(super) fn handle_foundation_completion_key(&self, app: &App, key: &KeyEvent) -> bool {
        if !self.composer.is_focused() || self.model.borrow().dialog.is_some() {
            return false;
        }
        let mut interaction = self.keyboard_interaction(app);
        if self.mention_list.is_visible() {
            interaction.facts.insert("completion_visible".into());
        }
        if self.emoji_colon_available() {
            interaction.facts.insert("emoji_exact".into());
        }
        let selection = self.foundation.borrow().completion.dispatch(key, interaction);
        let consumed = selection.consumed();
        match selection {
            Selection::Action("previous") => {
                self.mention_list.perform(SelectAction::MoveUp);
            },
            Selection::Action("next") => {
                self.mention_list.perform(SelectAction::MoveDown);
            },
            Selection::Action("accept") => self.accept_mention(app),
            Selection::Action("dismiss") => self.dismiss_mentions(),
            Selection::Action("colon") => {
                self.complete_emoji_on_colon(app);
            },
            Selection::Unavailable(reason) => self.set_status(reason),
            _ => {},
        }
        consumed
    }

    fn emoji_colon_available(&self) -> bool {
        if self
            .composer
            .view()
            .selection()
            .ok()
            .flatten()
            .is_some_and(|(a, b)| a != b)
        {
            return false;
        }
        let text = self.composer.text();
        let Ok(cursor) = self
            .composer
            .buffer()
            .cell_offset_to_byte_index(self.composer.cursor_offset())
        else {
            return false;
        };
        if text[cursor..].starts_with(':') {
            emoji_completion::closed_completion(&text, cursor + 1).is_some()
        } else {
            let mut typed = text;
            typed.insert(cursor, ':');
            emoji_completion::closed_completion(&typed, cursor + 1).is_some()
        }
    }

    pub(super) fn handle_foundation_message_key(&self, app: &App, key: &KeyEvent) -> bool {
        if app.selected_text().is_some() {
            return false;
        }
        let focused = self.focused_message_target(app);
        let Some(target) = focused.clone().or_else(|| self.invoking_message_target(app)) else {
            return false;
        };
        let interaction = self.keyboard_interaction(app);
        let selection = if focused.is_some() {
            self.foundation.borrow().messages.dispatch(key, interaction)
        } else {
            self.foundation.borrow().references.dispatch(key, interaction)
        };
        let consumed = selection.consumed();
        match selection {
            Selection::Action(operation) => {
                match operation {
                    Operation::Message(action) => self.execute_message_action(app, &target, action),
                    Operation::First => self.jump_message_edge(app, false),
                    Operation::Last => self.jump_message_edge(app, true),
                    Operation::HalfUp => self.jump_message_half_page(app, &target, false),
                    Operation::HalfDown => self.jump_message_half_page(app, &target, true),
                    Operation::RowsUp(rows) => self.scroll_message_rows(app, &target, false, rows),
                    Operation::RowsDown(rows) => self.scroll_message_rows(app, &target, true, rows),
                    Operation::Search => self.open_search(app),
                    Operation::Older => self.load_earlier_messages(app),
                    Operation::Compose => {
                        self.model.borrow_mut().selected_message = None;
                        self.render_message_actions(app);
                        self.composer.focus();
                    },
                    Operation::Actions => self.open_message_actions(app, target),
                    Operation::Back => self.back_to_reference(app),
                    Operation::Select => {
                        let card =
                            self.message_cards.borrow().get(&target).and_then(WeakWidget::upgrade);
                        self.select_message_target(app, &target, card, true);
                    },
                    Operation::Next | Operation::Previous | Operation::MoveBy(_) => {
                        let targets = self.visible_message_targets();
                        if let Some(index) =
                            targets.iter().position(|candidate| *candidate == target)
                        {
                            let delta = match operation {
                                Operation::Previous => -1,
                                Operation::MoveBy(steps) => steps,
                                _ => 1,
                            };
                            let next = (index as i64 + delta)
                                .clamp(0, targets.len().saturating_sub(1) as i64)
                                as usize;
                            self.cancel_history_anchor_restore();
                            self.focus_message_target(app, &targets[next]);
                            self.arm_history_scroll(
                                app,
                                if delta < 0 {
                                    HistoryDirection::Older
                                } else {
                                    HistoryDirection::Newer
                                },
                            );
                        }
                    },
                }
            },
            Selection::Unavailable(reason) => self.set_status(reason),
            _ => {},
        }
        consumed
    }
}

#[cfg(test)]
mod tests {
    use opentui::testing::TestApp;

    use super::*;

    fn setup() -> (TestApp, ClientUi) {
        let app = TestApp::with_options(140, 38, appearance::options());
        let ui = ClientUi::build(&app, "@you:example.org", None, true);
        ui.receive(&app, BackendEvent::Snapshot(super::super::super::demo::snapshot()));
        let mut snapshot = ui.model.borrow().snapshot.clone();
        snapshot.view = ui.model.borrow().view.clone();
        snapshot.messages = (0..30)
            .map(|n| {
                MessageItem {
                    id: Some(format!("$foundation{n}")),
                    body: format!("Message {n}"),
                    own: true,
                    can_edit: true,
                    ..Default::default()
                }
            })
            .collect();
        ui.receive(&app, BackendEvent::Snapshot(snapshot));
        ui.composer.focus();
        app.type_text("Keep draft");
        app.render();
        (app, ui)
    }

    struct ResetCustomActions;
    impl Drop for ResetCustomActions {
        fn drop(&mut self) {
            super::super::super::preference_profiles::reset_for_test();
        }
    }

    fn load_custom_actions(root: &std::path::Path) {
        use clap::Parser;
        let path = root.join("config.lua");
        std::fs::write(&path, format!(r#"
            local ode=require('ode')
            ode.set('storage.data_directory',{data:?})
            ode.set('storage.cache_directory',{cache:?})
            ode.action('user.signature', function(ctx, text)
                ctx.composer:insert(text)
            end, {{title='Insert test signature',context='composer',argument={{type='string',default=' DEFAULT'}}}})
            ode.action('user.failure', function(ctx)
                ctx.composer:insert('DISCARDED_INSERT')
                error('private-action-canary')
            end, {{title='Fail safely',context='composer'}})
            ode.keymap('test',function(map)
                map:bind('composer','alt+s','user.signature',{{argument=' OVERRIDE'}})
                map:bind('composer','alt+x','user.failure')
                map:bind('composer','x','user.signature')
            end)
            ode.use_keymaps('test')
        "#, data=root.join("data"),cache=root.join("cache"))).unwrap();
        let cli = crate::cli::Ode::parse_from(["ode", "--config", path.to_str().unwrap()]);
        let location = crate::config::ConfigLocation::from_cli(&cli).unwrap();
        super::super::super::preference_profiles::initialize(&location).unwrap();
    }

    #[test]
    fn lua_custom_actions_use_real_composer_palette_help_and_atomic_effects() {
        let _reset = ResetCustomActions;
        let root = tempfile::tempdir().unwrap();
        load_custom_actions(root.path());
        let (app, ui) = setup();
        app.press("alt+s");
        assert_eq!(ui.composer.text(), "Keep draft OVERRIDE");
        assert_eq!(ui.model.borrow().draft.text, ui.composer.text());
        app.press("ctrl+shift+p");
        app.type_text("Insert test signature");
        assert!(
            ui.model
                .borrow()
                .palette_actions
                .iter()
                .any(|action| matches!(action,Action::Custom{id,..} if id=="user.signature"))
        );
        app.press("enter");
        assert_eq!(ui.composer.text(), "Keep draft OVERRIDE DEFAULT");
        app.press("ctrl+z");
        assert_eq!(ui.composer.text(), "Keep draft OVERRIDE");
        app.press("ctrl+shift+z");
        assert_eq!(ui.composer.text(), "Keep draft OVERRIDE DEFAULT");
        assert!(ui.model.borrow().pending.is_empty());
        app.press("alt+x");
        assert_eq!(ui.composer.text(), "Keep draft OVERRIDE DEFAULT");
        assert!(ui.status.text().contains("Lua action failed"));
        assert!(!ui.status.text().contains("private-action-canary"));
        app.press("f1");
        assert!(app.render().text().contains("Insert test signature"));
        app.press("escape");
        app.press("ctrl+p");
        let before = ui.modal_input.value();
        app.press("alt+s");
        assert_eq!(ui.modal_input.value(), before);
        assert_eq!(ui.composer.text(), "Keep draft OVERRIDE DEFAULT");
    }

    #[test]
    fn lua_custom_action_unavailability_consumes_and_stale_palette_does_not_retarget() {
        let _reset = ResetCustomActions;
        let root = tempfile::tempdir().unwrap();
        load_custom_actions(root.path());
        let (app, ui) = setup();
        ui.model.borrow_mut().connection_status = ConnectionStatus::SessionExpired;
        app.press("x");
        assert_eq!(
            ui.composer.text(),
            "Keep draft",
            "selected unavailable custom action must prevent native text insertion"
        );
        assert!(ui.status.text().contains("conversation"));
        ui.model.borrow_mut().connection_status = ConnectionStatus::Connected;
        app.press("ctrl+shift+p");
        app.type_text("Insert test signature");
        ui.foundation.borrow_mut().session_epoch += 1;
        app.press("enter");
        assert_eq!(ui.composer.text(), "Keep draft");
        assert!(ui.status.text().contains("originating conversation"));
    }

    #[test]
    fn message_chords_reset_across_instances_and_content_replacement() {
        let (app, ui) = setup();
        let targets = ui.visible_message_targets();
        ui.focus_message_target(&app, &targets[10]);
        app.press("g");
        ui.focus_message_target(&app, &targets[20]);
        app.press("g");
        assert_eq!(ui.focused_message_target(&app), Some(targets[20].clone()));
        app.press("g");
        assert_eq!(ui.focused_message_target(&app), Some(targets[0].clone()));
        ui.focus_message_target(&app, &targets[10]);
        app.press("g");
        let mut snapshot = ui.model.borrow().snapshot.clone();
        snapshot.messages[10].body = "Changed entity content".into();
        snapshot.view = ui.model.borrow().view.clone();
        ui.receive(&app, BackendEvent::Snapshot(snapshot));
        app.press("g");
        assert_eq!(ui.focused_message_target(&app), Some(targets[10].clone()));
        assert_eq!(ui.composer.text(), "Keep draft");
    }

    #[test]
    fn unavailable_edit_consumes_and_palette_does_not_retarget_after_mutation() {
        let (app, ui) = setup();
        let targets = ui.visible_message_targets();
        ui.focus_message_target(&app, &targets[5]);
        let mut snapshot = ui.model.borrow().snapshot.clone();
        snapshot.messages[5].can_edit = false;
        snapshot.view = ui.model.borrow().view.clone();
        ui.receive(&app, BackendEvent::Snapshot(snapshot));
        app.press("f2");
        assert!(ui.status.text().contains("no longer available"));
        assert_eq!(ui.composer.text(), "Keep draft");
        assert_eq!(ui.model.borrow().draft.edit, None);
        app.press("ctrl+shift+p");
        app.type_text("Reply to message");
        let mut snapshot = ui.model.borrow().snapshot.clone();
        snapshot.messages[5].body = "New revision".into();
        snapshot.view = ui.model.borrow().view.clone();
        ui.receive(&app, BackendEvent::Snapshot(snapshot));
        app.press("enter");
        assert_eq!(ui.model.borrow().draft.reply, None);
        assert!(ui.status.text().contains("changed"));
    }
    #[test]
    fn complete_client_default_generation_and_contextual_override_activate_coherently() {
        use super::super::super::keyboard::{Removal, Rule};
        use super::super::super::keyboard_surfaces::prepare_all;
        let (app, ui) = setup();
        let origin = ui.keyboard_interaction(&app);
        ui.navigation_effective(&origin);
        prepare_all(&[], &[])
            .expect("all client defaults form one valid generation")
            .activate()
            .unwrap();
        let mut rule = Rule::new("composer", "ctrl+p", "editor.move_left");
        rule.provider = 3;
        rule.source = "actual client test provider".into();
        prepare_all(&[rule], &[]).unwrap().activate().unwrap();
        ui.composer.focus();
        app.press("end");
        app.press("ctrl+p");
        app.type_text("X");
        assert_eq!(
            ui.model.borrow().dialog,
            None,
            "winning editor override suppresses captured room picker"
        );
        assert_eq!(ui.composer.text(), "Keep drafXt");
        let removal = Removal {
            context: "composer".into(),
            provider: 3,
            action: Some("composer.send".into()),
            key: Some("enter".into()),
        };
        prepare_all(&[], &[removal]).unwrap().activate().unwrap();
        app.press("enter");
        assert_eq!(
            ui.composer.text(),
            "Keep drafXt",
            "unbound send does not reappear through native editor map"
        );
        prepare_all(&[], &[]).unwrap().activate().unwrap();
        app.press("ctrl+p");
        assert_eq!(ui.model.borrow().dialog, Some(Dialog::RoomPicker));
        prepare_all(&[], &[])
            .expect("new and reopened surfaces join the valid generation")
            .activate()
            .unwrap();
    }

    #[test]
    fn typed_builtin_arguments_validate_and_resolve_live_targets() {
        use super::super::super::keyboard::{Argument, Rule};
        use super::super::super::keyboard_surfaces::prepare_all;
        let (app, ui) = setup();
        let targets = ui.visible_message_targets();
        ui.focus_message_target(&app, &targets[10]);
        let mut movement = Rule::new("message", "alt+j", "selection.move");
        movement.provider = 3;
        movement.argument = Argument::Integer(3);
        prepare_all(&[movement.clone()], &[]).unwrap().activate().unwrap();
        app.press("alt+j");
        assert_eq!(ui.focused_message_target(&app), Some(targets[13].clone()));
        let mut invalid = movement;
        invalid.argument = Argument::Text("three".into());
        assert!(prepare_all(&[invalid], &[]).is_err());
        app.press("alt+j");
        assert_eq!(ui.focused_message_target(&app), Some(targets[16].clone()));
        ui.composer.focus();
        let old_view = ui.model.borrow().view.clone();
        let mut room = Rule::new("composer", "alt+r", "room.select");
        room.provider = 3;
        room.argument = Argument::Text("!missing:example.org".into());
        prepare_all(&[room], &[]).unwrap().activate().unwrap();
        app.press("alt+r");
        assert_eq!(ui.model.borrow().view, old_view);
        assert!(ui.status.text().contains("no longer available in this account"));
        prepare_all(&[], &[]).unwrap().activate().unwrap();
    }
    #[test]
    fn media_discovery_rejects_replaced_dialog_and_session_origins() {
        let (app, ui) = setup();
        let mut origin = help_ui::Origin {
            interaction: ui.keyboard_interaction(&app),
            focus: Some(ui.composer.downgrade()),
            ..Default::default()
        };
        origin.interaction.target = Some(format!("dialog:{}", ui.model.borrow().dialog_epoch));
        origin
            .interaction
            .facts
            .insert(ui.viewer.borrow().as_ref().unwrap().binding_identity());
        origin
            .interaction
            .facts
            .insert(ui.video_viewer.borrow().as_ref().unwrap().binding_identity());
        for action in ["image.zoom_in", "video.toggle", "selection.next"] {
            assert_eq!(ui.foundation_action_availability(&app, action, &origin), None);
        }
        let invocation = super::super::super::keyboard::Invocation {
            action: "image.zoom_in".into(),
            argument: super::super::super::keyboard::Argument::None,
            origin: origin.interaction.clone(),
            target: origin.interaction.target.clone(),
        };
        let guard = ui.media_origin_guard(&app);
        assert!(guard(&invocation).is_ok());
        origin
            .interaction
            .facts
            .remove(&ui.viewer.borrow().as_ref().unwrap().binding_identity());
        assert!(
            ui.foundation_action_availability(&app, "image.zoom_in", &origin)
                .unwrap()
                .contains("image")
        );
        origin
            .interaction
            .facts
            .insert(ui.viewer.borrow().as_ref().unwrap().binding_identity());
        ui.model.borrow_mut().dialog_epoch += 1;
        assert!(guard(&invocation).unwrap_err().contains("replaced"));
        for action in ["image.zoom_in", "video.toggle", "selection.next"] {
            assert!(
                ui.foundation_action_availability(&app, action, &origin)
                    .unwrap()
                    .contains("replaced")
            );
        }
        origin.interaction.session ^= 1;
        assert!(
            ui.foundation_action_availability(&app, "image.zoom_in", &origin)
                .unwrap()
                .contains("interaction")
        );
    }
    #[test]
    fn rebuilt_client_scene_rejects_old_capture_and_direct_invocation() {
        let (app, old) = setup();
        let origin = old.keyboard_interaction(&app);
        app.root().clear();
        let current = ClientUi::build(&app, "@you:example.org", None, true);
        assert_ne!(origin.session, current.keyboard_interaction(&app).session);
        assert!(
            old.foundation
                .borrow()
                .shared
                .availability("help.shortcuts", origin.clone())
                .is_err()
        );
        assert!(
            current
                .foundation
                .borrow()
                .shared
                .availability("help.shortcuts", origin)
                .is_err()
        );
        app.press("f1");
        assert_eq!(current.model.borrow().dialog, Some(Dialog::Help));
        assert_eq!(old.model.borrow().dialog, None);
    }
    struct ResetConfiguration;
    impl Drop for ResetConfiguration {
        fn drop(&mut self) {
            super::super::super::keyboard_surfaces::prepare_configuration(
                &crate::keyboard_config::Compiled::default(),
            )
            .unwrap()
            .activate()
            .unwrap();
        }
    }

    #[test]
    fn public_configuration_drives_real_widgets_and_preserves_completion_and_queries() {
        let _reset = ResetConfiguration;
        let document = serde_json::from_value(serde_json::json!({
            "bind":[
                {"context":"composer","keys":["enter"],"action":"editor.newline"},
                {"context":"composer","keys":["ctrl+enter"],"action":"composer.send"},
                {"context":"message","keys":["j"],"action":"selection.previous"},
                {"context":"message","keys":["g 3"],"action":"selection.move","argument":3},
                {"context":"room_picker.results","keys":["alt+z"],"action":"selection.last"}
            ],
            "unbind":[{"context":"composer","action":"composer.send"}]
        }))
        .unwrap();
        let compiled = crate::keyboard_config::compile(&[crate::keyboard_config::Layer {
            source: "widget config.toml".into(),
            origins: Default::default(),
            document,
        }])
        .unwrap();
        super::super::super::keyboard_surfaces::prepare_configuration(&compiled)
            .unwrap()
            .activate()
            .unwrap();
        let (app, ui) = setup();
        let targets = ui.visible_message_targets();
        ui.focus_message_target(&app, &targets[10]);
        app.press("j");
        assert_eq!(ui.focused_message_target(&app), Some(targets[9].clone()));
        app.press("g");
        app.press("3");
        assert_eq!(ui.focused_message_target(&app), Some(targets[12].clone()));
        ui.composer.focus();
        ui.composer.perform(EditorAction::SelectAll);
        app.press("backspace");
        app.paste(":thumbsup:");
        assert!(ui.mention_list.is_visible());
        app.press("enter");
        assert_eq!(ui.composer.text(), "👍");
        app.press("enter");
        assert_eq!(ui.composer.text(), "👍\n");
        app.press("alt+enter");
        assert_eq!(
            ui.composer.text(),
            "👍\n",
            "action-wide unbind removes Alt+Enter without losing own Ctrl+Enter"
        );
        app.press("ctrl+enter");
        assert_eq!(ui.composer.text(), "");
        app.press("ctrl+p");
        app.type_text("g3");
        assert_eq!(ui.modal_input.value(), "g3");
        app.press("escape");
        app.press("ctrl+p");
        ui.modal_list.focus();
        app.press("alt+z");
        assert_eq!(ui.modal_list.selected() + 1, ui.modal_list.option_count());
    }

    #[test]
    fn invalid_public_replacement_keeps_live_configured_keys_and_discovery() {
        let _reset = ResetConfiguration;
        let document=serde_json::from_value(serde_json::json!({"bind":[{"context":"composer","keys":["enter"],"action":"editor.newline"}]})).unwrap();
        let compiled = crate::keyboard_config::compile(&[crate::keyboard_config::Layer {
            source: "valid.toml".into(),
            origins: Default::default(),
            document,
        }])
        .unwrap();
        super::super::super::keyboard_surfaces::prepare_configuration(&compiled)
            .unwrap()
            .activate()
            .unwrap();
        let (app, ui) = setup();
        let before = ui.foundation_effective(&ui.keyboard_interaction(&app));
        let document=serde_json::from_value(serde_json::json!({"bind":[{"context":"composer","keys":["g","g g"],"action":"composer.send"}]})).unwrap();
        assert!(
            crate::keyboard_config::compile(&[crate::keyboard_config::Layer {
                source: "invalid.toml".into(),
                origins: Default::default(),
                document
            }])
            .is_err()
        );
        assert_eq!(ui.foundation_effective(&ui.keyboard_interaction(&app)), before);
        app.press("enter");
        assert_eq!(ui.composer.text(), "Keep draft\n");
    }

    #[test]
    fn configured_unavailable_actions_consume_typing_and_empty_clear_is_quiet() {
        let _reset = ResetConfiguration;
        let document = serde_json::from_value(serde_json::json!({"bind":[
            {"context":"room_picker.query","keys":["z"],"action":"picker.back"},
            {"context":"help.query","keys":["x"],"action":"help.query.clear"},
            {"context":"composer","keys":["z"],"action":"completion.accept"},
            {"context":"composer","keys":["s"],"action":"search.source"},
            {"context":"composer","keys":["n"],"action":"search.next"},
            {"context":"composer","keys":["c"],"action":"context.close"},
            {"context":"recovery.body","keys":["z"],"action":"recovery.submit"}
        ]}))
        .unwrap();
        let compiled = crate::keyboard_config::compile(&[crate::keyboard_config::Layer {
            source: "unavailable.toml".into(),
            origins: Default::default(),
            document,
        }])
        .unwrap();
        super::super::super::keyboard_surfaces::prepare_configuration(&compiled)
            .unwrap()
            .activate()
            .unwrap();
        let (app, ui) = setup();
        app.type_text("z");
        assert_eq!(ui.composer.text(), "Keep draft");
        assert!(ui.status.text().contains("suggestions"));
        for key in ["s", "n", "c"] {
            app.type_text(key);
            assert_eq!(ui.composer.text(), "Keep draft", "unavailable {key} must not insert");
        }
        assert!(ui.status.text().contains("readers panel"));
        app.press("ctrl+p");
        assert!(!ui.room_picker_all_rooms());
        app.type_text("z");
        assert_eq!(ui.modal_input.value(), "");
        assert!(ui.status.text().contains("broader room search"));
        app.press("f1");
        assert_eq!(ui.model.borrow().dialog, Some(Dialog::Help));
        assert!(ui.keyboard_interaction(&app).facts.contains("help.visible"));
        app.type_text("x");
        assert_eq!(ui.modal_input.value(), "");
        assert_eq!(ui.model.borrow().dialog, Some(Dialog::Help));
        app.press("escape");
        ui.open_dialog(&app, Dialog::Recovery);
        ui.modal_body.focusable(true).focus();
        app.type_text("z");
        assert!(ui.status.text().contains("recovery secret field"));
    }
    #[test]
    fn default_navigation_counts_move_items_without_configuration_and_preserve_typing() {
        let _reset = ResetCustomActions;
        super::super::super::preference_profiles::reset_for_test();
        let (app, ui) = setup();
        let targets = ui.visible_message_targets();
        ui.focus_message_target(&app, &targets[10]);
        app.type_text("3k");
        assert_eq!(ui.focused_message_target(&app), Some(targets[7].clone()));
        app.type_text("3j");
        assert_eq!(ui.focused_message_target(&app), Some(targets[10].clone()));
        app.press("j");
        assert_eq!(ui.focused_message_target(&app), Some(targets[11].clone()));
        ui.composer.focus();
        app.type_text("12j");
        assert_eq!(ui.composer.text(), "Keep draft12j");
        app.press("ctrl+p");
        app.type_text("3k");
        assert_eq!(ui.modal_input.value(), "3k");
    }

    #[test]
    fn directional_binding_amount_is_overridden_by_typed_prefix() {
        let _reset = ResetCustomActions;
        super::super::super::preference_profiles::reset_for_test();
        let document = serde_json::from_value(serde_json::json!({"bind":[
            {"context":"message","keys":["j"],"action":"selection.next","argument":10}
        ]}))
        .unwrap();
        let compiled = crate::keyboard_config::compile(&[crate::keyboard_config::Layer {
            source: "directional-amount.lua".into(),
            document,
            origins: Default::default(),
        }])
        .unwrap();
        super::super::super::keyboard_surfaces::prepare_configuration(&compiled)
            .unwrap()
            .activate()
            .unwrap();
        let (app, ui) = setup();
        let targets = ui.visible_message_targets();
        ui.focus_message_target(&app, &targets[0]);
        app.press("j");
        assert_eq!(ui.focused_message_target(&app), Some(targets[10].clone()));
        app.type_text("3j");
        assert_eq!(ui.focused_message_target(&app), Some(targets[13].clone()));
    }

    #[test]
    fn query_navigation_honors_binding_amount_without_intercepting_digits() {
        let _reset = ResetCustomActions;
        super::super::super::preference_profiles::reset_for_test();
        let document = serde_json::from_value(serde_json::json!({"bind":[
            {"context":"dialog.query","keys":["down"],"action":"selection.next","argument":3}
        ]}))
        .unwrap();
        let compiled = crate::keyboard_config::compile(&[crate::keyboard_config::Layer {
            source: "query-amount.lua".into(),
            document,
            origins: Default::default(),
        }])
        .unwrap();
        super::super::super::keyboard_surfaces::prepare_configuration(&compiled)
            .unwrap()
            .activate()
            .unwrap();
        let (app, ui) = setup();
        ui.execute_action(&app, Action::Palette);
        app.render();
        let initial = ui.modal_list.selected();
        assert!(ui.modal_list.option_count() > initial + 3);
        app.press("down");
        assert_eq!(ui.modal_list.selected(), initial + 3);
        app.type_text("12");
        assert_eq!(ui.modal_input.value(), "12");
        ui.execute_action(&app, Action::Help);
        app.render();
        ui.modal_input.focus();
        app.press("down");
        assert!(ui.modal_input.is_focused());
        assert!(ui.status.text().contains("no selectable results"));
    }

    #[test]
    fn room_picker_counts_selectable_items_and_emits_one_change() {
        let _reset = ResetCustomActions;
        super::super::super::preference_profiles::reset_for_test();
        let document = serde_json::from_value(serde_json::json!({"bind":[
            {"context":"room_picker.query","keys":["down"],"action":"selection.next","argument":2},
            {"context":"room_picker.query","keys":["up"],"action":"selection.previous","argument":2}
        ]}))
        .unwrap();
        let compiled = crate::keyboard_config::compile(&[crate::keyboard_config::Layer {
            source: "picker-amount.lua".into(),
            document,
            origins: Default::default(),
        }])
        .unwrap();
        super::super::super::keyboard_surfaces::prepare_configuration(&compiled)
            .unwrap()
            .activate()
            .unwrap();
        let (app, ui) = setup();
        app.press("ctrl+p");
        ui.room_picker.borrow_mut().entries = vec![
            "room:a".into(),
            "group:other".into(),
            "room:b".into(),
            "room:c".into(),
        ];
        ui.modal_list.options(vec!["A", "Other rooms", "B", "C"]).select(0);
        let changes = Rc::new(Cell::new(0));
        let changed = changes.clone();
        ui.modal_list.on_change(move |_, _, _| changed.set(changed.get() + 1));
        app.press("down");
        assert_eq!(ui.modal_list.selected(), 3, "two items skip the structural heading");
        assert_eq!(changes.get(), 1);
        app.press("up");
        assert_eq!(ui.modal_list.selected(), 0);
        assert_eq!(changes.get(), 2);
    }

    #[test]
    fn message_scroll_defaults_use_live_terminal_rows_and_explicit_one_stays_one() {
        let _reset = ResetCustomActions;
        super::super::super::preference_profiles::reset_for_test();
        let (app, ui) = setup();
        let targets = ui.visible_message_targets();
        ui.focus_message_target(&app, &targets[8]);
        app.render();
        let (_, initial) = ui.timeline.scroll_position();
        let half = (f64::from(ui.timeline.viewport_rect().height) / 2.0).floor().max(1.0);
        app.press("ctrl+d");
        app.render();
        let (_, after_half) = ui.timeline.scroll_position();
        assert_eq!(after_half - initial, half);
        app.type_text("1");
        app.press("ctrl+d");
        app.render();
        assert_eq!(ui.timeline.scroll_position().1 - after_half, 1.0);
        app.resize(140, 26);
        app.render();
        let resized_half = (f64::from(ui.timeline.viewport_rect().height) / 2.0).floor().max(1.0);
        assert!(resized_half < half);
        let before = ui.timeline.scroll_position().1;
        app.press("ctrl+u");
        app.render();
        assert_eq!(before - ui.timeline.scroll_position().1, resized_half);
        assert_eq!(ui.composer.text(), "Keep draft");
    }

    #[test]
    fn message_scroll_pref_switch_and_binding_prefix_precedence_are_live() {
        let _reset = ResetCustomActions;
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("config.lua");
        std::fs::write(
            &entry,
            format!(
                r#"
            local ode=require('ode')
            ode.set('storage.data_directory', {data:?})
            ode.set('storage.cache_directory', {cache:?})
            ode.set('default_profile','short')
            ode.keymap('scroll', function(map)
                map:bind('message','x','viewport.scroll_down',{{argument=10}})
            end)
            ode.use_keymaps('scroll')
            ode.profile('short',function(p) p:set('navigation.scroll_lines',3) end)
            ode.profile('long',function(p) p:set('navigation.scroll_lines',7) end)
        "#,
                data = root.path().join("data"),
                cache = root.path().join("cache")
            ),
        )
        .unwrap();
        let cli = <crate::cli::Ode as clap::Parser>::parse_from([
            "ode",
            "--config",
            entry.to_str().unwrap(),
        ]);
        let location = crate::config::ConfigLocation::from_cli(&cli).unwrap();
        super::super::super::preference_profiles::initialize(&location).unwrap();
        let (app, ui) = setup();
        let targets = ui.visible_message_targets();
        ui.focus_message_target(&app, &targets[8]);
        app.render();
        let before = ui.timeline.scroll_position().1;
        app.press("ctrl+d");
        app.render();
        assert_eq!(ui.timeline.scroll_position().1 - before, 3.0);
        super::super::super::preference_profiles::switch("long").unwrap();
        let before = ui.timeline.scroll_position().1;
        app.press("ctrl+d");
        app.render();
        assert_eq!(ui.timeline.scroll_position().1 - before, 7.0);
        let before = ui.timeline.scroll_position().1;
        app.press("x");
        app.render();
        assert_eq!(ui.timeline.scroll_position().1 - before, 10.0);
        let before = ui.timeline.scroll_position().1;
        app.type_text("3x");
        app.render();
        assert_eq!(ui.timeline.scroll_position().1 - before, 3.0);
    }

    #[test]
    fn numeric_counts_move_real_message_widgets_in_both_directions() {
        let _reset = ResetConfiguration;
        let document = serde_json::from_value(serde_json::json!({"bind":[
            {"context":"message","keys":["j"],"action":"selection.move","count":{"default":1}},
            {"context":"message","keys":["k"],"action":"selection.move","count":{"default":-1}}
        ]}))
        .unwrap();
        let compiled = crate::keyboard_config::compile(&[crate::keyboard_config::Layer {
            source: "directional-counts.lua".into(),
            document,
            origins: Default::default(),
        }])
        .unwrap();
        super::super::super::keyboard_surfaces::prepare_configuration(&compiled)
            .unwrap()
            .activate()
            .unwrap();
        let (app, ui) = setup();
        let targets = ui.visible_message_targets();
        ui.focus_message_target(&app, &targets[10]);
        app.press("k");
        assert_eq!(ui.focused_message_target(&app), Some(targets[9].clone()));
        app.type_text("3k");
        assert_eq!(ui.focused_message_target(&app), Some(targets[6].clone()));
        app.type_text("3j");
        assert_eq!(ui.focused_message_target(&app), Some(targets[9].clone()));
        app.press("j");
        assert_eq!(ui.focused_message_target(&app), Some(targets[10].clone()));
        assert_eq!(ui.composer.text(), "Keep draft");
    }

    #[test]
    fn profile_persistence_failure_preserves_count_and_success_cancels_it() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                super::super::super::preference_profiles::reset_for_test();
            }
        }
        let _reset = Reset;
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("config.lua");
        std::fs::write(&entry,format!(r#"
local keys=require('ode.keys')
return {{ storage={{data_directory={:?},cache_directory={:?}}},default_profile='c',profiles={{
c={{label='C',keys=keys.map{{message={{j=keys.action('selection.move',keys.count{{default=1}})}}}}}},
d={{label='D',keys=keys.map{{message={{k=keys.action('selection.move',keys.count{{default=1}})}}}}}}
}} }}
"#,root.path().join("data"),root.path().join("cache"))).unwrap();
        let cli = <crate::cli::Ode as clap::Parser>::parse_from([
            "ode",
            "--config",
            entry.to_str().unwrap(),
        ]);
        let location = crate::config::ConfigLocation::from_cli(&cli).unwrap();
        super::super::super::preference_profiles::initialize(&location).unwrap();
        let (app, ui) = setup();
        let targets = ui.visible_message_targets();
        ui.focus_message_target(&app, &targets[0]);
        app.type_text("12");
        let registry = location.registry_path(&location.load().unwrap().config).unwrap();
        crate::account_registry::AccountRegistry::open(&registry).unwrap();
        let connection = rusqlite::Connection::open(&registry).unwrap();
        connection.execute_batch("CREATE TRIGGER reject_profile BEFORE INSERT ON app_state WHEN NEW.key='selected_profile' BEGIN SELECT RAISE(ABORT,'synthetic rejection'); END;").unwrap();
        assert!(super::super::super::preference_profiles::switch("d").is_err());
        assert_eq!(super::super::super::preference_profiles::active_label(), "C");
        app.press("j");
        assert_eq!(ui.focused_message_target(&app), Some(targets[12].clone()));
        connection.execute_batch("DROP TRIGGER reject_profile;").unwrap();
        app.type_text("3");
        super::super::super::preference_profiles::switch("d").unwrap();
        app.press("k");
        assert_eq!(ui.focused_message_target(&app), Some(targets[13].clone()));
        assert_eq!(ui.composer.text(), "Keep draft");
        ui.execute_action(&app, Action::PreferenceProfiles);
        assert!(ui.modal_title.text().contains("Switch preference profile"));
        assert!(!ui.model.borrow().palette_actions.is_empty());
    }
}

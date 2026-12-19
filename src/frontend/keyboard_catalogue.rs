//! Complete, renderer-free keyboard metadata. These are the same pure Rust
//! declarations used by native adapters; loading/checking config never constructs
//! an App, control, account session, or credential provider.
use super::keyboard::{Argument, Rule};
use super::keyboard_surfaces::{self, BindingSpec};
use crate::keyboard_config::{Catalogue, Signature};

/// Public names are actual semantic surfaces. Reserved historical aliases in the
/// low-level engine registry are intentionally not a configuration API.
pub(crate) const PUBLIC_CONTEXTS: &[&str] = &[
    "app",
    "chat",
    "space_rail",
    "room_list",
    "room_search",
    "timeline",
    "message",
    "message.reaction",
    "message.attachment",
    "message_actions",
    "message_actions.results",
    "composer",
    "conversation_search",
    "conversation_search.query",
    "conversation_search.results",
    "conversation_search.body",
    "room_picker",
    "room_picker.query",
    "room_picker.results",
    "space_picker",
    "space_picker.query",
    "space_picker.results",
    "palette",
    "palette.query",
    "palette.results",
    "help",
    "help.query",
    "help.body",
    "details",
    "details.query",
    "details.body",
    "room_details",
    "room_details.body",
    "message_details",
    "message_details.body",
    "readers",
    "readers.query",
    "readers.body",
    "reactions",
    "reactions.query",
    "reactions.body",
    "dialog",
    "dialog.query",
    "dialog.results",
    "dialog.body",
    "join_room",
    "join_room.query",
    "direct_message",
    "direct_message.query",
    "upload",
    "upload.query",
    "verification",
    "verification.body",
    "recovery",
    "recovery.body",
    "logout",
    "logout.body",
    "reaction_picker",
    "reaction_picker.query",
    "reaction_picker.results",
    "message_links",
    "message_links.results",
    "login",
    "login.query",
    "login.methods",
    "login.accounts",
    "login.account_removal",
    "secret",
    "unlock.secret",
    "image",
    "gallery",
    "gallery.results",
    "video",
];

/// User predicates describe boolean UI state, never instance/session/generation
/// identities, secret values, arbitrary expressions, or executable callbacks.
pub(crate) const PUBLIC_CONDITIONS: &[&str] = &[
    "completion_visible",
    "emoji_exact",
    "failed_send",
    "editing",
    "text_selected",
    "message_target",
    "finder.shown",
    "readers.modal",
    "readers.filter",
    "help.visible",
    "image.canvas",
    "video.canvas",
    "upload",
];
pub(crate) const PUBLIC_CAPABILITIES: &[&str] = &[
    "editable",
    "selectable",
    "scrollable",
    "activatable",
    "secret_editable",
];

/// Guaranteed semantic selectors for each actual placement of a public surface.
/// Conceptual/lexical ancestry is insufficient: a reaction control is not a
/// focused message, and a modal does not inherit the chat boundary behind it.
/// Generic adapter selectors deliberately promise only their own common path.
pub(crate) fn interaction_paths(context: &str) -> Vec<Vec<String>> {
    let path = |parts: &[&str]| parts.iter().map(|part| (*part).to_owned()).collect::<Vec<_>>();
    match context {
        "app" => return vec![path(&["app"])],
        "chat" => return vec![path(&["app", "chat"])],
        "dialog" => return vec![path(&["app", "dialog"])],
        "details" => return vec![path(&["app", "chat", "details"])],
        "details.query" | "details.body" => return vec![path(&["app", context])],
        "dialog.query" | "dialog.results" | "dialog.body" => {
            return vec![path(&["app", "dialog", context])];
        },
        "message" => return vec![path(&["app", "chat", "timeline", "message"])],
        "message.reaction" | "message.attachment" => {
            return vec![path(&["app", "chat", "timeline", context])];
        },
        "secret" => return vec![path(&["app", "secret"])],
        "unlock.secret" => return vec![path(&["app", "login", "secret", "unlock.secret"])],
        "login" => return vec![path(&["app", "login"])],
        "login.query" | "login.methods" | "login.accounts" | "login.account_removal" => {
            return vec![path(&["app", "login", context])];
        },
        "space_rail" | "room_list" | "room_search" | "timeline" | "composer" => {
            return vec![path(&["app", "chat", context])];
        },
        _ => {},
    }
    let (surface, child) = context
        .split_once('.')
        .map_or((context, None), |(surface, child)| (surface, Some(child)));
    if matches!(surface, "message_details" | "readers" | "reactions") {
        let mut wide = path(&["app", "chat", "details", surface]);
        let mut narrow = path(&["app", "dialog", surface]);
        match child {
            Some("query") => {
                wide.extend(path(&["details.query", context]));
                narrow.extend(path(&["details.query", context]));
            },
            Some("body") => {
                wide.extend(path(&["details.body", context]));
                narrow.extend(path(&["dialog.body", context]));
            },
            Some(_) => return vec![path(&["app", context])],
            None => {},
        }
        return vec![wide, narrow];
    }
    if surface == "conversation_search" {
        let mut wide = if child == Some("body") {
            path(&["app", "chat", "details", surface])
        } else {
            path(&["app", "chat", surface])
        };
        let mut narrow = path(&["app", "dialog", surface]);
        match child {
            Some("body") => {
                wide.extend(path(&["details.body", context]));
                narrow.extend(path(&["dialog.body", context]));
            },
            Some("query" | "results") => {
                wide.push(context.into());
                narrow.push(context.into());
            },
            Some(_) => return vec![path(&["app", context])],
            None => {},
        }
        return vec![wide, narrow];
    }
    if surface == "room_details" {
        let mut wide = path(&["app", "chat", "details", "room_details"]);
        if child == Some("body") {
            wide.extend(path(&["details.body", context]));
        }
        return vec![wide];
    }
    if matches!(
        surface,
        "room_picker" |
            "space_picker" |
            "palette" |
            "help" |
            "message_actions" |
            "join_room" |
            "direct_message" |
            "upload" |
            "verification" |
            "recovery" |
            "logout" |
            "reaction_picker" |
            "message_links" |
            "image" |
            "gallery" |
            "video"
    ) {
        let mut modal = path(&["app", "dialog", surface]);
        if let Some(child) = child {
            modal.extend([format!("dialog.{child}"), context.into()]);
        }
        return vec![modal];
    }
    vec![path(&["app", context])]
}

fn declaration_scopes<A>(spec: &BindingSpec<A>) -> Vec<String> {
    let context = spec.context;
    if spec.action == "login.submit" && context == "secret" {
        return vec!["login".into()];
    }
    if spec.action == "space.pin.toggle" {
        return vec![context.replacen("room_picker", "space_picker", 1)];
    }
    if spec.action == "picker.back" && context.starts_with("space_picker") {
        return vec![];
    }
    if spec.facts.contains("details.readers.body") {
        return vec!["readers.body".into(), "reactions.body".into()];
    }
    if spec.facts.contains("readers.filter") {
        return match context {
            "readers" => vec!["readers.query".into()],
            "reactions" => vec!["reactions.query".into()],
            _ => vec![context.into()],
        };
    }
    if spec.facts.contains("surface.list") || spec.action.starts_with("selection.") {
        return match context {
            "room_picker" |
            "space_picker" |
            "palette" |
            "gallery" |
            "message_actions" |
            "conversation_search" |
            "dialog" => vec![format!("{context}.results")],
            _ => vec![context.into()],
        };
    }
    if spec.facts.contains("surface.body") || spec.action.starts_with("scroll.") {
        return match context {
            "help" |
            "details" |
            "room_details" |
            "message_details" |
            "readers" |
            "reactions" |
            "dialog" |
            "conversation_search" |
            "verification" |
            "recovery" |
            "logout" => vec![format!("{context}.body")],
            _ => vec![context.into()],
        };
    }
    vec![context.into()]
}

/// Preserve declaration support even when an operation has no default key.
/// Generic app declarations retain required capability metadata; declaring an
/// action never grants a secret field the ordinary editor implementation.
pub(super) fn add_specs<A>(
    catalogue: &mut Catalogue,
    specs: impl IntoIterator<Item = BindingSpec<A>>,
) {
    let mut rules = Vec::new();
    for spec in specs {
        let scopes = declaration_scopes(&spec);
        catalogue.declare(
            &spec.action,
            scopes.clone(),
            crate::keyboard_config::navigation_signature(&spec.action).unwrap_or(Signature::None),
        );
        for scope in &scopes {
            catalogue.declare_capability(&spec.action, scope, spec.capability.as_deref());
        }
        if let Some(key) = spec.key {
            let action = spec.action;
            rules.push(Rule {
                context: spec.context.into(),
                capability: spec.capability,
                explicit: false,
                facts: spec.facts,
                key,
                action: Some(action.clone()),
                argument: Argument::None,
                count: crate::keyboard_config::navigation_count(
                    &action,
                    spec.context,
                    &Argument::None,
                ),
                provider: spec.provider,
                source: format!("Rust defaults: {action}"),
            });
        }
    }
    catalogue.add_rules(rules);
}

pub(crate) fn catalogue() -> Catalogue {
    let mut catalogue = Catalogue::new();
    super::ui::add_keyboard_metadata(&mut catalogue);
    add_specs(&mut catalogue, super::login::binding_specs());
    add_specs(&mut catalogue, super::secret_field::binding_specs());
    add_specs(&mut catalogue, super::image_viewer::binding_specs());
    add_specs(&mut catalogue, super::video_viewer::binding_specs());
    add_specs(&mut catalogue, super::audio_viewer::binding_specs());
    add_specs(&mut catalogue, super::components::activation_specs());
    for context in [
        "room_search",
        "conversation_search.query",
        "dialog.query",
        "details.query",
    ] {
        add_specs(&mut catalogue, keyboard_surfaces::input_specs(context));
    }
    for context in ["dialog.results", "conversation_search.results"] {
        add_specs(&mut catalogue, keyboard_surfaces::select_specs(context));
    }
    // The sidebar reserves Enter/Space for tree/room activation. Its backing
    // ScrollBox does not contribute an independent map.
    add_specs(
        &mut catalogue,
        keyboard_surfaces::select_specs("room_list")
            .into_iter()
            .filter(|spec| spec.operation != opentui::prelude::SelectAction::SelectCurrent),
    );
    for context in [
        "timeline",
        "details.body",
        "dialog.body",
        "space_rail",
        "login",
    ] {
        add_specs(&mut catalogue, keyboard_surfaces::scroll_specs(context));
    }
    catalogue.declare("selection.move", ["message".into()], Signature::Integer {
        min: -10_000,
        max: 10_000,
    });
    catalogue.declare("room.select", ["chat".into()], Signature::RoomId);
    // A declaration can include internal shared selectors. Only these actual
    // semantic names are accepted at the public authoring boundary.
    catalogue.contexts = PUBLIC_CONTEXTS.iter().map(|context| (*context).to_owned()).collect();
    catalogue
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyboard_config::{Binding, Document, Layer};

    #[test]
    fn complete_catalogue_is_renderer_free_and_includes_inactive_message_actions() {
        let catalogue = catalogue();
        for action in [
            "message.reply",
            "composer.send",
            "secret.clear",
            "editor.paste",
            "image.zoom_in",
            "video.toggle",
            "login.submit",
        ] {
            assert!(catalogue.actions.contains_key(action), "missing operation {action}");
        }
        assert_eq!(catalogue.actions["selection.move"].signature, Signature::Integer {
            min: -10_000,
            max: 10_000
        });
        assert_eq!(catalogue.actions["room.select"].signature, Signature::RoomId);
        assert!(!catalogue.contexts.contains("command_palette"));
        assert!(!catalogue.contexts.contains("read_by"));
        let layer = Layer {
            origins: Default::default(),
            source: "renderer-free metadata test".into(),
            document: Document {
                bind: vec![Binding {
                    context: "message".into(),
                    keys: vec!["ctrl+alt+r".into()],
                    action: "message.reply".into(),
                    argument: None,
                    count: None,
                    capability: None,
                    when: Default::default(),
                }],
                ..Default::default()
            },
        };
        crate::keyboard_config::compile_with(&[layer], &catalogue).unwrap();
    }

    #[test]
    fn secret_and_single_line_controls_do_not_gain_unsupported_editor_operations() {
        let catalogue = catalogue();
        for (context, action) in [
            ("secret", "editor.undo"),
            ("dialog.query", "editor.newline"),
        ] {
            let layer = Layer {
                origins: Default::default(),
                source: "unsupported control test".into(),
                document: Document {
                    bind: vec![Binding {
                        context: context.into(),
                        keys: vec!["ctrl+alt+x".into()],
                        action: action.into(),
                        argument: None,
                        count: None,
                        capability: None,
                        when: Default::default(),
                    }],
                    ..Default::default()
                },
            };
            assert!(crate::keyboard_config::compile_with(&[layer], &catalogue).is_err());
        }
        assert!(
            !PUBLIC_CONDITIONS
                .iter()
                .any(|fact| fact.contains("instance") || fact.contains("session"))
        );
    }
    #[test]
    fn metadata_paths_follow_real_focus_boundaries_and_both_surface_placements() {
        let catalogue = catalogue();
        let supported = |action: &str, context: &str| {
            interaction_paths(context).iter().all(|path| {
                catalogue.actions[action]
                    .contexts
                    .iter()
                    .any(|declared| path.contains(declared))
            })
        };
        assert!(!supported("selection.first", "room_picker.query"));
        assert!(!supported("selection.first", "message.reaction"));
        assert!(supported("message.reply", "message.reaction"));
        assert!(supported("scroll.native_down", "readers.body"));
        let reaction = interaction_paths("message.reaction");
        assert!(reaction.iter().all(|path| !path.iter().any(|part| part == "message")));
        let menu = interaction_paths("message_actions");
        assert!(menu.iter().all(|path| !path.iter().any(|part| part == "chat")));
        for context in [
            "message_details.body",
            "readers.query",
            "readers.body",
            "reactions.body",
            "conversation_search.query",
            "conversation_search.results",
            "conversation_search.body",
        ] {
            assert_eq!(interaction_paths(context).len(), 2, "wide/narrow paths for {context}");
        }
        for context in PUBLIC_CONTEXTS {
            assert!(
                interaction_paths(context)
                    .iter()
                    .all(|path| path.iter().any(|part| part.as_str() == *context))
            );
        }
    }
    #[test]
    fn login_submit_is_not_advertised_as_a_generic_recovery_secret_action() {
        let catalogue = catalogue();
        assert!(catalogue.actions["login.submit"].contexts.contains("login"));
        assert!(!catalogue.actions["login.submit"].contexts.contains("secret"));
        let secret_paths = interaction_paths("secret");
        assert!(secret_paths.iter().all(|path| {
            !catalogue.actions["login.submit"]
                .contexts
                .iter()
                .any(|declared| path.contains(declared))
        }));
    }
}

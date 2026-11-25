//! Shared action names, discovery metadata, and keyboard shortcuts for the widget client.
use opentui::input::KeyEvent;

use super::appearance::Appearance;
use super::model::{MessageItem, RoomItem, ViewKey};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Palette,
    RoomPicker,
    SpacePicker,
    Accounts,
    SignIn,
    Rooms,
    FocusToggle,
    ToggleSidebar,
    ToggleDetails,
    PreviousRoom,
    NextRoom,
    PreviousUnreadRoom,
    NextUnreadRoom,
    PageUp,
    PageDown,
    LoadNewer,
    LoadOlder,
    Latest,
    Favorite,
    Room(String),
    Compose,
    FocusRight,
    PaneLeft,
    PaneDown,
    PaneUp,
    PaneRight,
    Reply,
    Thread,
    Edit,
    Copy,
    Download,
    OpenLink,
    Messages,
    Search,
    Members,
    Join,
    Upload,
    Verify,
    Recovery,
    Logout,
    Image,
    Video,
    React,
    ReactionInfo,
    ReadBy,
    MessageActions,
    RevealSpoilers,
    HideSpoilers,
    Inspect,
    Original,
    ReferenceBack,
    RetryQueued,
    CancelQueued,
    Appearance(Appearance),
    Help,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Base,
}

/// The focus that invoked Help, captured before its search field takes focus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HelpContext {
    #[default]
    General,
    Composer,
    Message,
    Rooms,
    Search,
    Details,
    Dialog,
}

impl HelpContext {
    pub fn label(self) -> &'static str {
        match self {
            Self::General => "Navigation",
            Self::Composer => "Composer",
            Self::Message => "Message",
            Self::Rooms => "Rooms",
            Self::Search => "Search",
            Self::Details => "Context panel",
            Self::Dialog => "Dialogs",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpEntry {
    pub key: &'static str,
    pub description: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpSection {
    pub title: String,
    pub entries: Vec<HelpEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub action: Action,
    pub id: String,
    pub title: String,
    pub description: String,
    pub group: &'static str,
    pub shortcut: Option<&'static str>,
    pub palette: bool,
    pub scope: Scope,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Context<'a> {
    /// Invoking focus captured before modal controls take focus.
    pub focus: HelpContext,
    pub rooms: &'a [RoomItem],
    pub view: Option<&'a ViewKey>,
    pub selected: Option<&'a MessageItem>,
    pub selected_revealed: bool,
    /// Active inspector target, available only to the disclosure commands.
    pub disclosure: Option<&'a MessageItem>,
    pub can_load_newer: bool,
    pub can_load_older: bool,
    pub session_expired: bool,
}

struct Shortcut {
    display: &'static str,
    bindings: &'static [&'static str],
}

struct Definition {
    action: Option<Action>,
    id: &'static str,
    title: &'static str,
    description: &'static str,
    group: &'static str,
    shortcut: Option<Shortcut>,
    palette: bool,
    scope: Scope,
}

impl Definition {
    const fn new(
        action: Action,
        id: &'static str,
        title: &'static str,
        description: &'static str,
        group: &'static str,
    ) -> Self {
        Self {
            action: Some(action),
            id,
            title,
            description,
            group,
            shortcut: None,
            palette: true,
            scope: Scope::Base,
        }
    }

    const fn shortcut(mut self, display: &'static str, bindings: &'static [&'static str]) -> Self {
        self.shortcut = Some(Shortcut { display, bindings });
        self
    }

    const fn global(mut self) -> Self {
        self.scope = Scope::Global;
        self
    }

    const fn hidden(mut self) -> Self {
        self.palette = false;
        self
    }

    // Native widgets own editing and focus keys. Their help belongs in the same declarations,
    // while shortcut_action deliberately leaves those events to the focused widget.
    const fn widget(id: &'static str, title: &'static str, shortcut: &'static str) -> Self {
        Self {
            action: None,
            id,
            title,
            description: title,
            group: "Editing",
            shortcut: Some(Shortcut { display: shortcut, bindings: &[] }),
            palette: false,
            scope: Scope::Base,
        }
    }
}

const DEFINITIONS: &[Definition] = &[
    Definition::new(
        Action::PaneLeft,
        "pane.focus.left",
        "Focus pane left",
        "Focus pane left",
        "Navigation",
    )
    .shortcut("Ctrl+H", &["ctrl+h"]),
    Definition::new(
        Action::PaneDown,
        "pane.focus.down",
        "Focus pane below",
        "Focus pane below",
        "Navigation",
    )
    .shortcut("Ctrl+J", &["ctrl+j"]),
    Definition::new(
        Action::PaneUp,
        "pane.focus.up",
        "Focus pane above",
        "Focus pane above",
        "Navigation",
    )
    .shortcut("Ctrl+K", &["ctrl+k"]),
    Definition::new(
        Action::PaneRight,
        "pane.focus.right",
        "Focus pane right",
        "Focus pane right",
        "Navigation",
    )
    .shortcut("Ctrl+L", &["ctrl+l"]),
    Definition::new(
        Action::Reply,
        "message.reply",
        "Reply to message",
        "Reply to message",
        "Message",
    ),
    Definition::new(Action::Thread, "message.thread", "Open thread", "Open thread", "Message"),
    Definition::new(Action::Edit, "message.edit", "Edit message", "Edit message", "Message"),
    Definition::new(Action::Copy, "message.copy", "Copy message", "Copy message", "Message"),
    Definition::new(
        Action::Download,
        "message.download",
        "Download attachment",
        "Download attachment",
        "Message",
    ),
    Definition::new(
        Action::OpenLink,
        "message.links",
        "Open message links…",
        "Open message links…",
        "Message",
    ),
    Definition::new(
        Action::Palette,
        "command.palette.show",
        "Command palette",
        "Search available commands",
        "Navigation",
    )
    .shortcut("Ctrl+Shift+P", &["ctrl+shift+p"])
    .global()
    .hidden(),
    Definition::new(
        Action::RoomPicker,
        "rooms.picker",
        "Go to room…",
        "Find rooms in this scope first, with matches from other Spaces",
        "Navigation",
    )
    .shortcut("Ctrl+P / Ctrl+R", &["ctrl+p", "ctrl+r"]),
    Definition::new(
        Action::SpacePicker,
        "spaces.picker",
        "Switch space…",
        "Choose Home, direct messages, or a Space; pin Spaces to the rail",
        "Navigation",
    ),
    Definition::new(
        Action::Accounts,
        "account.switch",
        "Accounts / Sign in",
        "Switch saved accounts or add another",
        "Account",
    ),
    Definition::new(
        Action::SignIn,
        "account.sign_in_again",
        "Sign in again",
        "Reconnect this account with a fresh sign-in; keep its drafts and keys",
        "Account",
    ),
    Definition::new(
        Action::Compose,
        "composer.focus",
        "Write a message",
        "Focus message composer",
        "Navigation",
    ),
    Definition::new(
        Action::FocusRight,
        "details.focus",
        "Focus right panel",
        "Focus the open details panel, or the composer when closed",
        "Navigation",
    ),
    Definition::new(
        Action::Messages,
        "messages.focus",
        "Focus messages",
        "Select a message to reply, react, or copy",
        "Navigation",
    ),
    Definition::new(
        Action::Rooms,
        "rooms.focus",
        "Focus rooms",
        "Focus the room list",
        "Navigation",
    ),
    Definition::new(
        Action::FocusToggle,
        "focus.toggle",
        "Switch rooms / composer focus",
        "Switch between the room list and composer",
        "Navigation",
    )
    .shortcut("Ctrl+Space", &["ctrl+space"])
    .hidden(),
    Definition::new(
        Action::Search,
        "conversation.search",
        "Find in conversation",
        "Search loaded conversation messages",
        "Conversation",
    )
    .shortcut("Ctrl+F", &["ctrl+f"]),
    Definition::new(
        Action::Latest,
        "conversation.latest",
        "Jump to latest messages",
        "Return to the live conversation",
        "Conversation",
    ),
    Definition::new(
        Action::LoadNewer,
        "conversation.newer",
        "Show newer messages",
        "Load a newer window of conversation history",
        "Conversation",
    ),
    Definition::new(
        Action::LoadOlder,
        "conversation.older",
        "Load earlier messages",
        "Load another window of older conversation history",
        "Conversation",
    ),
    Definition::new(
        Action::ToggleSidebar,
        "sidebar.toggle",
        "Toggle room sidebar",
        "Show or hide the room sidebar",
        "Navigation",
    )
    .shortcut("Ctrl+B", &["ctrl+b"]),
    Definition::new(
        Action::ToggleDetails,
        "context.toggle",
        "Toggle context panel",
        "Show or hide the current context, keeping its filter and scroll position",
        "Navigation",
    )
    .shortcut("Ctrl+\\", &["ctrl+\\"]),
    Definition::new(
        Action::PreviousRoom,
        "room.previous",
        "Previous room",
        "Switch to the previous room",
        "Navigation",
    )
    .shortcut("Alt+↑", &["alt+up"])
    .hidden(),
    Definition::new(
        Action::NextRoom,
        "room.next",
        "Next room",
        "Switch to the next room",
        "Navigation",
    )
    .shortcut("Alt+↓", &["alt+down"])
    .hidden(),
    Definition::new(
        Action::PreviousUnreadRoom,
        "room.unread.previous",
        "Previous unread room",
        "Open the previous room with unread messages",
        "Navigation",
    )
    .shortcut("Alt+Shift+↑", &["alt+shift+up"]),
    Definition::new(
        Action::NextUnreadRoom,
        "room.unread.next",
        "Next unread room",
        "Open the next room with unread messages",
        "Navigation",
    )
    .shortcut("Alt+Shift+↓", &["alt+shift+down"]),
    Definition::new(
        Action::PageUp,
        "conversation.page_up",
        "Scroll conversation up",
        "Scroll the conversation up one page",
        "Conversation",
    )
    .shortcut("PageUp", &["pageup"])
    .hidden(),
    Definition::new(
        Action::PageDown,
        "conversation.page_down",
        "Scroll conversation down",
        "Scroll the conversation down one page",
        "Conversation",
    )
    .shortcut("PageDown", &["pagedown"])
    .hidden(),
    Definition::new(
        Action::Members,
        "room.details",
        "Show members",
        "Room details and members",
        "Conversation",
    ),
    Definition::new(
        Action::Join,
        "room.join",
        "Join a room",
        "Open a Matrix room ID or alias",
        "Conversation",
    ),
    Definition::new(
        Action::Upload,
        "attachment.upload",
        "Attach a file",
        "Upload a local file to this room",
        "Conversation",
    )
    .shortcut("Ctrl+O", &["ctrl+o"]),
    Definition::new(
        Action::Verify,
        "device.verify",
        "Verify devices",
        "Review requests and compare emoji",
        "Account",
    ),
    Definition::new(
        Action::Appearance(Appearance::Auto),
        "appearance.auto",
        "Appearance: Auto",
        "Follow terminal / system colors",
        "Appearance",
    ),
    Definition::new(
        Action::Appearance(Appearance::Light),
        "appearance.light",
        "Appearance: Light",
        "Use a light appearance",
        "Appearance",
    ),
    Definition::new(
        Action::Appearance(Appearance::Dark),
        "appearance.dark",
        "Appearance: Dark",
        "Use a dark appearance",
        "Appearance",
    ),
    Definition::new(
        Action::Recovery,
        "encryption.recovery",
        "Restore encrypted history",
        "Use a recovery key or another device",
        "Account",
    ),
    Definition::new(
        Action::Logout,
        "account.logout",
        "Log out",
        "Sign out of this account on this device",
        "Account",
    ),
    Definition::new(
        Action::Help,
        "help.shortcuts",
        "Keyboard shortcuts",
        "Help and mouse controls",
        "Help",
    )
    .shortcut("F1", &["f1"])
    .global(),
    Definition::new(Action::Quit, "app.quit", "Quit ode", "Quit the application", "Account")
        .shortcut("Ctrl+Q", &["ctrl+q"])
        .global(),
    Definition::new(
        Action::Favorite,
        "room.favorite",
        "Favorite room",
        "Add or remove this room from Favorites",
        "Conversation",
    ),
    Definition::new(
        Action::Image,
        "message.image.view",
        "View image",
        "Expand the selected image",
        "Message",
    ),
    Definition::new(
        Action::Video,
        "message.video.play",
        "Play video",
        "Open the selected video",
        "Message",
    ),
    Definition::new(
        Action::RetryQueued,
        "message.send.retry",
        "Retry send",
        "Retry the selected failed outgoing message",
        "Message",
    ),
    Definition::new(
        Action::CancelQueued,
        "message.send.cancel",
        "Cancel send",
        "Remove the selected failed outgoing message from the queue",
        "Message",
    ),
    Definition::new(
        Action::React,
        "message.react",
        "React to message",
        "Choose an emoji for the selected message",
        "Message",
    ),
    Definition::new(
        Action::MessageActions,
        "message.actions.show",
        "Message actions",
        "Actions for the selected message",
        "Message",
    )
    .shortcut("Shift+F10 / Menu", &["shift+f10", "menu"]),
    Definition::new(
        Action::ReactionInfo,
        "message.reactions.show",
        "Who reacted",
        "See reactions and the people behind them",
        "Message",
    ),
    Definition::widget("help.context", "Open keyboard help outside text fields", "?"),
    Definition::widget("focus.cycle", "Move between controls", "Tab / Shift+Tab"),
    Definition::new(
        Action::ReadBy,
        "message.readers.show",
        "Who has read",
        "Known public read positions for the selected message",
        "Message",
    ),
    Definition::widget("rooms.move", "Room list: move selection", "j / k or Up / Down"),
    Definition::widget(
        "rooms.disclose",
        "Room list: collapse / expand folders",
        "h / l or Left / Right",
    ),
    Definition::widget("rooms.search", "Room list: focus room search", "/"),
    Definition::widget(
        "rooms.page",
        "Room list: move a page or jump to either end",
        "PageUp / PageDown / Home / End",
    ),
    Definition::widget(
        "rooms.search.leave",
        "Room search: clear filter and return to list",
        "Escape",
    ),
    Definition::widget("messages.move", "Focused message: move selection", "j / k or Down / Up"),
    Definition::widget("messages.first", "Focused message: first loaded message", "gg"),
    Definition::widget("messages.last", "Focused message: last loaded message", "G"),
    Definition::widget(
        "messages.older",
        "Focused message: load earlier messages when available",
        "p",
    ),
    Definition::widget(
        "messages.half_page",
        "Focused message: jump half a page up / down",
        "Ctrl+U / Ctrl+D",
    ),
    Definition::new(
        Action::RevealSpoilers,
        "message.spoilers.reveal",
        "Reveal spoilers",
        "Reveal concealed text for this message",
        "Message",
    ),
    Definition::new(
        Action::HideSpoilers,
        "message.spoilers.hide",
        "Hide spoilers",
        "Conceal this message again",
        "Message",
    ),
    Definition::new(
        Action::Inspect,
        "message.inspect",
        "Inspect message",
        "Open the selected message in context",
        "Message",
    ),
    Definition::new(
        Action::Original,
        "message.original",
        "Jump to original",
        "Follow the selected reply to its original message",
        "Message",
    ),
    Definition::new(
        Action::ReferenceBack,
        "message.reference.back",
        "Back to reply",
        "Return to the source of the last message jump",
        "Message",
    ),
    Definition::widget("messages.inspect", "Focused message: inspect", "i"),
    Definition::widget("messages.original", "Focused message: follow original", "o"),
    Definition::widget("messages.back", "Focused message: back to reply", "b"),
    Definition::widget("messages.reply", "Focused message: reply", "r"),
    Definition::widget("messages.react", "Focused message: choose an emoji reaction", "e"),
    Definition::widget("messages.copy", "Focused message: copy text", "y"),
    Definition::widget("messages.readers", "Focused message: public read positions", "v"),
    Definition::widget("messages.reactions", "Focused message: who reacted", "a / Alt+Enter"),
    Definition::widget(
        "overlay.spaces.pin",
        "Space picker: pin or unpin selected Space",
        "Ctrl+Enter",
    ),
    Definition::widget(
        "overlay.rooms.back",
        "Room picker: leave Browse all rooms",
        "Escape / Alt+Left",
    ),
    Definition::widget("messages.actions", "Focused message: more actions", "Enter"),
    Definition::widget("messages.compose", "Focused message: return to composer", "Escape"),
    Definition::widget("messages.thread", "Focused message: open thread", "t"),
    Definition::widget("messages.edit", "Focused own message: edit when permitted", "F2"),
    Definition::widget("conversation.search.start", "Focused message: search loaded messages", "/"),
    Definition::widget(
        "conversation.search.next",
        "Find loaded messages: next / previous result",
        "n / N (outside text fields), F3 / Shift+F3",
    ),
    Definition::widget("editor.copy", "Copy selected text (does not quit)", "Ctrl+C"),
    Definition::widget("editor.undo", "Text fields: undo / redo", "Ctrl+Z / Ctrl+Shift+Z"),
    Definition::widget(
        "details.full_page",
        "Context panel: scroll a full page",
        "PageUp / PageDown",
    ),
    Definition::widget("media.image.zoom", "Image viewer: zoom in / out, fit", "+ / - / 0"),
    Definition::widget("media.image.pan", "Image viewer: pan", "Arrows / PageUp / PageDown"),
    Definition::widget(
        "media.video.play",
        "Video viewer: play / pause, seek five seconds",
        "Space / Left / Right",
    ),
    Definition::widget(
        "media.video.start",
        "Video viewer: restart, mute, open externally",
        "0 or Home / m / o",
    ),
    Definition::widget("overlay.browse", "Attach dialog: Browse files", "Ctrl+B"),
    Definition::widget("messages.retry", "Failed send: retry", "r"),
    Definition::widget("messages.cancel", "Failed send: cancel send", "x"),
    Definition::widget("composer.submit", "Send message / activate control", "Enter"),
    Definition::widget(
        "composer.newline",
        "Insert newline when the terminal supports enhanced keys",
        "Shift+Enter",
    ),
    Definition::widget(
        "composer.submit.modified",
        "Send a multiline message",
        "Ctrl+Enter / Alt+Enter",
    ),
    Definition::widget("composer.cancel", "Cancel reply or edit", "Escape"),
    Definition::widget(
        "conversation.search.close",
        "Find loaded messages: close and keep query",
        "Escape",
    ),
    Definition::widget(
        "conversation.search.jump",
        "Find loaded messages: open selected result in timeline",
        "Enter",
    ),
    Definition::widget(
        "conversation.search.source",
        "Find loaded messages: return to source",
        "Alt+Left / Back to source",
    ),
    Definition::widget("overlay.cancel", "Close dialog", "Escape"),
    Definition::widget(
        "overlay.help.scroll",
        "Keyboard help: scroll half a page up / down",
        "Ctrl+U / Ctrl+D",
    ),
    Definition::widget("details.scroll", "Context panel: scroll", "j / k or Down / Up"),
    Definition::widget("details.page", "Context panel: scroll half a page", "Ctrl+D / Ctrl+U"),
    Definition::widget("details.leave", "Context panel: return to chat", "Ctrl+H"),
    Definition::widget(
        "details.close",
        "Context panel: close (clear an active filter first)",
        "Escape",
    ),
];

pub(super) fn message_action(action: &Action) -> Option<super::message_interaction::Action> {
    use super::message_interaction::Action as Local;
    Some(match action {
        Action::Reply => Local::Reply,
        Action::Thread => Local::Thread,
        Action::Edit => Local::Edit,
        Action::Copy => Local::Copy,
        Action::Download => Local::Download,
        Action::OpenLink => Local::OpenLink,
        _ => return None,
    })
}

/// Actions and their metadata for the current conversation. Invocation still validates live state.
pub fn commands(context: Context<'_>) -> Vec<Command> {
    let current_room = context
        .view
        .and_then(|view| context.rooms.iter().find(|room| room.id == view.room));
    DEFINITIONS
        .iter()
        .filter_map(|definition| {
            let action = definition.action.as_ref()?;
            let available = match action {
                Action::SignIn => context.session_expired,
                Action::Latest | Action::Search | Action::Upload => context.view.is_some(),
                Action::LoadNewer => context.view.is_some() && context.can_load_newer,
                Action::LoadOlder => context.view.is_some() && context.can_load_older,
                Action::Favorite | Action::Members => current_room.is_some(),
                Action::Image => context.selected.is_some_and(|message| message.has_images()),
                Action::Video => context.selected.is_some_and(|message| message.video.is_some()),
                Action::Reply |
                Action::Thread |
                Action::Edit |
                Action::Copy |
                Action::Download |
                Action::OpenLink => {
                    context.selected.is_some_and(|message| {
                        message_action(action).is_some_and(|local| {
                            super::message_interaction::actions_visible(
                                message,
                                context.selected_revealed,
                            )
                            .contains(&local)
                        })
                    })
                },
                Action::React => {
                    context.selected.is_some_and(|message| {
                        super::message_interaction::actions(message)
                            .contains(&super::message_interaction::Action::React)
                    })
                },
                Action::MessageActions => {
                    context.selected.is_some_and(|message| {
                        message.id.is_some() ||
                            message
                                .send_queue
                                .as_ref()
                                .is_some_and(|queue| queue.error.is_some())
                    })
                },
                Action::RetryQueued | Action::CancelQueued => {
                    context.selected.is_some_and(|message| {
                        message.send_queue.as_ref().is_some_and(|queue| queue.error.is_some())
                    })
                },
                Action::ReactionInfo => {
                    context.selected.is_some_and(|message| {
                        message.id.is_some() &&
                            (!message.reaction_details.is_empty() ||
                                !message.reactions.is_empty())
                    })
                },
                Action::RevealSpoilers | Action::HideSpoilers => {
                    context.disclosure.or(context.selected).is_some_and(|message| {
                        message.rich_body.as_ref().is_some_and(|rich| rich.has_spoilers())
                    }) && (matches!(action, Action::HideSpoilers) == context.selected_revealed)
                },
                Action::Inspect => context.selected.is_some(),
                Action::Original => {
                    context
                        .selected
                        .is_some_and(super::message_interaction::can_follow_original)
                },
                Action::ReferenceBack => context.view.is_some(),
                Action::ReadBy => {
                    context.selected.is_some_and(|message| {
                        message.id.is_some() && !message.pending && message.send_queue.is_none()
                    })
                },
                _ => true,
            };
            if !available {
                return None;
            }
            let mut command = Command {
                action: action.clone(),
                id: definition.id.into(),
                title: definition.title.into(),
                description: definition.description.into(),
                group: definition.group,
                shortcut: definition.shortcut.as_ref().map(|shortcut| shortcut.display),
                palette: definition.palette,
                scope: definition.scope,
            };
            if let (Action::Favorite, Some(room)) = (action, current_room) {
                command.title = if room.favorite {
                    "Remove favorite"
                } else {
                    "Favorite room"
                }
                .into();
                command.description = room.name.clone();
            }
            Some(command)
        })
        .collect()
}

pub fn palette(mut context: Context<'_>, query: &str) -> Vec<Command> {
    if context.focus != HelpContext::Message {
        context.selected = None;
    }
    let query = query.trim().to_lowercase();
    let mut matches: Vec<_> = commands(context)
        .into_iter()
        .filter(|command| {
            command.palette &&
                (!query.is_empty() ||
                    (command.action == Action::Upload &&
                        context.focus == HelpContext::Composer) ||
                    matches!(
                        command.action,
                        Action::RoomPicker |
                            Action::SpacePicker |
                            Action::Members |
                            Action::Search |
                            Action::Inspect |
                            Action::Original |
                            Action::MessageActions |
                            Action::Help |
                            Action::SignIn
                    )) &&
                (command.title.to_lowercase().contains(&query) ||
                    command.description.to_lowercase().contains(&query) ||
                    command.id.to_lowercase().contains(&query) ||
                    command
                        .shortcut
                        .is_some_and(|shortcut| shortcut.to_lowercase().contains(&query)))
        })
        .collect();
    // Named actions should win over incidental words in another command's description.
    // Stable sorting preserves the familiar order for equally relevant and empty queries.
    if !query.is_empty() {
        matches.sort_by_key(|command| {
            let title = command.title.to_lowercase();
            if title == query {
                0
            } else if title.starts_with(&query) {
                1
            } else if title.contains(&query) {
                2
            } else {
                3
            }
        });
    }
    matches
}

/// The caller dispatches Global shortcuts before overlays and Base shortcuts only in the chat.
pub fn shortcut_action(key: &KeyEvent) -> Option<Action> {
    DEFINITIONS.iter().find_map(|definition| {
        definition
            .shortcut
            .as_ref()
            .filter(|shortcut| shortcut.bindings.iter().any(|binding| key.matches(*binding)))?;
        definition.action.clone()
    })
}

pub fn shortcut_scope(action: &Action) -> Scope {
    DEFINITIONS
        .iter()
        .find(|definition| definition.action.as_ref() == Some(action))
        .map_or(Scope::Base, |definition| definition.scope)
}

fn help_group(definition: &Definition) -> &'static str {
    let id = definition.id;
    if definition.scope == Scope::Global || matches!(id, "help.context" | "focus.cycle") {
        "Always available"
    } else if id == "rooms.search.leave" || id.starts_with("conversation.search") {
        "Search"
    } else if id.starts_with("messages.") && id != "messages.focus" || id.starts_with("message.") {
        "Message"
    } else if id.starts_with("composer.") && id != "composer.focus" || id == "attachment.upload" {
        "Composer"
    } else if id.starts_with("rooms.") && id != "rooms.focus" {
        "Rooms"
    } else if id.starts_with("details.") && id != "details.focus" {
        "Context panel"
    } else if id.starts_with("overlay.") || id.starts_with("media.") {
        "Dialogs"
    } else {
        "Navigation"
    }
}

/// Filter across every group, keeping the invoking focus first and each shortcut in one section.
pub fn help_sections(context: HelpContext, query: &str) -> Vec<HelpSection> {
    let query = query.trim().to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    let mut groups = vec![context.label(), "Always available"];
    for group in [
        "Navigation",
        "Composer",
        "Message",
        "Rooms",
        "Search",
        "Context panel",
        "Dialogs",
    ] {
        if !groups.contains(&group) {
            groups.push(group);
        }
    }
    groups
        .into_iter()
        .filter_map(|group| {
            let entries: Vec<_> = DEFINITIONS
                .iter()
                .filter_map(|definition| {
                    let shortcut = definition.shortcut.as_ref()?;
                    if help_group(definition) != group {
                        return None;
                    }
                    let haystack = format!(
                        "{group} {} {} {}",
                        shortcut.display, definition.title, definition.description
                    )
                    .to_lowercase();
                    if !words.iter().all(|word| haystack.contains(word)) {
                        return None;
                    }
                    Some(HelpEntry {
                        key: shortcut.display,
                        description: definition.description,
                    })
                })
                .collect();
            (!entries.is_empty()).then(|| HelpSection { title: group.into(), entries })
        })
        .collect()
}

#[cfg(test)]
pub fn help_text() -> String {
    help_sections(HelpContext::General, "")
        .into_iter()
        .map(|section| {
            let entries = section
                .entries
                .into_iter()
                .map(|entry| format!("{:<23} {}", entry.key, entry.description))
                .collect::<Vec<_>>()
                .join("\n");
            format!("{}\n{entries}", section.title)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::super::model::ReactionItem;

    #[test]
    fn help_prioritizes_the_invoking_focus_without_duplicating_other_sections() {
        for context in [
            HelpContext::Composer,
            HelpContext::Message,
            HelpContext::Rooms,
            HelpContext::Details,
        ] {
            let sections = help_sections(context, "");
            assert_eq!(sections[0].title, context.label());
            assert_eq!(sections[1].title, "Always available");
            let titles: HashSet<_> = sections.iter().map(|section| &section.title).collect();
            assert_eq!(titles.len(), sections.len());
            assert_eq!(
                sections.iter().map(|section| section.entries.len()).sum::<usize>(),
                DEFINITIONS
                    .iter()
                    .filter(|definition| definition.shortcut.is_some())
                    .count()
            );
        }
    }

    #[test]
    fn help_search_matches_keys_actions_and_sections_across_contexts() {
        let reply = help_sections(HelpContext::Composer, "REPLY");
        assert!(
            reply
                .iter()
                .flat_map(|section| &section.entries)
                .any(|entry| entry.key == "r")
        );
        assert!(
            help_sections(HelpContext::Message, "ctrl+k")
                .iter()
                .flat_map(|section| &section.entries)
                .any(|entry| entry.key == "Ctrl+K")
        );
        let composer = help_sections(HelpContext::Message, "composer newline");
        assert_eq!(composer.len(), 1);
        assert_eq!(composer[0].title, "Composer");
        assert!(help_sections(HelpContext::Message, "no-such-shortcut-123").is_empty());
        assert_eq!(help_sections(HelpContext::Rooms, "  "), help_sections(HelpContext::Rooms, ""));
    }

    #[test]
    fn palette_prefers_named_actions_over_keywords_in_navigation_descriptions() {
        let selected = MessageItem { id: Some("$message".into()), ..Default::default() };
        let entries = palette(
            Context {
                selected: Some(&selected),
                focus: HelpContext::Message,
                ..Default::default()
            },
            "React",
        );
        assert_eq!(entries.first().unwrap().action, Action::React);
        assert!(entries.iter().any(|entry| entry.action == Action::Messages));
    }
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn shortcut_lookup_and_help_use_the_same_unique_definitions() {
        let mut ids = HashSet::new();
        let mut bindings = HashSet::new();
        let help = help_text();
        for definition in DEFINITIONS {
            assert!(ids.insert(definition.id), "duplicate command ID {}", definition.id);
            if let Some(shortcut) = &definition.shortcut {
                assert!(help.contains(shortcut.display));
                assert!(help.contains(definition.description));
                for binding in shortcut.bindings {
                    assert!(bindings.insert(*binding), "ambiguous shortcut {binding}");
                    let key = KeyEvent::from_shortcut(binding).unwrap();
                    assert_eq!(shortcut_action(&key).as_ref(), definition.action.as_ref());
                    assert_eq!(
                        shortcut_scope(definition.action.as_ref().unwrap()),
                        definition.scope
                    );
                }
            }
        }
        for key in [
            "enter",
            "escape",
            "tab",
            "shift+enter",
            "ctrl+enter",
            "alt+enter",
            "j",
            "k",
            "x",
        ] {
            assert_eq!(
                shortcut_action(&KeyEvent::from_shortcut(key).unwrap()),
                None,
                "focused widget must retain {key}"
            );
        }
    }

    #[test]
    fn established_shortcuts_keep_global_and_base_scope_separate() {
        for (binding, action) in [
            ("ctrl+shift+p", Action::Palette),
            ("ctrl+p", Action::RoomPicker),
            ("ctrl+r", Action::RoomPicker),
            ("f1", Action::Help),
            ("ctrl+k", Action::PaneUp),
            ("ctrl+h", Action::PaneLeft),
            ("ctrl+j", Action::PaneDown),
            ("ctrl+q", Action::Quit),
            ("ctrl+l", Action::PaneRight),
            ("ctrl+f", Action::Search),
            ("ctrl+o", Action::Upload),
            ("ctrl+b", Action::ToggleSidebar),
            ("ctrl+\\", Action::ToggleDetails),
            ("ctrl+space", Action::FocusToggle),
            ("alt+up", Action::PreviousRoom),
            ("alt+down", Action::NextRoom),
            ("alt+shift+up", Action::PreviousUnreadRoom),
            ("alt+shift+down", Action::NextUnreadRoom),
        ] {
            assert_eq!(shortcut_action(&KeyEvent::from_shortcut(binding).unwrap()), Some(action));
        }
        let global: Vec<_> = commands(Context::default())
            .into_iter()
            .filter(|command| command.scope == Scope::Global)
            .map(|command| command.action)
            .collect();
        assert_eq!(global, [Action::Palette, Action::Help, Action::Quit]);
        assert_eq!(shortcut_scope(&Action::Room("!room:example.org".into())), Scope::Base);
    }

    #[test]
    fn contextual_metadata_keeps_stable_ids_and_exact_room_targets() {
        let room = RoomItem {
            id: "!a:example.org".into(),
            name: "Same name".into(),
            ..Default::default()
        };
        let mut rooms = vec![room.clone(), RoomItem {
            id: "!b:example.org".into(),
            ..room
        }];
        let view = ViewKey { room: rooms[0].id.clone(), thread: None };
        let selected = MessageItem {
            id: Some("$message".into()),
            reaction_details: vec![ReactionItem::default()],
            ..Default::default()
        };
        let before = commands(Context {
            rooms: &rooms,
            view: Some(&view),
            selected: Some(&selected),
            can_load_newer: false,
            can_load_older: false,
            session_expired: false,
            ..Default::default()
        });
        assert!(before.iter().any(|command| command.action == Action::React));
        assert!(before.iter().any(|command| command.action == Action::ReactionInfo));
        assert!(!before.iter().any(|command| command.action == Action::Image));
        let favorite = before.iter().find(|command| command.action == Action::Favorite).unwrap();
        assert_eq!(favorite.title, "Favorite room");
        rooms[0].favorite = true;
        rooms[0].name = "Renamed room".into();
        let after = commands(Context {
            rooms: &rooms,
            view: Some(&view),
            selected: Some(&selected),
            can_load_newer: false,
            can_load_older: false,
            session_expired: false,
            ..Default::default()
        });
        let changed = after.iter().find(|command| command.action == Action::Favorite).unwrap();
        assert_eq!(changed.id, favorite.id);
        assert_eq!(changed.title, "Remove favorite");
        assert!(
            before
                .iter()
                .chain(&after)
                .all(|command| !matches!(command.action, Action::Room(_)))
        );
        assert!(after.iter().any(|command| command.action == Action::RoomPicker));
    }

    #[test]
    fn palette_search_includes_shortcuts_and_preserves_existing_workflows() {
        assert_eq!(palette(Context::default(), "Appearance").len(), 3);
        assert!(palette(Context::default(), "Attach").is_empty());
        assert!(palette(Context::default(), "Find in conversation").is_empty());
        let view = ViewKey { room: "!room:test".into(), thread: None };
        let context = Context { view: Some(&view), ..Default::default() };
        assert!(
            palette(context, "Attach")
                .iter()
                .any(|entry| entry.action == Action::Upload)
        );
        assert!(
            palette(context, "Find in conversation")
                .iter()
                .any(|entry| entry.action == Action::Search)
        );
        assert_eq!(palette(Context::default(), "Ctrl+L")[0].action, Action::PaneRight);
        assert!(
            !palette(Context::default(), "")
                .iter()
                .any(|command| command.action == Action::Palette)
        );
        assert!(!palette(Context::default(), "").iter().any(|command| {
            matches!(
                command.action,
                Action::Favorite |
                    Action::Image |
                    Action::React |
                    Action::ReactionInfo |
                    Action::MessageActions
            )
        }));
        let compose = palette(Context::default(), "Write a message").remove(0);
        assert_eq!(compose.shortcut, None);
        assert_eq!(palette(Context::default(), "Ctrl+J")[0].action, Action::PaneDown);
        assert_eq!(compose.description, "Focus message composer");
    }
}

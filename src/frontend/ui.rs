use super::appearance::{self, Appearance};
use super::commands::{self, Action};
use super::components::{self, ActionRole};
use super::image_viewer::ImageViewer;
use super::model::*;
use super::secret_field::SecretField;
use super::sidebar::{self, SidebarRow, SidebarTarget};
use super::{dialog, reactions};
#[path = "sidebar_list.rs"]
mod sidebar_list;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use opentui::prelude::*;
use opentui::widget::WeakWidget;
use sidebar_list::{SidebarList, SidebarOption, SpaceOption};

use super::audio_viewer::{AudioAction, AudioViewer, AudioViewerState};
use super::command_queue::IntentSender;
use super::video_viewer::VideoViewer;
#[path = "audio_ui.rs"]
mod audio_ui;
use audio_ui::AudioUi;
#[path = "location_ui.rs"]
mod location_ui;
use super::{emoji_completion, media, mentions, message_interaction};
use crate::base::VerifyAction;

#[path = "attachment_ui.rs"]
mod attachment_ui;
use attachment_ui::AttachmentState;

#[path = "video_ui.rs"]
mod video_ui;
use video_ui::VideoUi;
#[path = "details_focus_ui.rs"]
mod details_focus_ui;
#[path = "direct_message_ui.rs"]
mod direct_message_ui;
#[path = "emoji_completion_ui.rs"]
mod emoji_completion_ui;
#[path = "help_ui.rs"]
mod help_ui;
#[path = "history_scroll_ui.rs"]
mod history_scroll_ui;
#[path = "keyboard_client.rs"]
mod keyboard_client;
#[path = "keyboard_ui.rs"]
mod keyboard_ui;
#[path = "message_details_ui.rs"]
mod message_details_ui;
#[path = "message_find_ui.rs"]
mod message_find_ui;
#[path = "quick_picker_ui.rs"]
mod quick_picker_ui;
#[path = "read_admission_ui.rs"]
mod read_admission_ui;
#[path = "read_receipts_ui.rs"]
mod read_receipts_ui;
#[path = "rich_message_ui.rs"]
mod rich_message_ui;
#[path = "room_picker_ui.rs"]
mod room_picker_ui;
#[path = "space_navigation_ui.rs"]
mod space_navigation_ui;
use read_admission_ui::ReadAdmissionUi;

#[path = "send_queue_ui.rs"]
mod send_queue_ui;

#[path = "trust_ui.rs"]
mod trust_ui;

#[derive(Clone, Default)]
struct Draft {
    text: String,
    reply: Option<String>,
    edit: Option<String>,
    context: String,
    before_edit: Option<String>,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.text.is_empty() &&
            self.reply.is_none() &&
            self.edit.is_none() &&
            self.context.is_empty() &&
            self.before_edit.as_ref().is_none_or(String::is_empty)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Navigation {
    Accounts,
    Notification,
    SignIn,
    LoggedOut,
}

#[derive(Clone, Default)]
pub(super) struct SavedDrafts {
    drafts: HashMap<ViewKey, Draft>,
    view: Option<ViewKey>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dialog {
    Palette,
    RoomPicker,
    MessageFind,
    Join,
    DirectMessage,
    Upload,
    Help,
    Verification,
    Recovery,
    Logout,
    Image,
    Gallery,
    Links,
    Video,
    Audio,
    Reaction,
    ReactionInfo,
    ReadBy,
    MessageActions,
    MessageDetails,
}

impl Dialog {
    fn max_width(self) -> u16 {
        match self {
            Self::Palette | Self::RoomPicker => 74,
            Self::Logout |
            Self::Reaction |
            Self::ReactionInfo |
            Self::ReadBy |
            Self::MessageDetails |
            Self::MessageActions |
            Self::Gallery |
            Self::Links => 50,
            _ => 58,
        }
    }

    fn layout(self) -> dialog::Layout {
        let max_width = self.max_width();
        let (content_rows, sections) = match self {
            Self::Join | Self::Upload => (1, 3),
            Self::DirectMessage => (7, 4),
            Self::Logout => (4, 3),
            Self::Recovery |
            Self::Verification |
            Self::ReactionInfo |
            Self::ReadBy |
            Self::MessageDetails |
            Self::MessageActions |
            Self::Gallery |
            Self::Links => (8, 3),
            Self::Palette | Self::RoomPicker | Self::MessageFind | Self::Reaction => (9, 4),
            Self::Help => (11, 4),
            Self::Image | Self::Video | Self::Audio => (8, 3),
        };
        dialog::Layout { max_width, content_rows, sections }
    }
}

pub(super) fn add_keyboard_metadata(catalogue: &mut crate::keyboard_config::Catalogue) {
    keyboard_client::catalogue_defaults(catalogue);
    super::keyboard_catalogue::add_specs(catalogue, keyboard_ui::catalogue_specs());
}

struct Model {
    user_id: String,
    snapshot: Snapshot,
    view: Option<ViewKey>,
    drafts: HashMap<ViewKey, Draft>,
    draft: Draft,
    selected_message: Option<usize>,
    filtered_rooms: Vec<String>,
    sidebar_rows: Vec<SidebarRow>,
    collapsed: HashSet<String>,
    compact_sidebar_focus: bool,
    mention_candidates: Vec<MemberItem>,
    emoji_candidates: Vec<emoji_completion::Choice>,
    mention_dismissed: Option<(String, usize)>,
    palette_actions: Vec<Action>,
    palette_query: String,
    preference_picker: bool,
    dialog: Option<Dialog>,
    appearance: Appearance,
    connection_status: ConnectionStatus,
    compose_permission: ComposePermission,
    trust_warnings: Vec<TrustWarning>,
    sidebar_open: bool,
    details_open: bool,
    focused: bool,
    next_nonce: u64,
    pending: HashMap<u64, (ViewKey, Draft)>,
    demo_messages: HashMap<ViewKey, Vec<MessageItem>>,
    recovery_status: RecoveryStatus,
    recovery_busy: bool,
    recovery_prompt_enabled: bool,
    recovery_prompted: bool,
    recovery_feedback: Option<String>,
    dialog_epoch: u64,
    direct_message: direct_message_ui::State,
    recovery_owner: Option<u64>,
    logout_busy: bool,
    logout_feedback: Option<String>,
    image_request: Option<(ImageTarget, media::ImageAttachment)>,
    gallery_choices: Vec<(ImageTarget, media::ImageAttachment, String)>,
    reaction_target: Option<(ViewKey, String)>,
    reaction_choices: Vec<reactions::Choice>,
    reaction_info: Option<(ViewKey, String, Option<String>)>,
    read_by_target: Option<message_interaction::Target>,
    read_by_restore_message: bool,
    read_by_in_panel: bool,
    pending_reactions: HashSet<(String, String, String)>,
    pending_queue_actions: HashSet<(String, String)>,
    message_action_target: Option<message_interaction::Target>,
    message_action_choices: Vec<message_interaction::Action>,
}

#[derive(Clone)]
enum PreviewState {
    Loading,
    Ready(ImageView),
    Failed(String),
}

struct PreviewEntry {
    image: media::ImageAttachment,
    state: PreviewState,
}

#[derive(Clone)]
pub(super) struct ClientUi {
    model: Rc<RefCell<Model>>,
    tx: Option<IntentSender>,
    read_admission: Rc<RefCell<ReadAdmissionUi>>,
    pub(super) composer: Textarea,
    composer_frame: View,
    composer_title: Text,
    compose_hint: Text,
    compose_footer: View,
    composer_rows: Rc<Cell<u16>>,
    context: Text,
    header: View,
    footer: View,
    header_leading: View,
    brand: Text,
    connection_dot: Text,
    connection_label: Text,
    footer_hint: Text,
    footer_width: Rc<Cell<u16>>,
    sidebar: View,
    room_filter: Input,
    pub(super) rooms: SidebarList,
    mention_list: Select,
    favorite_button: Text,
    previews: Rc<RefCell<HashMap<ImageTarget, PreviewEntry>>>,
    preview_order: Rc<RefCell<VecDeque<ImageTarget>>>,
    inline_images: Rc<RefCell<Vec<ImageView>>>,
    avatars: Rc<RefCell<read_receipts_ui::Avatars>>,
    viewer: Rc<RefCell<Option<ImageViewer>>>,
    video_viewer: Rc<RefCell<Option<VideoViewer>>>,
    videos: Rc<RefCell<VideoUi>>,
    audio_viewer: Rc<RefCell<Option<AudioViewer>>>,
    audio: Rc<RefCell<AudioUi>>,
    heading: Text,
    topic: Text,
    pub(super) timeline: ScrollBox,
    message_actions: View,
    message_cards: Rc<RefCell<HashMap<message_interaction::Target, WeakWidget>>>,
    message_paging: Rc<Cell<bool>>,
    history_scroll: Rc<RefCell<history_scroll_ui::State>>,
    history_scroll_position: Rc<Cell<f64>>,
    history_older: Text,
    history_newer: Text,
    latest_bar: View,
    latest_button: Text,
    search: Input,
    typing: Text,
    safety_notice: Text,
    compose_attach: Text,
    compose_send: Text,
    status: Text,
    details: View,
    details_body: ScrollBox,
    read_by_header: View,
    read_by_filter: Input,
    read_by_close: Text,
    read_by_return_focus: Rc<RefCell<Option<WeakWidget>>>,
    details_focus: Rc<RefCell<details_focus_ui::State>>,
    keyboard: Rc<RefCell<keyboard_ui::State>>,
    foundation: Rc<RefCell<keyboard_client::State>>,
    help: Rc<RefCell<help_ui::State>>,
    room_picker: Rc<RefCell<room_picker_ui::State>>,
    space_navigation: Rc<RefCell<space_navigation_ui::State>>,
    space_rail: ScrollBox,
    scope_heading: Text,
    scope_empty: Text,
    finder: Rc<RefCell<message_find_ui::State>>,
    finder_results: Select,
    finder_heading: Text,
    message_details: Rc<RefCell<message_details_ui::State>>,
    rich_messages: Rc<RefCell<rich_message_ui::State>>,
    modal: View,
    backdrop: View,
    modal_title: Text,
    modal_input: Input,
    modal_input_row: View,
    quick_prompt: Text,
    upload_browse: Text,
    attachment: Rc<RefCell<AttachmentState>>,
    modal_list: Select,
    modal_body: ScrollBox,
    modal_buttons: View,
    chrome_buttons: Rc<RefCell<Vec<Text>>>,
    chrome_labels: Rc<RefCell<Vec<(Text, bool)>>>,
    dialog_controls: Rc<RefCell<Vec<AnyWidget>>>,
    dialog_actions: Rc<RefCell<Vec<(Text, ActionRole, String)>>>,
    dialog_return_focus: Rc<RefCell<Option<WeakWidget>>>,
    demo: bool,
    recovery_field: Custom<SecretField>,
    recovery_enabled: Rc<Cell<bool>>,
}

/// A small, keyboard-accessible button built from a native OpenTUI text widget.
fn button(app: &App, label: &str, action: impl Fn(&mut Cx<'_>) + 'static) -> Text {
    components::action_text(app, label, ActionRole::Secondary, action)
}

impl ClientUi {
    pub(super) fn notification_navigation_allowed(&self) -> bool {
        let model = self.model.borrow();
        model.dialog.is_none() && !model.logout_busy && model.pending.is_empty()
    }

    pub(super) fn notification_notice(&self, message: String) {
        self.set_status(message);
    }

    pub(super) fn open_notification(
        &self,
        app: &App,
        request: &crate::desktop_notifications::ActivationRequest,
    ) {
        use crate::desktop_notifications::ThreadScope;
        let room = request.target.room.to_string();
        let thread = match &request.target.thread {
            ThreadScope::Root(root) => Some(root.to_string()),
            _ => None,
        };
        // Ordinary selection saves the outgoing draft and cancels stale focus requests.
        self.cancel_notification_focus();
        let main = ViewKey { room: room.clone(), thread: None };
        let same_view = self.model.borrow().view.as_ref() == Some(&main);
        self.select_view(app, main.clone());
        if same_view {
            // Selecting an already selected room normally does nothing. A new
            // notification still supersedes older asynchronous reference work.
            self.emit(app, Intent::View(main));
        }
        self.model.borrow_mut().selected_message = None;
        if let Some(event) = &request.target.event {
            if matches!(request.target.thread, ThreadScope::Unresolved) {
                self.set_status(
                    "Opened the conversation; the notification message scope is unavailable.",
                );
            } else {
                self.start_notification_focus(app, ViewKey { room, thread }, event.to_string());
            }
        }
    }
    pub fn build(app: &App, user: &str, tx: Option<IntentSender>, demo: bool) -> Self {
        let theme = app.theme();
        let room_filter = Input::new(app).placeholder("Search rooms…").height(1);
        let rooms = SidebarList::new(app).grow(1.0);
        let mention_list = Select::new(app)
            .height(1)
            .show_description(false)
            .show_indicator(true)
            .focusable(false)
            .visible(false);
        let favorite_button = Text::new(app, " ☆ ")
            .fg(theme.accent)
            .height(1)
            .shrink(0.0)
            .focusable(true)
            .mouse_pointer(MousePointer::POINTER)
            .visible(false);
        let sidebar = View::new(app)
            .width(29)
            .shrink(0.0)
            .padding_x(1)
            .gap(1)
            .border(BorderStyle::Rounded)
            .border_color(theme.border);
        let brand = Text::new(app, "ode")
            .width(4)
            .align(Alignment::Center)
            .bold()
            .fg(theme.accent);
        let account = Text::new(app, if demo { "OFFLINE DEMO" } else { user })
            .fg(theme.muted)
            .height(1)
            .min_width(0);
        sidebar.add(&account);
        sidebar.add(&room_filter).add(&rooms);
        let header = View::new(app).row().height(1).shrink(0.0);
        let footer = View::new(app).row().height(1).padding_x(2).gap(1).shrink(0.0);
        let header_leading = View::new(app).row().width(29).padding_x(2).shrink(0.0).child(&brand);
        let connection_dot = Text::new(app, "●")
            .fg(theme.muted)
            .height(1)
            .width(1)
            .shrink(0.0)
            .selectable(false);
        let connection_label = Text::new(app, "Connecting…").fg(theme.muted).height(1).shrink(0.0);
        let footer_hint = components::compact_action_label(app, "? Help");
        let heading = Text::new(app, "Your conversations")
            .bold()
            .height(1)
            .min_width(0)
            .grow(1.0);
        let topic = Text::new(app, "Choose a room to get started.").fg(theme.muted).height(1);
        let timeline = ScrollBox::new(app)
            .grow(1.0)
            .min_height(1)
            .sticky(true)
            .content_gap(1)
            .content_padding(1);
        let message_actions = View::new(app)
            .row()
            .flex_wrap(Wrap::Wrap)
            .gap(1)
            .shrink(0.0)
            .visible(false);
        let search = Input::new(app)
            .placeholder("Find in this conversation…  Escape to close")
            .height(1)
            .visible(false);
        let composer = Textarea::new(app)
            .min_height(1)
            .max_height(6)
            .shrink(0.0)
            .colors(theme.foreground, Color::TRANSPARENT)
            .focused_colors(theme.foreground, Color::TRANSPARENT)
            .placeholder("Write a message…");
        let context = Text::new(app, "").fg(theme.muted).height(1).visible(false);
        let composer_title = Text::new(app, "Message").fg(theme.muted).height(1);
        let compose_hint = Text::new(app, "").fg(theme.muted).height(1).min_width(0).grow(1.0);
        let compose_footer = View::new(app)
            .row()
            .gap(3)
            .height(2)
            .padding_edge(Edge::Top, 1)
            .shrink(0.0);
        let composer_frame = View::new(app)
            .border(BorderStyle::Rounded)
            .border_color(theme.border)
            .focus_border_color(theme.accent)
            .padding_x(1)
            .title(" Message ")
            .shrink(0.0)
            .child(&context)
            .child(&composer);
        let typing = Text::new(app, "").fg(theme.muted).height(1).visible(false);
        let safety_notice = components::action_label(app, "", ActionRole::Destructive)
            .min_width(0)
            .visible(false)
            .focusable(false);
        let compose_attach = components::action_label(app, "+ Attach", ActionRole::Secondary);
        let compose_send = components::action_label(app, "Send ↵", ActionRole::Secondary);
        let status = Text::new(app, "").fg(theme.muted).height(1).min_width(0).grow(1.0);
        let latest_button =
            components::action_label(app, "↓ Jump to latest", ActionRole::Secondary);
        let latest_bar = View::new(app)
            .row()
            .justify(Justify::Center)
            .height(1)
            .shrink(0.0)
            .visible(false)
            .child(&latest_button);
        let details_body = ScrollBox::new(app).grow(1.0).min_height(0).content_gap(1);
        let read_by_filter = Input::new(app)
            .placeholder("Filter name or Matrix ID")
            .height(1)
            .shrink(0.0)
            .visible(false);
        let read_by_close = components::action_label(app, "Close", ActionRole::Secondary);
        let read_by_header = View::new(app)
            .row()
            .height(1)
            .shrink(0.0)
            .gap(1)
            .visible(false)
            .child(&Text::new(app, "Who has read").bold().grow(1.0).height(1).min_width(0));
        let details = View::new(app)
            .width(29)
            .shrink(0.0)
            .padding_x(1)
            .gap(1)
            .border(BorderStyle::Rounded)
            .border_color(theme.border)
            .bg(theme.background)
            .visible(false);
        let dialog::Shell {
            root: modal,
            title: modal_title,
            input: modal_input,
            input_row: modal_input_row,
            list: modal_list,
            body: modal_body,
            footer: modal_buttons,
        } = dialog::Shell::new(app);
        let upload_browse =
            components::action_label(app, "Browse…", ActionRole::Secondary).visible(false);
        modal_input_row.add(&upload_browse);
        let quick_prompt = components::compact_action_label(app, ">").width(1).focusable(false);
        let backdrop = View::new(app)
            .absolute()
            .position(Edge::Left, 0)
            .position(Edge::Right, 0)
            .position(Edge::Top, 0)
            .position(Edge::Bottom, 0)
            .z_index(9)
            .bg(backdrop_color(app))
            .visible(false);
        let recovery_enabled = Rc::new(Cell::new(true));
        let recovery_field = Custom::new(
            app,
            SecretField::new(recovery_enabled.clone(), theme, "Enter your recovery key")
                .with_app_instance(app.instance_id()),
        )
        .height(1)
        .focusable(true);
        let ui = Self {
            read_admission: Rc::new(RefCell::new(ReadAdmissionUi::default())),
            model: Rc::new(RefCell::new(Model {
                user_id: user.into(),
                snapshot: Snapshot::default(),
                view: None,
                drafts: HashMap::new(),
                draft: Draft::default(),
                selected_message: None,
                filtered_rooms: vec![],
                sidebar_rows: vec![],
                collapsed: HashSet::new(),
                compact_sidebar_focus: false,
                mention_candidates: vec![],
                emoji_candidates: vec![],
                mention_dismissed: None,
                palette_actions: vec![],
                palette_query: String::new(),
                preference_picker: false,
                dialog: None,
                appearance: super::preference_profiles::appearance(),
                connection_status: ConnectionStatus::Connecting,
                compose_permission: ComposePermission::Allowed,
                trust_warnings: vec![],
                sidebar_open: true,
                details_open: false,
                focused: true,
                next_nonce: 1,
                pending: HashMap::new(),
                demo_messages: HashMap::new(),
                recovery_status: RecoveryStatus::Checking,
                recovery_busy: false,
                recovery_prompt_enabled: false,
                recovery_prompted: false,
                recovery_feedback: None,
                dialog_epoch: 0,
                direct_message: direct_message_ui::State::default(),
                recovery_owner: None,
                logout_busy: false,
                logout_feedback: None,
                image_request: None,
                gallery_choices: Vec::new(),
                reaction_target: None,
                reaction_choices: vec![],
                reaction_info: None,
                read_by_target: None,
                read_by_restore_message: false,
                read_by_in_panel: false,
                pending_reactions: HashSet::new(),
                pending_queue_actions: HashSet::new(),
                message_action_target: None,
                message_action_choices: vec![],
            })),
            tx,
            composer,
            composer_frame,
            composer_title,
            compose_hint,
            compose_footer,
            composer_rows: Rc::new(Cell::new(3)),
            context,
            header,
            footer,
            header_leading,
            brand,
            connection_dot,
            connection_label,
            footer_hint,
            footer_width: Rc::new(Cell::new(app.size().0)),
            sidebar,
            room_filter,
            rooms,
            mention_list,
            favorite_button,
            previews: Rc::new(RefCell::new(HashMap::new())),
            preview_order: Rc::new(RefCell::new(VecDeque::new())),
            inline_images: Rc::new(RefCell::new(Vec::new())),
            avatars: Rc::new(RefCell::new(read_receipts_ui::Avatars::default())),
            viewer: Rc::new(RefCell::new(None)),
            video_viewer: Rc::new(RefCell::new(None)),
            audio_viewer: Rc::new(RefCell::new(None)),
            audio: Rc::new(RefCell::new(AudioUi::default())),
            videos: Rc::new(RefCell::new(VideoUi::default())),
            heading,
            topic,
            timeline,
            message_actions,
            message_cards: Rc::new(RefCell::new(HashMap::new())),
            message_paging: Rc::new(Cell::new(false)),
            history_scroll: Rc::new(RefCell::new(history_scroll_ui::State::default())),
            history_scroll_position: Rc::new(Cell::new(0.0)),
            history_older: components::action_label(
                app,
                "↑ Load earlier messages",
                ActionRole::Secondary,
            ),
            history_newer: components::action_label(app, "↓ Newer messages", ActionRole::Secondary),
            latest_bar,
            latest_button,
            search,
            typing,
            safety_notice,
            compose_attach,
            compose_send,
            status,
            details,
            details_body,
            read_by_header,
            read_by_filter,
            read_by_close,
            read_by_return_focus: Rc::new(RefCell::new(None)),
            details_focus: Rc::new(RefCell::new(details_focus_ui::State::default())),
            keyboard: Rc::new(RefCell::new(keyboard_ui::State::default())),
            foundation: Rc::new(RefCell::new(keyboard_client::State::default())),
            help: Rc::new(RefCell::new(help_ui::State::default())),
            room_picker: Rc::new(RefCell::new(room_picker_ui::State::default())),
            space_navigation: Rc::new(RefCell::new(space_navigation_ui::State::default())),
            space_rail: ScrollBox::new(app).width(6).shrink(0.0).min_height(0).content_gap(0),
            scope_empty: Text::new(app, "No rooms in this scope.")
                .fg(theme.muted)
                .wrap(WrapMode::Word)
                .shrink(0.0)
                .visible(false),
            scope_heading: Text::new(app, "Home")
                .fg(theme.foreground)
                .bold()
                .selectable(false)
                .height(1)
                .shrink(0.0)
                .min_width(0),
            finder: Rc::new(RefCell::new(message_find_ui::State::default())),
            finder_heading: Text::new(app, "Search · Loaded messages")
                .height(1)
                .shrink(0.0)
                .visible(false),
            finder_results: Select::new(app)
                .grow(1.0)
                .min_height(2)
                .show_description(true)
                .visible(false),
            message_details: Rc::new(RefCell::new(message_details_ui::State::default())),
            rich_messages: Rc::new(RefCell::new(rich_message_ui::State::default())),
            modal,
            backdrop,
            modal_title,
            modal_input,
            modal_input_row,
            quick_prompt,
            upload_browse,
            attachment: Rc::new(RefCell::new(AttachmentState::default())),
            modal_list,
            modal_body,
            modal_buttons,
            chrome_buttons: Rc::new(RefCell::new(vec![])),
            chrome_labels: Rc::new(RefCell::new(vec![(account.clone(), false)])),
            dialog_controls: Rc::new(RefCell::new(vec![])),
            dialog_actions: Rc::new(RefCell::new(vec![])),
            dialog_return_focus: Rc::new(RefCell::new(None)),
            demo,
            recovery_field,
            recovery_enabled,
        };

        ui.scope_foundation(app);
        ui.foundation.borrow_mut().app = Some(app.downgrade());
        ui.foundation.borrow_mut().generation_subscription =
            Some(super::keyboard_surfaces::subscribe_generation(app));
        let header = View::new(app)
            .row()
            .grow(1.0)
            .min_width(0)
            .padding_x(1)
            .padding_edge(Edge::Left, 2)
            .gap(1)
            .child(&ui.heading);
        ui.header.add(&ui.header_leading).add(&header);
        header.add(&ui.favorite_button);
        let ui_favorite = ui.clone();
        components::activate(&ui.favorite_button, move |cx| {
            ui_favorite.execute_action(cx, Action::Favorite)
        });
        header.add(&ui.chrome_button(app, "Rooms", {
            let ui = ui.clone();
            move |cx| ui.execute_action(cx, Action::ToggleSidebar)
        }));
        header.add(&ui.chrome_button(app, "Find", {
            let ui = ui.clone();
            move |cx| ui.execute_action(cx, Action::Search)
        }));
        header.add(&ui.chrome_button(app, "Commands", {
            let ui = ui.clone();
            move |cx| ui.execute_action(cx, Action::Palette)
        }));
        let compose_buttons = ui.compose_footer.clone();
        components::activate(&ui.compose_attach, {
            let ui = ui.clone();
            move |cx| ui.execute_action(cx, Action::Upload)
        });
        ui.chrome_buttons.borrow_mut().push(ui.compose_attach.clone());
        compose_buttons.add(&ui.compose_attach);
        compose_buttons.add(&ui.compose_hint);
        ui.chrome_labels.borrow_mut().push((ui.compose_hint.clone(), false));
        components::activate(&ui.compose_send, {
            let ui = ui.clone();
            move |cx| ui.send(cx)
        });
        ui.chrome_buttons.borrow_mut().push(ui.compose_send.clone());
        compose_buttons.add(&ui.compose_send);
        components::activate(&ui.safety_notice, {
            let ui = ui.clone();
            move |cx| ui.activate_safety(cx)
        });
        ui.composer_frame.add(&compose_buttons);
        let chat = View::new(app)
            .grow(1.0)
            .min_width(0)
            .padding_x(1)
            .padding_edge(Edge::Top, 1)
            .child(&ui.topic)
            .child(&ui.timeline)
            .child(&ui.typing)
            .child(&ui.safety_notice)
            .child(&ui.mention_list)
            .child(&ui.latest_bar)
            .child(&ui.composer_frame);
        ui.space_rail.content_view().padding_edge(Edge::Top, 1);
        ui.sidebar
            .clear()
            .add(&account)
            .add(&ui.scope_heading)
            .add(&ui.room_filter)
            .add(&ui.scope_empty)
            .add(&ui.rooms);
        ui.sidebar.add(&ui.chrome_button(app, "+ New direct message", {
            let ui = ui.clone();
            move |cx| ui.execute_action(cx, Action::DirectMessage)
        }));
        ui.sidebar.add(&ui.chrome_button(app, "+ Join a room", {
            let ui = ui.clone();
            move |cx| ui.execute_action(cx, Action::Join)
        }));
        ui.sidebar.add(&ui.chrome_button(app, "Verify devices", {
            let ui = ui.clone();
            move |cx| ui.execute_action(cx, Action::Verify)
        }));
        ui.sidebar.add(&ui.chrome_button(
            app,
            if demo {
                "Sign in / Accounts"
            } else {
                "Accounts"
            },
            {
                let ui = ui.clone();
                move |cx| ui.open_accounts(cx)
            },
        ));
        ui.details
            .add(
                &View::new(app)
                    .row()
                    .height(1)
                    .shrink(0.0)
                    .child(&Text::new(app, "Context").bold().grow(1.0).min_width(0))
                    .child(&ui.read_by_close),
            )
            .add(&ui.read_by_header)
            .add(&ui.read_by_filter)
            .add(&ui.details_body);
        ui.footer
            .add(&ui.connection_dot)
            .add(&ui.connection_label)
            .add(&ui.status)
            .add(&ui.footer_hint);
        app.root()
            .add(&ui.header)
            .add(
                &View::new(app)
                    .row()
                    .grow(1.0)
                    .min_height(0)
                    .child(&ui.space_rail)
                    .child(&ui.sidebar)
                    .child(&chat)
                    .child(&ui.details),
            )
            .add(&ui.footer)
            .add(&ui.backdrop)
            .add(&ui.modal);
        let image_ui = ui.clone();
        let viewer = ImageViewer::new(app, move |cx| image_ui.close_dialog(cx));
        viewer.set_origin_guard(ui.media_origin_guard(app));
        app.root().add(&viewer.root);
        *ui.viewer.borrow_mut() = Some(viewer);
        let close_ui = ui.clone();
        let external_ui = ui.clone();
        let video_viewer = VideoViewer::new(
            app,
            move |cx| close_ui.close_dialog(cx),
            move |cx| external_ui.open_video_externally(cx),
        );
        video_viewer.set_origin_guard(ui.media_origin_guard(app));
        app.root().add(&video_viewer.root);
        *ui.video_viewer.borrow_mut() = Some(video_viewer);
        let audio_ui = ui.clone();
        let audio_viewer =
            AudioViewer::new(app, move |cx, action| audio_ui.audio_action(cx, action));
        audio_viewer.set_origin_guard(ui.media_origin_guard(app));
        app.root().add(&audio_viewer.root);
        *ui.audio_viewer.borrow_mut() = Some(audio_viewer);
        let audio_ui = ui.clone();
        app.set_interval(std::time::Duration::from_millis(100), move |cx| {
            if !audio_ui.header.is_shown() ||
                !dialog::is_attached(cx, &audio_ui.header) ||
                (audio_ui.model.borrow().dialog == Some(Dialog::Audio) &&
                    audio_ui.audio_viewer.borrow().as_ref().is_some_and(|viewer| {
                        !viewer.root.is_shown() || !dialog::is_attached(cx, &viewer.root)
                    }))
            {
                audio_ui.release_audio(cx);
            }
        });
        ui.backdrop.on_click({
            let ui = ui.clone();
            move |cx, _| ui.close_dialog(cx)
        });
        ui.bind(app);
        ui.apply_sidebar_theme(app);
        ui.render_connection(app);
        ui.render_safety(app);
        ui.responsive(app);
        ui.composer.focus();
        ui.navigation_effective(&ui.keyboard_interaction(app));
        super::keyboard_surfaces::activate_current()
            .expect("complete keyboard generation must initialize before input");
        ui
    }

    fn bind(&self, app: &App) {
        let status = self.status.downgrade_typed();
        app.on_message(move |_, rejected: &super::keyboard_surfaces::GenerationRejected| {
            if let Some(status) = status.upgrade() {
                status.set_text(format!("Keyboard bindings unchanged: {}", rejected.0));
            }
        });
        let ui = self.clone();
        app.on_message(move |cx, _: &super::keyboard_surfaces::GenerationChanged| {
            let dialog = ui.model.borrow().dialog;
            match dialog {
                Some(Dialog::Help) => ui.render_help(cx),
                Some(Dialog::Palette) => ui.render_palette(cx),
                _ => {},
            }
            ui.refresh_footer_hint();
            if ui.composer.is_focused() {
                ui.mention_hint(ui.mention_list.is_visible());
            }
            if dialog == Some(Dialog::Image) &&
                let Some(viewer) = ui.viewer.borrow().as_ref()
            {
                viewer.resize(cx);
            }
            if dialog == Some(Dialog::Audio) &&
                let Some(viewer) = ui.audio_viewer.borrow().as_ref()
            {
                viewer.resize(cx);
            }
            if dialog == Some(Dialog::Video) &&
                let Some(viewer) = ui.video_viewer.borrow().as_ref()
            {
                viewer.resize(cx);
            }
        });
        let model = Rc::downgrade(&self.model);
        let state = Rc::downgrade(&self.foundation);
        let weak_app = app.downgrade();
        let scene = self.header.downgrade_typed();
        let custom_composer = self.composer.downgrade();
        self.foundation
            .borrow()
            .shared
            .set_availability(move |action, invocation| {
                let (Some(model), Some(state), Some(app)) =
                    (model.upgrade(), state.upgrade(), weak_app.upgrade())
                else {
                    return Err("The account is no longer available.".into());
                };
                if scene.upgrade().is_none_or(|scene| !dialog::is_attached(&app, &scene)) {
                    return Err("The originating client scene is no longer available.".into());
                }
                if !invocation
                    .origin
                    .facts
                    .contains(&format!("client.instance:{}", state.borrow().client_session))
                {
                    return Err("The originating client scene has been replaced.".into());
                }
                let independent = matches!(
                    action,
                    Action::Palette |
                        Action::Help |
                        Action::PreferenceProfiles |
                        Action::PreferenceProfile(_) |
                        Action::Quit |
                        Action::NotificationSettings |
                        Action::Appearance(_) |
                        Action::Accounts |
                        Action::SignIn |
                        Action::Logout
                );
                if !independent &&
                    invocation.origin.session !=
                        keyboard_client::session_identity(
                            &app,
                            model.borrow().view.as_ref(),
                            state.borrow().session_epoch,
                            state.borrow().client_session,
                        )
                {
                    return Err("The originating conversation is no longer available.".into());
                }
                if matches!(action, Action::Custom { .. }) {
                    let composer = custom_composer
                        .upgrade()
                        .ok_or("The originating composer is no longer available.")?;
                    if !invocation.origin.path.iter().any(|context| context == "composer") ||
                        invocation.origin.instance as u32 != composer.id() ||
                        !composer.is_shown() ||
                        !composer.is_focusable() ||
                        !dialog::is_attached(&app, &composer)
                    {
                        return Err(
                            "Focus the message composer before invoking this action.".into()
                        );
                    }
                    if model.borrow().view.is_none() ||
                        model.borrow().connection_status == ConnectionStatus::SessionExpired
                    {
                        return Err("The originating conversation is no longer available.".into());
                    }
                    let pinned = state
                        .borrow()
                        .custom_actions
                        .clone()
                        .ok_or("Lua actions are not available.")?;
                    if super::preference_profiles::action_runtime()
                        .is_none_or(|current| !Rc::ptr_eq(&pinned, &current))
                    {
                        return Err(
                            "The action configuration has changed. Reopen the client.".into()
                        );
                    }
                }
                if let Action::Room(room) = action &&
                    !model
                        .borrow()
                        .snapshot
                        .rooms
                        .iter()
                        .any(|candidate| candidate.id.as_str() == room.as_str())
                {
                    return Err("That room is no longer available in this account.".into());
                }
                Ok(())
            });
        self.bind_read_by(app);
        self.bind_details_focus();
        self.bind_message_find();
        self.bind_room_picker();
        self.bind_space_navigation();
        let ui = self.clone();
        components::activate(&self.latest_button, move |cx| {
            ui.jump_to_latest(cx);
            ui.composer.focus();
        });
        self.bind_attachment(app);
        self.bind_help_origin();
        let ui = self.clone();
        components::activate(&self.footer_hint, move |cx| ui.execute_action(cx, Action::Help));
        let ui = self.clone();
        components::activate(&self.quick_prompt, move |cx| {
            ui.activate_picker_prompt(cx);
        });
        let ui = self.clone();
        app.on_message(move |cx, event: &BackendEvent| ui.receive(cx, event.clone()));
        let ui = self.clone();
        self.room_filter.on_change(move |cx, _| ui.render_rooms(cx));
        let ui = self.clone();
        self.room_filter.on_key(move |cx, key| {
            if let Some(operation) = ui.navigation_action(
                cx,
                key,
                "room_search.activate",
                "room_search",
                keyboard_ui::navigation_defaults("room_search.activate"),
            ) {
                if operation == "room_list.focus" {
                    ui.rooms.focus();
                }
                cx.prevent_default();
                cx.stop_propagation();
            }
        });
        let ui = self.clone();
        self.rooms.on_focus(move |cx, focused| {
            ui.rooms.show_indicator(false);
            ui.sidebar.border_color(if focused {
                cx.theme().accent
            } else {
                cx.theme().border
            });
        });
        let ui = self.clone();
        self.rooms.on_change(move |cx, index, _| {
            let focused = ui.rooms.is_focused();
            let opened_room = ui.choose_room(cx, index);
            if focused && opened_room {
                // Keep keyboard room navigation in the list, including the compact
                // sidebar, without rerendering or changing its selected folder.
                ui.model.borrow_mut().compact_sidebar_focus = true;
                ui.responsive(cx);
                ui.rooms.focus();
            }
            cx.prevent_default();
        });
        let ui = self.clone();
        self.rooms.on_select(move |cx, index, _| {
            ui.activate_sidebar(cx, index);
            cx.prevent_default();
        });
        let ui = self.clone();
        self.rooms.on_visible_change(move |cx| ui.sync_sidebar_avatars(cx));
        let ui = self.clone();
        self.rooms.on_key(move |cx, key| {
            let action = ui.navigation_action(
                cx,
                key,
                "room_list.local",
                "room_list",
                keyboard_ui::navigation_defaults("room_list.local"),
            );
            match action {
                Some("control.activate") => ui.activate_sidebar(cx, ui.rooms.selected()),
                Some("tree.collapse") => ui.disclose_sidebar(cx, false),
                Some("tree.expand") => ui.disclose_sidebar(cx, true),
                Some("room_search.focus") => {
                    ui.room_filter.focus();
                },
                Some(_) => {},
                None => return,
            }
            cx.prevent_default();
            cx.stop_propagation();
        });
        let ui = self.clone();
        self.composer.on_focus(move |cx, focused| {
            if focused && !ui.composer.is_focused() {
                return;
            }
            if focused {
                ui.model.borrow_mut().compact_sidebar_focus = false;
                ui.responsive(cx);
                ui.update_mentions(cx);
            } else {
                ui.mention_list.visible(false);
                ui.mention_hint(false);
            }
            ui.refresh_footer_hint();
        });
        let ui = self.clone();
        self.composer.on_change(move |cx, text| {
            let view = {
                let mut m = ui.model.borrow_mut();
                m.draft.text = text.to_owned();
                m.view.clone()
            };
            if !text.is_empty() &&
                ui.compose_problem().is_none() &&
                let Some(view) = view
            {
                ui.emit(cx, Intent::Typing(view));
            }
            ui.update_mentions(cx);
        });
        let ui = self.clone();
        self.composer.on_cursor_change(move |cx, _, _| ui.update_mentions(cx));
        let ui = self.clone();
        self.mention_list.on_click(move |cx, _| ui.accept_mention(cx));
        let ui = self.clone();
        self.composer.on_submit(move |cx, _| ui.send(cx));
        let ui = self.clone();
        self.composer_frame.on_click(move |cx, mouse| {
            if mouse.modifiers != Modifiers::NONE ||
                cx.selected_text().is_some() ||
                ui.model.borrow().dialog.is_some()
            {
                return;
            }
            ui.composer.focus();
            cx.prevent_default();
            cx.stop_propagation();
        });
        let ui = self.clone();
        self.search.on_change(move |cx, _| {
            ui.finder.borrow_mut().previewing = true;
            ui.cancel_read_observation(cx);
            ui.render_message_find(cx);
        });
        let ui = self.clone();
        self.modal_input.on_change(move |cx, _| {
            if ui.model.borrow().dialog == Some(Dialog::Palette) {
                ui.render_palette(cx);
            } else if ui.model.borrow().dialog == Some(Dialog::RoomPicker) {
                ui.render_room_picker(cx);
            } else if ui.model.borrow().dialog == Some(Dialog::Reaction) {
                ui.render_reactions();
            } else if ui.model.borrow().dialog == Some(Dialog::Help) {
                ui.render_help(cx);
            } else if ui.model.borrow().dialog == Some(Dialog::Upload) {
                ui.attachment_path_changed(cx);
            }
        });
        let ui = self.clone();
        self.modal_input.on_submit(move |cx, _| ui.submit_dialog(cx));
        let pointer = Rc::new(Cell::new(false));
        let dragged = Rc::new(Cell::new(false));
        let mouse_pointer = pointer.clone();
        let mouse_dragged = dragged.clone();
        self.modal_list.on_mouse(move |_, mouse| {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    mouse_pointer.set(true);
                    mouse_dragged.set(false);
                },
                MouseEventKind::Drag(MouseButton::Left) => mouse_dragged.set(true),
                MouseEventKind::Up(MouseButton::Left) => mouse_pointer.set(false),
                _ => {},
            }
        });
        let ui = self.clone();
        let keyboard_pointer = pointer.clone();
        self.modal_list.on_select(move |cx, _, _| {
            // Native Select activates the already-selected row on MouseDown; pointer activation
            // belongs to the completed click below, while Enter stays immediate and singular.
            if !keyboard_pointer.get() {
                ui.submit_dialog(cx);
            }
        });
        let ui = self.clone();
        self.modal_list.on_key(move |cx, key| {
            pointer.set(false);
            if ui.model.borrow().dialog == Some(Dialog::MessageActions) {
                let Some(operation) = ui.navigation_action(
                    cx,
                    key,
                    "message_actions.activate",
                    "message_actions",
                    keyboard_ui::navigation_defaults("message_actions.activate"),
                ) else {
                    return;
                };
                if operation == "control.activate" {
                    ui.submit_message_action(cx);
                }
                cx.prevent_default();
                cx.stop_propagation();
            }
        });
        let ui = self.clone();
        self.modal_list.on_click(move |cx, _| {
            if dragged.get() || cx.selected_text().is_some() {
                return;
            }
            if matches!(
                ui.model.borrow().dialog,
                Some(
                    Dialog::Palette |
                        Dialog::RoomPicker |
                        Dialog::Reaction |
                        Dialog::MessageActions |
                        Dialog::Gallery |
                        Dialog::Links
                )
            ) {
                ui.submit_dialog(cx);
            }
        });
        let ui = self.clone();
        self.modal_input.on_key(move |cx, key| {
            let operation = ui.navigation_action_with_argument(
                cx,
                key,
                "dialog.query.selection",
                "dialog.query",
                keyboard_ui::navigation_defaults("dialog.query.selection"),
            );
            match operation {
                Some(("selection.next", _)) if ui.model.borrow().dialog == Some(Dialog::Help) => {
                    ui.modal_body.focusable(true).focus();
                },
                Some(("selection.next", argument)) => {
                    super::keyboard_surfaces::perform_select_navigation(
                        &ui.modal_list,
                        SelectAction::MoveDown,
                        &argument,
                    );
                },
                Some(("selection.previous", argument)) => {
                    super::keyboard_surfaces::perform_select_navigation(
                        &ui.modal_list,
                        SelectAction::MoveUp,
                        &argument,
                    );
                },
                Some(_) => {},
                None => return,
            }
            cx.prevent_default();
            cx.stop_propagation();
        });
        let ui = self.clone();
        self.recovery_field.on_key(move |cx, key| {
            if let Some(operation) = ui.navigation_action(
                cx,
                key,
                "recovery.submit",
                "recovery",
                keyboard_ui::navigation_defaults("recovery.submit"),
            ) {
                if operation == "recovery.submit" {
                    ui.submit_recovery(cx);
                }
                cx.stop_propagation();
            }
        });
        let ui = self.clone();
        app.on_key_capture(move |cx, key| {
            if !dialog::is_attached(cx, &ui.header) {
                return;
            }
            let selected_shortcut = ui.foundation_shortcut(cx, key);
            let shortcut = match selected_shortcut {
                super::keyboard_surfaces::Selection::Action(action) => Some(action),
                super::keyboard_surfaces::Selection::NoMatch => None,
                other => {
                    if let super::keyboard_surfaces::Selection::Unavailable(reason) = other {
                        ui.set_status(reason);
                    }
                    cx.prevent_default();
                    cx.stop_propagation();
                    return;
                },
            };
            let dialog = ui.model.borrow().dialog;
            let route = match ui.foundation_route(cx, key) {
                super::keyboard_surfaces::Selection::Action(operation) => Some(operation),
                super::keyboard_surfaces::Selection::NoMatch => None,
                other => {
                    if let super::keyboard_surfaces::Selection::Unavailable(reason) = other {
                        ui.set_status(reason);
                    }
                    cx.prevent_default();
                    cx.stop_propagation();
                    return;
                },
            };
            if let Some(action) = shortcut
                .as_ref()
                .filter(|action| commands::shortcut_scope(action) == commands::Scope::Global)
            {
                ui.execute_action(cx, action.clone());
            } else if let Some(
                action @ (Action::PaneLeft | Action::PaneDown | Action::PaneUp | Action::PaneRight),
            ) = shortcut.as_ref()
            {
                ui.execute_action(cx, action.clone());
            } else if ui.handle_keyboard_key(cx, key) {
                // Explicit editing, pane direction and focused surface motions.
            } else if ui.handle_message_find_key(cx, key) {
                // Finder previews own selection and explicit navigation.
            } else if ui.handle_room_picker_key(cx, key) {
                // Space navigation restores the parent search and selection.
            } else if ui.handle_help_key(cx, key) {
                // Search is local to Help; Escape clears it before closing.
            } else if route == Some("help") {
                ui.execute_action(cx, Action::Help);
            } else if ui.handle_message_details_key(cx, key) {
                // The inspector and its narrow dialog own local shortcuts.
            } else if ui.handle_details_key(cx, key) {
                // The right panel owns scrolling and spatial focus while active.
            } else if ui.handle_read_by_panel_key(cx, key) {
                // Context-panel navigation stays local to its reader controls.
            } else if ui.handle_foundation_completion_key(cx, key) {
                // Completion bindings are selected from live composer facts.
            } else if dialog.is_none() && ui.handle_message_key(cx, key) {
                // Focused message cards own their local navigation and action keys.
            } else if ui.model.borrow().dialog.is_none() &&
                ui.room_filter.is_focused() &&
                route == Some("cancel")
            {
                // Leaving room search clears its filter, without cancelling a reply/edit draft.
                ui.room_filter.set_value("");
                ui.rooms.focus();
                ui.render_rooms(cx);
            } else if route == Some("cancel") {
                if ui.model.borrow().dialog.is_some() {
                    ui.close_dialog(cx);
                } else if ui.finder.borrow().shown {
                    ui.close_message_find(cx);
                } else {
                    ui.cancel_context();
                    ui.composer.focus();
                }
            } else if ui.model.borrow().dialog == Some(Dialog::Image) &&
                ui.viewer.borrow().as_ref().is_some_and(|viewer| viewer.key(cx, key))
            {
                // The image viewer consumes zoom and pan keys before chat shortcuts.
            } else if dialog == Some(Dialog::Audio) &&
                ui.audio_viewer.borrow().as_ref().is_some_and(|viewer| viewer.key(cx, key))
            {
                // Audio keys remain local and are consumed below.
            } else if dialog == Some(Dialog::Video) &&
                ui.video_viewer.borrow().as_ref().is_some_and(|viewer| viewer.key(cx, key))
            {
                // The video viewer owns playback keys before editor or chat shortcuts.
            } else if route == Some("browse") {
                ui.browse_attachment(cx);
            } else if ui.model.borrow().dialog.is_some() {
                if matches!(route, Some("focus.next" | "focus.previous")) {
                    let all_controls = ui.dialog_controls.borrow();
                    let controls: Vec<_> = all_controls
                        .iter()
                        .filter(|control| control.is_shown() && control.is_focusable())
                        .collect();
                    let index = cx
                        .focused()
                        .and_then(|focused| {
                            controls.iter().position(|control| control.id() == focused.id())
                        })
                        .unwrap_or(0);
                    if !controls.is_empty() {
                        let next = if route == Some("focus.previous") {
                            (index + controls.len() - 1) % controls.len()
                        } else {
                            (index + 1) % controls.len()
                        };
                        controls[next].focus();
                        if matches!(
                            dialog,
                            Some(Dialog::MessageDetails | Dialog::ReadBy | Dialog::ReactionInfo)
                        ) && dialog::is_attached(cx, controls[next]) &&
                            controls[next].id() != ui.modal_body.id() &&
                            std::iter::successors(controls[next].parent(), |parent| {
                                parent.parent()
                            })
                            .any(|parent| parent.id() == ui.modal_body.id())
                        {
                            ui.modal_body.scroll_into_view(controls[next]);
                        }
                    }
                    cx.stop_propagation();
                }
                return;
            } else if ui.rooms.is_focused() &&
                matches!(shortcut, Some(Action::PageUp | Action::PageDown))
            {
                // Let the native list page its own selection rather than scrolling the chat.
                return;
            } else if let Some(action) = shortcut {
                ui.execute_action(cx, action);
            } else if route == Some("focus.next") {
                cx.focus_next();
            } else if route == Some("focus.previous") {
                cx.focus_previous();
            } else {
                return;
            }
            cx.prevent_default();
            cx.stop_propagation();
        });
        let ui = self.clone();
        app.on_terminal_focus(move |cx, focused| {
            ui.model.borrow_mut().focused = focused;
            if focused && ui.model.borrow().appearance == Appearance::Auto {
                cx.refresh_palette();
            }
            ui.emit(cx, Intent::Focus(focused));
            ui.mark_read(cx);
        });
        self.bind_history_scroll(app);
        let ui = self.clone();
        self.timeline.on_resize(move |_, _| ui.refresh_latest_bar());
        let ui = self.clone();
        app.on_resize(move |cx, _, _| {
            ui.message_paging.set(false);
            ui.responsive(cx);
            let dialog = ui.model.borrow().dialog;
            match dialog {
                Some(Dialog::Palette) => ui.render_palette(cx),
                Some(Dialog::RoomPicker) => ui.render_room_picker(cx),
                _ => {},
            }
        });
        let ui = self.clone();
        app.on_theme_mode(move |cx, _| ui.retheme(cx));
        let ui = self.clone();
        app.on_color_scheme(move |cx| {
            cx.refresh_palette();
            ui.retheme(cx);
        });
        let ui = self.clone();
        app.on_palette(move |cx, _| {
            ui.retheme(cx);
        });
        self.bind_foundation_editors(app);
    }

    pub(super) fn save_drafts(&self) -> SavedDrafts {
        let m = self.model.borrow();
        let mut drafts: HashMap<_, _> = m
            .drafts
            .iter()
            .filter(|(_, draft)| !draft.is_empty())
            .map(|(view, draft)| (view.clone(), draft.clone()))
            .collect();
        if let Some(view) = &m.view &&
            !m.draft.is_empty()
        {
            drafts.insert(view.clone(), m.draft.clone());
        }
        SavedDrafts { drafts, view: m.view.clone() }
    }

    pub(super) fn restore_drafts(&self, app: &App, saved: SavedDrafts) {
        self.model.borrow_mut().drafts = saved.drafts;
        if let Some(view) = saved.view {
            self.select_view(app, view);
        }
    }

    fn open_accounts(&self, app: &App) {
        if self.model.borrow().logout_busy {
            self.set_status("Wait for logout to finish before switching accounts.");
            return;
        }
        if !self.model.borrow().pending.is_empty() {
            self.set_status("Wait for your message to queue before switching accounts.");
            return;
        }
        self.clear_audio_memory(app);
        let _ = app.proxy().send(Navigation::Accounts);
    }

    pub fn select_view(&self, app: &App, view: ViewKey) {
        if let Err(reason) = super::preference_profiles::remember_room(&view.room) {
            self.set_status(reason);
        }
        self.record_navigation_view(app, &view);
        if self.model.borrow().view.as_ref() != Some(&view) {
            self.reset_audio_viewer(app);
            let mut state = self.foundation.borrow_mut();
            state.session_epoch = state.session_epoch.wrapping_add(1);
            drop(state);
            super::keyboard_surfaces::cancel_all_pending();
            self.cancel_read_observation(app);
        }
        if self.model.borrow().view.as_ref() != Some(&view) {
            self.reset_history_scroll(app);
            self.reset_message_details();
            self.rich_messages.borrow_mut().grants.clear();
            app.clear_selection();
        }
        let close_image = {
            let m = self.model.borrow();
            matches!(
                m.dialog,
                Some(
                    Dialog::Image |
                        Dialog::Gallery |
                        Dialog::Links |
                        Dialog::Video |
                        Dialog::Audio |
                        Dialog::Reaction |
                        Dialog::ReactionInfo |
                        Dialog::ReadBy |
                        Dialog::MessageDetails |
                        Dialog::MessageActions
                )
            ) && m.view.as_ref() != Some(&view)
        };
        if close_image {
            self.close_dialog(app);
        }
        {
            let mut m = self.model.borrow_mut();
            if m.view.as_ref() == Some(&view) {
                return;
            }
            if let Some(old) = m.view.clone() {
                let draft = std::mem::take(&mut m.draft);
                if draft.is_empty() {
                    m.drafts.remove(&old);
                } else {
                    m.drafts.insert(old, draft);
                }
            }
            m.draft = m.drafts.remove(&view).unwrap_or_default();
            m.view = Some(view.clone());
            m.selected_message = None;
            m.snapshot.messages.clear();
            m.snapshot.content_warning = false;
            m.snapshot.read_target = None;
            m.compose_permission = ComposePermission::Allowed;
            m.trust_warnings.retain(|warning| warning.own);
            m.snapshot.view = Some(view.clone());
            m.snapshot.typing.clear();
            m.snapshot.history_is_historical = false;
            m.snapshot.history_has_newer = false;
            m.snapshot.can_load_more = false;
            m.snapshot.history = Default::default();
            if !self.demo {
                m.snapshot.member_suggestions.clear();
            }
        }
        self.composer.set_text(&self.model.borrow().draft.text);
        self.reset_message_find(app);
        self.render_context();
        self.set_status("Loading conversation…");
        self.timeline.scroll_to_bottom();
        self.render_header(app);
        self.render_safety(app);
        self.render_timeline(app);
        self.emit(app, Intent::View(view));
        if self.model.borrow().dialog.is_none() && !self.navigation_switching() {
            self.composer.focus();
        }
    }

    fn choose_room(&self, app: &App, index: usize) -> bool {
        let id = self.model.borrow().sidebar_rows.get(index).and_then(|row| {
            if let SidebarTarget::Room(id) = &row.target {
                Some(id.clone())
            } else {
                None
            }
        });
        if let Some(room) = id {
            self.select_view(app, ViewKey { room, thread: None });
            true
        } else {
            false
        }
    }

    fn focus_rooms(&self, app: &App) {
        {
            let mut m = self.model.borrow_mut();
            m.sidebar_open = true;
            m.compact_sidebar_focus = true;
        }
        self.responsive(app);
        self.render_rooms(app);
        self.rooms.focus();
    }

    fn adjacent_unread_room(&self, app: &App, direction: super::unread_rooms::Direction) {
        let next = {
            let m = self.model.borrow();
            super::unread_rooms::adjacent_unread(
                &m.snapshot.rooms,
                m.view.as_ref().map(|view| view.room.as_str()),
                direction,
            )
        };
        if let Some(room) = next {
            self.prepare_scope_for_room(app, &room);
            let path = sidebar::reveal_path(&self.model.borrow().snapshot.rooms, &room);
            if let Some(path) = &path {
                let mut m = self.model.borrow_mut();
                for ancestor in &path.ancestors {
                    m.collapsed.remove(ancestor);
                }
            }
            self.room_filter.set_value("");
            self.select_view(app, ViewKey { room: room.clone(), thread: None });
            self.render_rooms(app);
            if let Some(index) = self
                .model
                .borrow()
                .sidebar_rows
                .iter()
                .position(|row| matches!(&row.target, SidebarTarget::Room(id) if id == &room))
            {
                // Native Select scrolls its selected row into view without changing focus.
                self.rooms.select(index);
            }
            {
                let mut m = self.model.borrow_mut();
                m.sidebar_open = true;
                m.compact_sidebar_focus = true;
            }
            self.responsive(app);
        } else {
            self.set_status("No other unread rooms");
        }
    }

    fn activate_sidebar(&self, app: &App, index: usize) {
        let target = self.model.borrow().sidebar_rows.get(index).map(|row| row.target.clone());
        match target {
            Some(SidebarTarget::Room(room)) => {
                self.select_view(app, ViewKey { room, thread: None });
                self.composer.focus();
            },
            Some(SidebarTarget::Group(id) | SidebarTarget::Space(id)) => {
                let mut m = self.model.borrow_mut();
                if !m.collapsed.remove(&id) {
                    m.collapsed.insert(id);
                }
                drop(m);
                self.render_rooms(app);
            },
            None => {},
        }
    }

    fn disclose_sidebar(&self, app: &App, expand: bool) {
        let index = self.rooms.selected();
        let row = self.model.borrow().sidebar_rows.get(index).cloned();
        match row {
            Some(SidebarRow {
                target: SidebarTarget::Group(id) | SidebarTarget::Space(id),
                ..
            }) => {
                if expand {
                    self.model.borrow_mut().collapsed.remove(&id);
                } else {
                    self.model.borrow_mut().collapsed.insert(id);
                }
                self.render_rooms(app);
            },
            Some(row) if !expand => {
                let parent = self.model.borrow().sidebar_rows[..index]
                    .iter()
                    .rposition(|parent| parent.depth < row.depth);
                if let Some(parent) = parent {
                    self.rooms.select(parent);
                }
            },
            _ => {},
        }
    }

    fn toggle_favorite(&self, app: &App) {
        let room = {
            let m = self.model.borrow();
            m.view
                .as_ref()
                .and_then(|view| m.snapshot.rooms.iter().find(|room| room.id == view.room))
                .cloned()
        };
        if let Some(room) = room {
            self.emit(app, Intent::Favorite { room: room.id, favorite: !room.favorite });
        }
    }

    fn update_mentions(&self, _app: &App) {
        if !self.composer.is_focused() || self.model.borrow().dialog.is_some() {
            self.mention_list.visible(false);
            self.mention_hint(false);
            return;
        }
        let text = self.composer.text();
        let Ok(cursor) = self
            .composer
            .buffer()
            .cell_offset_to_byte_index(self.composer.cursor_offset())
        else {
            return;
        };
        let m = self.model.borrow();
        if m.mention_dismissed
            .as_ref()
            .is_some_and(|(old, position)| old == &text && *position == cursor)
        {
            self.mention_list.visible(false);
            self.mention_hint(false);
            return;
        }
        let mention_query = mentions::query(&text, cursor);
        let candidates = mention_query
            .as_ref()
            .map(|query| mentions::suggestions(query, &m.snapshot.member_suggestions))
            .unwrap_or_default();
        let emojis = if mention_query.is_none() {
            emoji_completion::query(&text, cursor)
                .map(|query| emoji_completion::suggestions(&query))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let previous = m
            .mention_candidates
            .get(self.mention_list.selected())
            .map(|member| member.user_id.clone());
        let previous_emoji = m
            .emoji_candidates
            .get(self.mention_list.selected())
            .map(|choice| choice.emoji.clone());
        drop(m);
        let selected = if emojis.is_empty() {
            previous
                .and_then(|id| candidates.iter().position(|member| member.user_id == id))
                .unwrap_or(0)
        } else {
            previous_emoji
                .and_then(|emoji| emojis.iter().position(|choice| choice.emoji == emoji))
                .unwrap_or(0)
        };
        let options: Vec<_> = if emojis.is_empty() {
            candidates
                .iter()
                .map(|member| format!("{}  {}", member.display_name, member.user_id))
                .collect()
        } else {
            emojis
                .iter()
                .map(|choice| format!("{}  {}  {}", choice.emoji, choice.shortcode, choice.label))
                .collect()
        };
        let count = options.len();
        self.mention_list
            .options(options)
            .select(selected)
            .height(count.min(6) as u16)
            .visible(count > 0);
        self.mention_hint(count > 0);
        let mut model = self.model.borrow_mut();
        model.mention_candidates = candidates;
        model.emoji_candidates = emojis;
    }

    fn mention_hint(&self, open: bool) {
        let compact = self.composer_frame.rect().width < 64.0;
        if let Some(problem) = self.compose_problem() {
            self.compose_hint.set_text(problem);
            return;
        }
        if !open {
            self.compose_hint.set_text("");
            return;
        }
        let accept = self.binding_hint("completion.accept").ok().flatten();
        let dismiss = self.binding_hint("completion.dismiss").ok().flatten();
        let mut hints = Vec::new();
        if !compact {
            hints.push("Choose a completion".into());
        }
        if let Some(key) = accept {
            hints.push(format!("{key} insert"));
        }
        if !compact && let Some(key) = dismiss {
            hints.push(format!("{key} close"));
        }
        self.compose_hint.set_text(hints.join(" · "));
    }

    fn dismiss_mentions(&self) {
        if let Ok(cursor) = self
            .composer
            .buffer()
            .cell_offset_to_byte_index(self.composer.cursor_offset())
        {
            self.model.borrow_mut().mention_dismissed = Some((self.composer.text(), cursor));
        }
        self.mention_list.visible(false);
        self.mention_hint(false);
    }

    fn accept_mention(&self, app: &App) {
        if !self.model.borrow().emoji_candidates.is_empty() {
            self.accept_emoji(app);
            return;
        }
        let member = self
            .model
            .borrow()
            .mention_candidates
            .get(self.mention_list.selected())
            .cloned();
        let Some(member) = member else {
            return;
        };
        let Ok(cursor) = self
            .composer
            .buffer()
            .cell_offset_to_byte_index(self.composer.cursor_offset())
        else {
            return;
        };
        let original = self.composer.text();
        let Some(query) = mentions::query(&original, cursor) else {
            return;
        };
        let Some(completion) = mentions::complete(&original, cursor, &member) else {
            return;
        };
        let (Ok(start), Ok(end)) = (
            self.composer.buffer().byte_index_to_cell_offset(query.start),
            self.composer.buffer().byte_index_to_cell_offset(query.end),
        ) else {
            return;
        };
        if self.composer.view().select_range(start, end, Default::default()).is_err() {
            return;
        }
        let replacement_end = completion.text.len() - original[query.end..].len();
        self.composer.insert(&completion.text[query.start..replacement_end]);
        if let Ok(offset) = self.composer.buffer().byte_index_to_cell_offset(completion.cursor) {
            self.composer.set_cursor_offset(offset);
        }
        self.model.borrow_mut().draft.text = completion.text;
        self.set_status(format!("Mention inserted: {}", completion.member.display_name));
        self.mention_list.visible(false);
        self.composer.focus();
        self.update_mentions(app);
    }

    fn adjacent_room(&self, app: &App, delta: isize) {
        let m = self.model.borrow();
        let current = m
            .view
            .as_ref()
            .and_then(|v| m.filtered_rooms.iter().position(|id| id == &v.room))
            .unwrap_or(0);
        let next = current
            .saturating_add_signed(delta)
            .min(m.filtered_rooms.len().saturating_sub(1));
        drop(m);
        let room = self.model.borrow().filtered_rooms.get(next).cloned();
        if let Some(room) = room {
            self.select_view(app, ViewKey { room, thread: None });
        }
    }

    pub fn receive(&self, app: &App, event: BackendEvent) {
        match event {
            BackendEvent::UploadPrepared { owner, result } => {
                self.attachment_prepared(app, owner, result)
            },
            BackendEvent::AvatarLoaded { uri, result } => self.receive_avatar(app, uri, result),
            BackendEvent::UploadLimit { owner, result } => {
                self.receive_upload_limit(app, owner, result)
            },
            BackendEvent::QueueActionFinished { view, transaction_id, action, result } => {
                self.receive_queue_action(app, view, transaction_id, action, result);
            },
            BackendEvent::Audio { target, audio, update } => {
                self.receive_audio(app, target, audio, update)
            },
            BackendEvent::AttachmentExported { target, attachment, open, result } => {
                if self.current_export(&target).as_ref() == Some(&attachment) {
                    self.set_status(&match result {
                        Ok(path) => {
                            format!("{} {}", if open { "Opened" } else { "Saved" }, path.display())
                        },
                        Err(error) => error,
                    });
                }
            },
            BackendEvent::VideoExternalOpened { target, owner, result } => {
                self.video_external_opened(app, &target, owner, result);
            },
            BackendEvent::VideoLoaded { target, video, result } => {
                self.receive_video(app, target, video, result);
            },
            BackendEvent::VideoPosterLoaded { target, video, result } => {
                self.receive_video_poster(app, target, video, result);
            },
            BackendEvent::ConnectionStatus(status) => {
                // Fatal expiration belongs to this connection, not to an individual room.
                // Late ordinary snapshots/watch teardown must not make it appear recovered.
                if self.model.borrow().connection_status != ConnectionStatus::SessionExpired {
                    self.model.borrow_mut().connection_status = status;
                }
                self.render_connection(app);
                self.render_safety(app);
                if self.model.borrow().connection_status == ConnectionStatus::SessionExpired {
                    self.stop_read_admission(app);
                }
                if self.model.borrow().dialog == Some(Dialog::Palette) {
                    self.render_palette(app);
                }
            },
            BackendEvent::RoomAccess { view, permission } => {
                if self.model.borrow().view.as_ref() == Some(&view) {
                    self.model.borrow_mut().compose_permission = permission;
                    self.render_safety(app);
                }
            },
            BackendEvent::TrustWarnings { view, warnings } => {
                if self.model.borrow().view == view {
                    self.model.borrow_mut().trust_warnings = warnings;
                    self.render_safety(app);
                    if self.model.borrow().dialog == Some(Dialog::Verification) {
                        self.render_verifications(app);
                    }
                }
            },
            BackendEvent::ReactionToggled { view, event, emoji, result } => {
                let pending = self.model.borrow_mut().pending_reactions.remove(&(
                    view.room.clone(),
                    event.clone(),
                    emoji.clone(),
                ));
                if !pending {
                    return;
                }
                match result {
                    Ok(own) => {
                        let mut m = self.model.borrow_mut();
                        let user = MemberItem {
                            user_id: m.user_id.clone(),
                            display_name: "You".into(),
                            avatar_url: None,
                        };
                        if m.view.as_ref().is_some_and(|current| current.room == view.room) &&
                            let Some(message) = m
                                .snapshot
                                .messages
                                .iter_mut()
                                .find(|message| message.id.as_deref() == Some(&event))
                        {
                            update_own_reaction(message, &user, &emoji, own);
                        }
                        drop(m);
                        self.set_status(if own {
                            "Reaction added"
                        } else {
                            "Reaction removed"
                        });
                    },
                    Err(error)
                        if error == super::command_queue::BUSY ||
                            error == super::command_queue::CLOSED =>
                    {
                        self.set_status(error);
                    },
                    Err(_) => {
                        self.set_status("Could not update reaction. Try again.");
                    },
                }
                if self
                    .model
                    .borrow()
                    .view
                    .as_ref()
                    .is_some_and(|current| current.room == view.room)
                {
                    self.render_timeline(app);
                    if self.model.borrow().dialog == Some(Dialog::ReactionInfo) ||
                        (self.model.borrow().read_by_in_panel &&
                            self.message_details.borrow().page ==
                                message_details_ui::Page::Reactions)
                    {
                        self.render_reaction_info(app);
                    }
                }
            },
            BackendEvent::FullImageLoaded { target, image, result } => {
                let matches = {
                    let m = self.model.borrow();
                    m.dialog == Some(Dialog::Image) &&
                        m.image_request.as_ref().is_some_and(|(active, descriptor)| {
                            active == &target && descriptor == &image
                        }) &&
                        m.view.as_ref().is_some_and(|view| view.room == target.room) &&
                        m.snapshot
                            .messages
                            .iter()
                            .find(|message| message.id.as_deref() == Some(&target.event))
                            .and_then(|message| message.original_image(target.item))
                            .is_some_and(|current| current == &image)
                };
                if !matches {
                    return;
                }
                if let Some(viewer) = self.viewer.borrow().as_ref() {
                    match result {
                        Ok(bytes) => {
                            if let Err(error) = viewer.set_image(
                                app,
                                bytes,
                                image.width.unwrap_or(0),
                                image.height.unwrap_or(0),
                            ) {
                                viewer.set_status(image_error(&error));
                            } else {
                                viewer.set_status("");
                            }
                        },
                        Err(error) => viewer.set_status(image_error(&error)),
                    }
                }
            },
            BackendEvent::ImageLoaded { target, image, result } => {
                let key = target.clone();
                let current =
                    self.previews.borrow().get(&key).is_some_and(|entry| entry.image == image);
                if !current {
                    return;
                }
                let state = match result {
                    Ok(bytes) => {
                        match media::preview(app, &bytes, 40, 10) {
                            Ok(view) => {
                                view.focusable(true).mouse_pointer(MousePointer::POINTER);
                                self.declare_keyboard_control(&view, "message.attachment");
                                let image_ui = self.clone();
                                let image_key = target.clone();
                                view.on_click(move |cx, _| {
                                    image_ui.open_target_image(cx, &image_key);
                                    cx.prevent_default();
                                    cx.stop_propagation();
                                });
                                let image_ui = self.clone();
                                let image_key = target.clone();
                                view.on_key(move |cx, key| {
                                    if let Some(operation) = image_ui.navigation_action(
                                        cx,
                                        key,
                                        "image.activate",
                                        "message.attachment",
                                        keyboard_ui::navigation_defaults("image.activate"),
                                    ) {
                                        if operation == "control.activate" {
                                            image_ui.open_target_image(cx, &image_key);
                                        }
                                        cx.prevent_default();
                                        cx.stop_propagation();
                                    }
                                });
                                PreviewState::Ready(view)
                            },
                            Err(error) => PreviewState::Failed(image_error(&error).into()),
                        }
                    },
                    Err(error) => PreviewState::Failed(image_error(&error).into()),
                };
                if let Some(entry) = self.previews.borrow_mut().get_mut(&key) {
                    entry.state = state;
                }
                if self
                    .model
                    .borrow()
                    .view
                    .as_ref()
                    .is_some_and(|view| view.room == target.room)
                {
                    self.render_timeline(app);
                }
            },
            BackendEvent::RecoveryStatus(status) => {
                self.model.borrow_mut().recovery_status = status;
                let dialog = self.model.borrow().dialog;
                if dialog == Some(Dialog::Recovery) {
                    self.render_recovery(app);
                }
                self.maybe_prompt_recovery(app);
            },
            BackendEvent::RecoveryStarted => {
                self.model.borrow_mut().recovery_busy = true;
                self.recovery_enabled.set(false);
                if self.model.borrow().dialog == Some(Dialog::Recovery) {
                    self.render_recovery(app);
                }
            },
            BackendEvent::RecoveryFinished(result) => {
                let should_close = {
                    let mut m = self.model.borrow_mut();
                    m.recovery_busy = false;
                    let owner = m.recovery_owner.take();
                    match &result { Ok(()) => { m.recovery_status = RecoveryStatus::Ready; m.recovery_feedback = None; },
                        Err(_) => m.recovery_feedback = Some("Could not restore encrypted history. Check your recovery key and try again.".into()) }
                    result.is_ok() &&
                        m.dialog == Some(Dialog::Recovery) &&
                        owner == Some(m.dialog_epoch)
                };
                self.recovery_enabled.set(true);
                self.recovery_field.update(|field| field.clear());
                self.set_status(if result.is_ok() {
                    "Encryption keys restored"
                } else {
                    "Could not restore encrypted history. You can try again from the command palette."
                });
                if should_close {
                    self.close_dialog(app);
                } else if self.model.borrow().dialog == Some(Dialog::Recovery) {
                    self.render_recovery(app);
                }
            },
            BackendEvent::LoggedOut => {
                self.clear_audio_memory(app);
                let _ = app.proxy().send(Navigation::LoggedOut);
            },
            BackendEvent::LogoutFailed => {
                {
                    let mut m = self.model.borrow_mut();
                    m.logout_busy = false;
                    m.logout_feedback = Some("Could not log out. Please try again.".into());
                }
                self.set_status("Could not log out. Please try again.");
                if self.model.borrow().dialog == Some(Dialog::Logout) {
                    self.render_logout(app);
                }
            },
            BackendEvent::ReplyResolved { view, source, request, context } => {
                self.reply_resolved(app, view, source, request, context);
            },
            BackendEvent::EventFocused { view, event, request, result } => {
                self.event_focused(app, view, event, request, result);
            },
            BackendEvent::HistoryPinsUpdated { view, request, messages } => {
                self.history_pins_updated(app, view, request, messages);
            },
            BackendEvent::HistoryEdgeAcknowledged {
                request,
                view,
                direction,
                boundary,
                generation,
            } => {
                self.acknowledge_history_edge(app, request, view, direction, boundary, generation);
            },
            BackendEvent::Snapshot(mut snapshot) => {
                self.prepare_history_read_handoff(app, &snapshot);
                self.bridge_history_snapshot(&mut snapshot);
                if self.stage_reference_snapshot(app, &snapshot) {
                    return;
                }
                self.reconcile_rich_messages(app, &snapshot);
                let first = self.model.borrow().view.is_none();
                let next = snapshot
                    .rooms
                    .iter()
                    .find(|r| r.kind != RoomKind::Space && r.kind != RoomKind::Invite)
                    .map(|r| r.id.clone());
                let matches = self.model.borrow().view == snapshot.view;
                if matches &&
                    !messages_equal(&self.model.borrow().snapshot.messages, &snapshot.messages)
                {
                    super::keyboard_surfaces::cancel_all_pending();
                }
                let (
                    old_messages,
                    old_members,
                    old_verifications,
                    was_historical,
                    had_newer,
                    old_content_warning,
                    could_load_more,
                ) = {
                    let m = self.model.borrow();
                    (
                        m.snapshot.messages.clone(),
                        m.snapshot.members.clone(),
                        m.snapshot.verifications.clone(),
                        m.snapshot.history_is_historical,
                        m.snapshot.history_has_newer,
                        m.snapshot.content_warning,
                        m.snapshot.can_load_more,
                    )
                };
                {
                    let mut m = self.model.borrow_mut();
                    m.snapshot.rooms = snapshot.rooms;
                    m.snapshot.verifications = snapshot.verifications;
                    if matches {
                        if !messages_equal(&m.snapshot.messages, &snapshot.messages) {
                            m.selected_message = None;
                        }
                        m.snapshot.messages = snapshot.messages;
                        m.snapshot.members = snapshot.members;
                        m.snapshot.typing = snapshot.typing;
                        m.snapshot.can_load_more = snapshot.can_load_more;
                        m.snapshot.history_is_historical = snapshot.history_is_historical;
                        m.snapshot.history_has_newer = snapshot.history_has_newer;
                        m.snapshot.history = snapshot.history;
                        m.snapshot.content_warning = snapshot.content_warning;
                        m.snapshot.read_target = snapshot.read_target;
                        m.snapshot.member_suggestions = snapshot.member_suggestions;
                    }
                }
                if matches {
                    self.observe_history_snapshot();
                    self.refresh_history_affordances(app);
                }
                self.refresh_composer_reply_context();
                self.reconcile_gallery_media(app);
                self.reconcile_inspector_message();
                self.render_rooms(app);
                self.render_header(app);
                self.update_mentions(app);
                if self.model.borrow().dialog == Some(Dialog::ReactionInfo) ||
                    (self.model.borrow().read_by_in_panel &&
                        self.message_details.borrow().page ==
                            message_details_ui::Page::Reactions)
                {
                    self.render_reaction_info(app);
                }
                if first {
                    if let Some(room) = next {
                        self.select_view(app, ViewKey { room, thread: None });
                    } else {
                        self.set_status("No rooms yet. Join a room to start a conversation.");
                    }
                } else if matches {
                    if was_historical &&
                        !self.model.borrow().snapshot.history_is_historical &&
                        self.history_scroll.borrow().explicit_latest
                    {
                        self.timeline.scroll_to_bottom();
                    }
                    let history_changed = {
                        let model = self.model.borrow();
                        was_historical != model.snapshot.history_is_historical ||
                            had_newer != model.snapshot.history_has_newer ||
                            could_load_more != model.snapshot.can_load_more
                    };
                    if history_changed ||
                        old_content_warning != self.model.borrow().snapshot.content_warning ||
                        !messages_equal(&old_messages, &self.model.borrow().snapshot.messages)
                    {
                        self.render_timeline(app);
                    }
                    self.typing.set_text(&self.model.borrow().snapshot.typing);
                    if old_members != self.model.borrow().snapshot.members {
                        self.render_details(app);
                    }
                    self.set_status(if self.demo {
                        "Messages stay on this device"
                    } else {
                        ""
                    });
                    self.mark_read(app);
                }
                self.refresh_message_details(app);
                if self.finder.borrow().shown {
                    self.render_message_find(app);
                }
                self.finish_reference_focus(app);
                self.restore_navigation_view(app);
                if self.model.borrow().dialog == Some(Dialog::Palette) {
                    self.render_palette(app);
                }
                if self.model.borrow().dialog == Some(Dialog::RoomPicker) {
                    self.render_room_picker(app);
                }
                if self.model.borrow().dialog == Some(Dialog::MessageActions) {
                    self.render_message_menu(app);
                }
                if old_verifications != self.model.borrow().snapshot.verifications &&
                    self.model.borrow().dialog == Some(Dialog::Verification)
                {
                    self.render_verifications(app);
                }
                self.refresh_latest_bar();
                if matches {
                    self.sync_history_pins(app);
                }
            },
            BackendEvent::ReadFinished { observation, outcome } => {
                self.read_finished(app, observation, outcome);
            },
            BackendEvent::Notice(notice) => {
                self.set_status(notice);
            },
            BackendEvent::DirectMessageOpened { request, result } => {
                self.direct_message_opened(app, request, result);
            },
            BackendEvent::Joined(room) => {
                self.close_dialog(app);
                self.select_view(app, ViewKey { room, thread: None });
            },
            BackendEvent::Sent { nonce, result } => {
                let pending = self.model.borrow_mut().pending.remove(&nonce);
                match result {
                    Ok(()) => {
                        self.set_status("Message queued");
                    },
                    Err(error) => {
                        if let Some((view, draft)) = pending {
                            let mut m = self.model.borrow_mut();
                            if m.view.as_ref() == Some(&view) && m.draft.text.is_empty() {
                                m.draft = draft;
                                self.composer.set_text(&m.draft.text);
                            } else if m.view.as_ref() == Some(&view) {
                                m.draft.text.push_str("\n\n");
                                m.draft.text.push_str(&draft.text);
                                self.composer.set_text(&m.draft.text);
                            } else {
                                m.drafts
                                    .entry(view)
                                    .and_modify(|existing| {
                                        if existing.text.is_empty() {
                                            *existing = draft.clone();
                                        } else {
                                            existing.text.push_str("\n\n");
                                            existing.text.push_str(&draft.text);
                                        }
                                    })
                                    .or_insert(draft);
                            }
                        }
                        self.render_context();
                        self.set_status(format!("Could not send: {error}. Your draft was kept."));
                    },
                }
            },
        }
    }

    fn render_rooms(&self, app: &App) {
        self.refresh_space_navigation(app);
        let query = self.room_filter.value().to_lowercase();
        let m = self.model.borrow();
        let scope = self.current_navigation_scope();
        let recent = self.recent_room_ids();
        let rows = sidebar::scoped_rows(&m.snapshot.rooms, &m.collapsed, &query, &scope, &recent);
        self.scope_empty.visible(rows.is_empty()).set_text(if !query.is_empty() {
            "No rooms match in this scope."
        } else {
            match scope {
                sidebar::Scope::Home => "No rooms in Home yet.",
                sidebar::Scope::Direct => "No direct messages yet.",
                sidebar::Scope::Space(_) => "No rooms in this Space.",
            }
        });
        let previous_index = self.rooms.selected();
        let previous = m.sidebar_rows.get(previous_index).map(|row| row.target.clone());
        let previous_path = sidebar::row_path(&m.sidebar_rows, previous_index);
        let preserve_previous = self.rooms.is_focused() ||
            matches!(previous.as_ref(), Some(SidebarTarget::Group(_) | SidebarTarget::Space(_))) ||
            matches!(previous.as_ref(), Some(SidebarTarget::Room(id))
                if m.view.as_ref().is_some_and(|view| &view.room == id));
        let selected = previous_path
            .as_ref()
            .filter(|_| preserve_previous)
            .and_then(|path| sidebar::reveal_index(&rows, path))
            .or_else(|| {
                previous.as_ref().filter(|_| preserve_previous).and_then(|target| {
                    rows.iter()
                        .enumerate()
                        .filter(|(_, row)| &row.target == target)
                        .min_by_key(|(index, _)| index.abs_diff(previous_index))
                        .map(|(index, _)| index)
                })
            })
            .or_else(|| {
                if preserve_previous && previous.is_some() {
                    // A removed/filtered row stays near its old position instead of
                    // jumping to the current conversation or another Space.
                    return (!rows.is_empty()).then(|| previous_index.min(rows.len() - 1));
                }
                let current = m.view.as_ref().map(|view| view.room.as_str()).or_else(|| {
                    m.snapshot
                        .rooms
                        .iter()
                        .find(|room| !matches!(room.kind, RoomKind::Space | RoomKind::Invite))
                        .map(|room| room.id.as_str())
                });
                current.and_then(|id| {
                    rows.iter().position(
                        |row| matches!(&row.target, SidebarTarget::Room(room) if room == id),
                    )
                })
            });
        let mut seen = HashSet::new();
        let ids = rows
            .iter()
            .filter_map(|row| {
                match &row.target {
                    SidebarTarget::Room(id) if seen.insert(id.clone()) => Some(id.clone()),
                    _ => None,
                }
            })
            .collect();
        let options: Vec<_> = rows
            .iter()
            .zip(sidebar::row_paths(&rows))
            .map(|(row, path)| {
                let unread = match &row.target {
                    SidebarTarget::Room(id) => {
                        m.snapshot
                            .rooms
                            .iter()
                            .find(|room| &room.id == id)
                            .filter(|room| room.unread > 0)
                            .map(|room| format!("  {}", room.unread))
                            .unwrap_or_default()
                    },
                    _ => String::new(),
                };
                let space = match &row.target {
                    SidebarTarget::Space(id) => {
                        m.snapshot.rooms.iter().find(|room| &room.id == id).map(|room| {
                            SpaceOption {
                                name: room.name.clone(),
                                id: id.clone(),
                                avatar_url: room.avatar_url.clone(),
                            }
                        })
                    },
                    _ => None,
                };
                let space_child = matches!(row.target, SidebarTarget::Room(_)) &&
                    path.path.iter().any(|target| matches!(target, SidebarTarget::Space(_)));
                SidebarOption {
                    key: format!("{path:?}"),
                    label: format!("{}{unread}", row.label),
                    depth: row.depth,
                    space_child,
                    space,
                }
            })
            .collect();
        drop(m);
        {
            let mut m = self.model.borrow_mut();
            m.filtered_rooms = ids;
            m.sidebar_rows = rows;
        }
        // OpenTUI's programmatic options/select methods do not fire change callbacks.
        self.rooms.options(app, options);
        if let Some(index) = selected {
            self.rooms.select(index);
        }
    }

    fn render_header(&self, _app: &App) {
        let m = self.model.borrow();
        let room = m
            .view
            .as_ref()
            .and_then(|v| m.snapshot.rooms.iter().find(|r| r.id == v.room));
        if let Some(room) = room {
            self.favorite_button
                .visible(room.kind != RoomKind::Invite)
                .set_text(if room.favorite { " ★ " } else { " ☆ " });
            let thread = m.view.as_ref().is_some_and(|v| v.thread.is_some());
            self.heading.set_text(format!(
                "{}{}",
                room.name,
                if thread { " / Thread" } else { "" }
            ));
            self.topic.set_text(&room.topic).visible(!room.topic.trim().is_empty());
            self.typing.visible(!m.snapshot.typing.trim().is_empty());
        }
        drop(m);
        self.render_context();
    }

    fn refresh_composer_reply_context(&self) {
        let mut model = self.model.borrow_mut();
        let context = model
            .draft
            .reply
            .as_ref()
            .and_then(|event| {
                model
                    .snapshot
                    .messages
                    .iter()
                    .find(|message| message.id.as_ref() == Some(event))
            })
            .map(composer_reply_context);
        if let Some(context) = context {
            model.draft.context = context;
        }
    }

    fn render_context(&self) {
        let m = self.model.borrow();
        self.context
            .set_text(&m.draft.context)
            .visible(!m.draft.context.is_empty());
        let invited = m.view.as_ref().is_some_and(|view| {
            m.snapshot
                .rooms
                .iter()
                .any(|room| room.id == view.room && room.kind == RoomKind::Invite)
        });
        self.composer_title
            .set_text(if m.connection_status == ConnectionStatus::SessionExpired {
                "Message · sign in to send"
            } else if m.compose_permission.reason().is_some() {
                "Message · read only"
            } else if invited {
                "Message · accept invitation to write"
            } else if m.draft.edit.is_some() {
                "Message · editing · Esc cancels"
            } else if m.draft.reply.is_some() {
                "Message · reply"
            } else {
                "Message"
            });
        self.composer_frame.title(format!(" {} ", self.composer_title.text()));
        self.composer.max_height(
            self.composer_rows
                .get()
                .saturating_sub(u16::from(!m.draft.context.is_empty()))
                .max(1),
        );
    }

    fn render_timeline(&self, app: &App) {
        let history_anchors = self.history_viewport_anchors();
        if !history_anchors.is_empty() {
            self.message_paging.set(true);
        }
        self.history_scroll.borrow_mut().armed = None;
        let marker_target = self.focused_read_marker(app);
        self.reconcile_video_viewer(app);
        self.reconcile_audio_viewer(app);
        let keyboard_target = self.focused_message_target(app);
        if let Some(target) = &keyboard_target {
            let selected = self
                .resolve_message_target(target)
                .filter(|(_, message)| message_interaction::navigable(message))
                .map(|(index, _)| index);
            self.model.borrow_mut().selected_message = selected;
        }
        let theme = app.theme();
        let m = self.model.borrow();
        let messages = m.snapshot.messages.clone();
        let selected = m.selected_message;
        let view = m.view.clone();
        let more = m.snapshot.can_load_more;
        let historical = m.snapshot.history_is_historical;
        let room = m
            .view
            .as_ref()
            .and_then(|v| m.snapshot.rooms.iter().find(|r| r.id == v.room))
            .cloned();
        drop(m);
        self.message_actions.detach();
        self.message_cards.borrow_mut().clear();
        self.timeline.clear().content_gap(0);
        self.inline_images.borrow_mut().clear();
        self.begin_avatar_render(app, &messages);
        self.clear_inline_videos();
        self.prune_inline_audio(app);
        if !self.message_details.borrow().history.is_empty() {
            let ui = self.clone();
            self.timeline
                .add(&button(app, "Back to reply · b", move |cx| ui.back_to_reference(cx)));
        }
        if let Some(view) = view.clone().filter(|v| v.thread.is_some()) {
            let ui = self.clone();
            self.timeline.add(&button(app, "← Back to conversation", move |cx| {
                ui.select_view(cx, ViewKey { room: view.room.clone(), thread: None })
            }));
        }
        if let Some(room) = room.filter(|r| r.kind == RoomKind::Invite) {
            self.timeline
                .add(&Text::new(app, "You have been invited to this room.").fg(theme.muted));
            let ui = self.clone();
            self.timeline.add(&button(app, "Accept invitation", move |cx| {
                ui.emit(cx, Intent::AcceptInvite(room.id.clone()))
            }));
        }
        self.refresh_history_affordances(app);
        if more {
            self.timeline.add(&self.history_older);
        }
        if self.model.borrow().snapshot.content_warning {
            self.timeline.add(
                &Text::new(app, "Some messages could not be read.")
                    .fg(theme.muted)
                    .wrap(WrapMode::Word)
                    .padding_x(1)
                    .shrink(0.0),
            );
        }
        let automatic_images: HashSet<_> = messages
            .iter()
            .rev()
            .flat_map(|message| {
                let room = view.as_ref().map(|view| view.room.clone()).unwrap_or_default();
                let Some(event) = &message.id else {
                    return Vec::new();
                };
                let mut targets = Vec::new();
                if message.image.is_some() ||
                    message.video.as_ref().is_some_and(|video| video.thumbnail.is_some())
                {
                    targets.push(ImageTarget::new(room.clone(), event.clone()));
                }
                targets.extend(
                    message.gallery.iter().take(4).filter(|item| item.image.is_some()).map(
                        |item| {
                            ImageTarget {
                                room: room.clone(),
                                event: event.clone(),
                                item: Some(item.index),
                            }
                        },
                    ),
                );
                targets
            })
            .take(12)
            .collect();
        let mut shown = 0;
        let poster_probes: HashSet<_> = messages
            .iter()
            .rev()
            .filter(|message| message.video.as_ref().is_some_and(|video| video.thumbnail.is_none()))
            .filter_map(|message| message.id.clone())
            .take(12)
            .collect();
        let automatic_videos: HashSet<_> = messages
            .iter()
            .rev()
            .filter(|message| message.video.as_ref().is_some_and(video_ui::automatic_poster))
            .filter_map(|message| message.id.clone())
            .take(2)
            .collect();
        let mut previous_visible = None;
        for (index, message) in messages.iter().enumerate() {
            let presentation = super::message_presentation::present(
                index,
                message,
                previous_visible.map(|previous| (previous, &messages[previous])),
            );
            previous_visible = Some(index);
            if let Some(date) = &presentation.date {
                self.timeline.add(
                    &Text::new(app, date.clone())
                        .fg(theme.muted)
                        .padding_x(2)
                        .padding_edge(Edge::Top, u16::from(shown > 0)),
                );
            }
            shown += 1;
            let card = View::new(app)
                .padding_x(1)
                .padding_edge(Edge::Top, u16::from(!presentation.grouped))
                .shrink(0.0)
                .focusable(true)
                .border_sides(Sides::LEFT)
                .border_color(if selected == Some(index) {
                    theme.accent
                } else {
                    Color::TRANSPARENT
                });
            let hovered_card = card.downgrade_typed();
            let ui = self.clone();
            card.on_hover(move |cx, hovered| {
                let Some(hovered_card) = hovered_card.upgrade() else {
                    return;
                };
                hovered_card.border_color(if ui.model.borrow().selected_message == Some(index) {
                    cx.theme().accent
                } else if hovered_card.is_focused() {
                    cx.theme().focus
                } else if hovered {
                    cx.theme().border
                } else {
                    Color::TRANSPARENT
                });
            });
            let focused_card = card.downgrade_typed();
            let ui = self.clone();
            card.on_focus(move |cx, focused| {
                let Some(focused_card) = focused_card.upgrade() else {
                    return;
                };
                focused_card.border_color(if ui.model.borrow().selected_message == Some(index) {
                    cx.theme().accent
                } else if focused {
                    cx.theme().focus
                } else {
                    Color::TRANSPARENT
                });
            });
            if !presentation.grouped {
                let mut sender = vec![Span::styled(
                    presentation.sender,
                    Style::new().fg(theme.foreground).bold(),
                )];
                if let Some(own) = presentation.own_label {
                    sender.push(Span::styled(format!(" · {own}"), Style::new().fg(theme.muted)));
                }
                card.add(
                    &View::new(app)
                        .row()
                        .gap(2)
                        .child(&Text::new(app, sender).grow(1.0).min_width(0))
                        .child(
                            &Text::new(app, presentation.time.clone()).fg(theme.muted).shrink(0.0),
                        ),
                );
            }
            self.add_reply_quote(app, &card, view.as_ref(), message);
            if let Some(label) = super::message_presentation::content_label(message) {
                card.add(&Text::new(app, label).fg(theme.muted).wrap(WrapMode::Word).shrink(0.0));
            }
            if super::message_presentation::body_text(message, false).is_some() {
                let body = Text::new(app, self.message_spans(message, theme))
                    .fg(theme.foreground)
                    .selectable(true)
                    .wrap(WrapMode::Word);
                if presentation.grouped {
                    card.add(
                        &View::new(app)
                            .row()
                            .gap(2)
                            .align_items(Align::Start)
                            .child(&body.grow(1.0).min_width(0))
                            .child(&Text::new(app, presentation.time).fg(theme.muted).shrink(0.0)),
                    );
                } else {
                    card.add(&body);
                }
            }
            self.add_spoiler_control(app, &card, view.as_ref(), message);
            if let (Some(view), Some(event), Some(image)) = (&view, &message.id, &message.image) {
                self.render_image(
                    app,
                    &card,
                    &view.room,
                    event,
                    image,
                    automatic_images.contains(&ImageTarget::new(view.room.clone(), event.clone())),
                );
            }
            if let (Some(view), Some(event)) = (&view, &message.id) {
                for item in message.gallery.iter().take(4) {
                    card.add(&Text::new(app, &item.label).fg(theme.muted).wrap(WrapMode::Word));
                    if let Some(audio) = &item.audio {
                        self.render_inline_audio(
                            app,
                            &card,
                            &crate::backend::audio::Target {
                                view: view.clone(),
                                event: event.clone(),
                                item: Some(item.index),
                                owner: 0,
                            },
                            audio,
                        );
                    }
                    if let Some(image) = &item.image {
                        let target = ImageTarget {
                            room: view.room.clone(),
                            event: event.clone(),
                            item: Some(item.index),
                        };
                        self.render_target_image(
                            app,
                            &card,
                            &target,
                            image,
                            automatic_images.contains(&target),
                        );
                    }
                }
                if message.gallery.len() > 4 {
                    let ui = self.clone();
                    let (room, event) = (view.room.clone(), event.clone());
                    let count = message.gallery.iter().filter(|item| item.image.is_some()).count();
                    if count > 0 {
                        card.add(&button(app, &format!("View all {count} images"), move |cx| {
                            ui.open_message_image(cx, &room, &event)
                        }));
                    } else {
                        if let Some(target) = message_interaction::Target::new(view, message) {
                            card.add(&components::action_text(
                                app,
                                &format!("Inspect all {} attachments", message.gallery.len()),
                                ActionRole::Secondary,
                                move |cx| {
                                    ui.inspect_message(cx, target.clone());
                                },
                            ));
                        }
                    }
                }
            }
            if let Some(error) = message.send_queue.as_ref().and_then(|queue| queue.error.as_ref())
            {
                card.add(&Text::new(app, error).fg(theme.error).wrap(WrapMode::Word).shrink(0.0));
            } else if let Some(progress) = super::message_presentation::upload_detail(message) {
                card.add(
                    &Text::new(app, progress).fg(theme.muted).wrap(WrapMode::Word).shrink(0.0),
                );
            }
            if let (Some(view), Some(event), Some(video)) = (&view, &message.id, &message.video) {
                self.render_video(
                    app,
                    &card,
                    &view.room,
                    event,
                    video,
                    automatic_videos.contains(event),
                    automatic_images.contains(&ImageTarget::new(view.room.clone(), event.clone())),
                    poster_probes.contains(event),
                );
            }
            self.render_audio(app, &card, message);
            self.render_location(app, &card, message);
            if !message.reactions.is_empty() ||
                !message.reaction_details.is_empty() ||
                message.replies > 0
            {
                let row = View::new(app).row().flex_wrap(Wrap::Wrap).gap(1);
                if let (Some(view), Some(event)) = (&view, &message.id) {
                    for reaction in reaction_items(message) {
                        row.add(&self.reaction_chip(app, view, event, &reaction));
                    }
                }
                if message.replies > 0 {
                    row.add(
                        &Text::new(app, format!("↳ {} loaded replies", message.replies))
                            .fg(theme.accent),
                    );
                }
                card.add(&row);
            }
            self.bind_message_card(app, &card, view.as_ref(), message);
            if let Some(view) = &view {
                self.add_read_markers(app, &card, view, message);
            }
            if selected == Some(index) {
                card.add(&self.message_actions);
            }
            self.timeline.add(&card);
        }
        if historical {
            self.timeline.add(&self.history_newer);
        }
        if shown == 0 && !self.model.borrow().snapshot.content_warning {
            self.timeline.add(
                &Text::new(
                    app,
                    "The start of something.\n\nSend a message to begin the conversation.",
                )
                .fg(theme.muted)
                .padding(2),
            );
        }
        self.render_message_actions(app);
        let retained_keyboard = keyboard_target.as_ref().and_then(|target| {
            self.message_cards
                .borrow()
                .get(target)
                .and_then(WeakWidget::upgrade)
                .map(|card| (target, card))
        });
        if let Some((target, card)) = retained_keyboard {
            self.select_message_target(app, target, Some(card.clone()), false);
            if !history_anchors.is_empty() {
                self.message_paging.set(true);
            }
            card.focus();
        } else if keyboard_target.is_some() {
            self.model.borrow_mut().selected_message = None;
            self.render_message_actions(app);
            self.composer.focus();
        }
        if self.model.borrow().dialog == Some(Dialog::ReadBy) ||
            self.model.borrow().read_by_in_panel
        {
            self.render_read_by(app);
        }
        if let Some(target) = marker_target {
            self.restore_read_marker(app, &target);
        }
        self.install_history_anchor_restore(app, history_anchors);
        if !self.model.borrow().snapshot.history.loading &&
            !self.model.borrow().snapshot.history_is_historical
        {
            self.history_scroll.borrow_mut().explicit_latest = false;
        }
        self.history_scroll.borrow_mut().preserve_render = false;
    }

    fn refresh_latest_bar(&self) {
        let model = self.model.borrow();
        let viewport = self.timeline.wrapper_view().rect();
        let content = self.timeline.content_view().rect();
        let distance = (f64::from(content.height) - f64::from(viewport.height)).max(0.0) -
            self.timeline.scroll_position().1;
        let shown =
            model.view.is_some() && (model.snapshot.history_is_historical || distance > 1.0);
        let unread = model
            .view
            .as_ref()
            .filter(|view| view.thread.is_none())
            .and_then(|view| model.snapshot.rooms.iter().find(|room| room.id == view.room))
            .map_or(0, |room| room.unread);
        self.latest_button.set_text(if unread > 0 {
            format!("↓ Jump to latest · {unread} unread")
        } else {
            "↓ Jump to latest".into()
        });
        self.latest_bar.visible(shown);
    }

    fn jump_to_latest(&self, app: &App) {
        // An explicit destination supersedes an older automatic edge request.
        self.reset_history_scroll(app);
        self.history_scroll.borrow_mut().explicit_latest = true;
        let view = self.model.borrow().view.clone();
        if let Some(view) = view {
            if !self.model.borrow().snapshot.history_is_historical {
                self.timeline.scroll_to_bottom();
            }
            self.emit(app, Intent::Latest(view));
        }
    }

    fn can_react_to(&self, view: &ViewKey, event: &str) -> bool {
        let model = self.model.borrow();
        model.view.as_ref() == Some(view) &&
            model
                .snapshot
                .messages
                .iter()
                .find(|message| message.id.as_deref() == Some(event))
                .is_some_and(|message| {
                    message_interaction::actions(message)
                        .contains(&message_interaction::Action::React)
                })
    }

    fn toggle_reaction(&self, app: &App, view: &ViewKey, event: &str, emoji: &str) {
        let valid = self.can_react_to(view, event);
        if !valid ||
            !self.model.borrow_mut().pending_reactions.insert((
                view.room.clone(),
                event.into(),
                emoji.into(),
            ))
        {
            return;
        }
        self.emit(app, Intent::ToggleReaction {
            view: view.clone(),
            event: event.into(),
            emoji: emoji.into(),
        });
        self.render_timeline(app);
    }

    fn reaction_chip(
        &self,
        app: &App,
        view: &ViewKey,
        event: &str,
        reaction: &ReactionItem,
    ) -> Text {
        let can_react = self.can_react_to(view, event);
        let pending = self.model.borrow().pending_reactions.contains(&(
            view.room.clone(),
            event.into(),
            reaction.emoji.clone(),
        ));
        let label = format!(
            "{} {}{}{}",
            reaction_label(&reaction.emoji),
            reaction.count,
            if reaction.own { " ✓" } else { "" },
            if pending { " …" } else { "" }
        );
        let text = Text::new(app, format!(" {label} "))
            .fg(if reaction.own {
                app.theme().highlight_fg
            } else {
                app.theme().accent
            })
            .bg(if reaction.own {
                app.theme().highlight_bg
            } else {
                app.theme().surface
            })
            .height(1)
            .shrink(0.0)
            .selectable(false)
            .focusable(true)
            .mouse_pointer(MousePointer::POINTER);
        let focused_text = text.downgrade_typed();
        let own = reaction.own;
        text.on_focus(move |cx, focused| {
            let Some(focused_text) = focused_text.upgrade() else {
                return;
            };
            focused_text
                .set_text(if focused {
                    format!("› {label}")
                } else {
                    format!(" {label} ")
                })
                .fg(if own {
                    cx.theme().highlight_fg
                } else if focused {
                    cx.theme().foreground
                } else {
                    cx.theme().accent
                });
        });
        let (room_view, event_id, emoji) = (view.clone(), event.to_owned(), reaction.emoji.clone());
        let ui = self.clone();
        text.on_click(move |cx, _| {
            if ui.can_react_to(&room_view, &event_id) {
                ui.toggle_reaction(cx, &room_view, &event_id, &emoji);
            } else {
                ui.open_reaction_info(cx, &room_view, &event_id, Some(emoji.clone()));
            }
            cx.prevent_default();
            cx.stop_propagation();
        });
        let (room_view, event_id, emoji) = (view.clone(), event.to_owned(), reaction.emoji.clone());
        let ui = self.clone();
        self.declare_keyboard_control(&text, "message.reaction");
        text.on_key(move |cx, key| {
            let operation = ui.navigation_action(
                cx,
                key,
                "reaction.activate",
                "message.reaction",
                keyboard_ui::navigation_defaults("reaction.activate"),
            );
            if operation == Some("message.reactions.show") {
                ui.open_reaction_info(cx, &room_view, &event_id, Some(emoji.clone()));
            } else if operation == Some("reaction.toggle") {
                if ui.can_react_to(&room_view, &event_id) {
                    ui.toggle_reaction(cx, &room_view, &event_id, &emoji);
                } else {
                    ui.open_reaction_info(cx, &room_view, &event_id, Some(emoji.clone()));
                }
            } else if operation.is_none() {
                return;
            }
            cx.prevent_default();
            cx.stop_propagation();
        });
        let (room_view, event_id, emoji) = (view.clone(), event.to_owned(), reaction.emoji.clone());
        let ui = self.clone();
        text.on_mouse(move |cx, mouse| {
            if mouse.kind == MouseEventKind::Down(MouseButton::Right) {
                ui.open_reaction_info(cx, &room_view, &event_id, Some(emoji.clone()));
                cx.prevent_default();
                cx.stop_propagation();
            }
        });
        let names = reaction
            .users
            .iter()
            .map(|user| user.display_name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let hint = if can_react {
            format!(
                "{}: {} · Click to {}",
                reaction_label(&reaction.emoji),
                if names.is_empty() {
                    "Participants not loaded"
                } else {
                    &names
                },
                if reaction.own { "remove" } else { "add" }
            )
        } else {
            format!(
                "{}: {} · Read only · Click for reactions",
                reaction_label(&reaction.emoji),
                if names.is_empty() {
                    "Participants not loaded"
                } else {
                    &names
                }
            )
        };
        let ui = self.clone();
        text.on_hover(move |_, hovered| {
            if hovered {
                ui.set_status(&hint);
            }
        });
        text
    }

    fn request_target_image(
        &self,
        app: &App,
        target: &ImageTarget,
        image: &media::ImageAttachment,
    ) {
        let key = target.clone();
        self.preview_order.borrow_mut().retain(|existing| existing != &key);
        self.preview_order.borrow_mut().push_back(key.clone());
        self.previews
            .borrow_mut()
            .insert(key, PreviewEntry { image: image.clone(), state: PreviewState::Loading });
        while self.preview_order.borrow().len() > media::MAX_CACHE_ITEMS {
            let oldest = self.preview_order.borrow_mut().pop_front();
            if let Some(oldest) = oldest {
                self.previews.borrow_mut().remove(&oldest);
            }
        }
        self.emit(app, Intent::LoadImage { target: target.clone(), image: image.clone() });
    }

    fn render_image(
        &self,
        app: &App,
        card: &View,
        room: &str,
        event: &str,
        image: &media::ImageAttachment,
        automatic: bool,
    ) {
        self.render_target_image(app, card, &ImageTarget::new(room, event), image, automatic);
    }

    fn render_target_image(
        &self,
        app: &App,
        card: &View,
        target: &ImageTarget,
        image: &media::ImageAttachment,
        automatic: bool,
    ) {
        let key = target.clone();
        let existing = self
            .previews
            .borrow()
            .get(&key)
            .filter(|entry| entry.image == *image)
            .map(|entry| entry.state.clone());
        match existing {
            Some(PreviewState::Ready(widget)) => {
                let (width, height) =
                    media::dimensions(image, app.size().0.saturating_sub(35).clamp(8, 48), 12);
                widget.width(width).height(height).opacity(self.inline_image_opacity());
                card.add(&widget);
                self.inline_images.borrow_mut().push(widget);
            },
            Some(PreviewState::Loading) => {
                card.add(&Text::new(app, "Loading image…").fg(app.theme().muted));
            },
            Some(PreviewState::Failed(error)) => {
                card.add(
                    &Text::new(app, format!("Image preview unavailable · {error}"))
                        .fg(app.theme().muted),
                );
                let ui = self.clone();
                let (target, image) = (target.clone(), image.clone());
                card.add(&button(app, "Retry image", move |cx| {
                    ui.request_target_image(cx, &target, &image);
                    ui.render_timeline(cx);
                }));
            },
            None if automatic => {
                self.request_target_image(app, target, image);
                card.add(&Text::new(app, "Loading image…").fg(app.theme().muted));
            },
            None => {
                let ui = self.clone();
                let (target, image) = (target.clone(), image.clone());
                card.add(&button(app, "Load image", move |cx| {
                    ui.request_target_image(cx, &target, &image);
                    ui.render_timeline(cx);
                }));
            },
        }
    }

    fn bind_message_card(
        &self,
        _app: &App,
        card: &View,
        view: Option<&ViewKey>,
        message: &MessageItem,
    ) {
        let Some(target) = view.and_then(|view| message_interaction::Target::new(view, message))
        else {
            return;
        };
        self.message_cards.borrow_mut().insert(target.clone(), card.downgrade());
        let ui = self.clone();
        let clicked = target.clone();
        let clicked_card = card.downgrade();
        card.on_click(move |cx, mouse| {
            // MouseUp still has native selected_text; plain presses also set is_selecting, so that
            // flag alone would wrongly suppress an ordinary click on selectable message text.
            if mouse.modifiers != Modifiers::NONE || cx.selected_text().is_some() {
                return;
            }
            ui.select_message_target(cx, &clicked, clicked_card.upgrade(), false);
        });
        let ui = self.clone();
        let right_clicked = target.clone();
        let right_card = card.downgrade();
        card.on_mouse(move |cx, mouse| {
            if mouse.kind != MouseEventKind::Down(MouseButton::Right) ||
                mouse.modifiers != Modifiers::NONE ||
                cx.selected_text().is_some()
            {
                return;
            }
            if ui.select_message_target(cx, &right_clicked, right_card.upgrade(), false) {
                ui.open_message_actions(cx, right_clicked.clone());
                cx.prevent_default();
                cx.stop_propagation();
            }
        });
        let ui = self.clone();
        card.on_key(move |cx, key| {
            if ui.handle_message_key(cx, key) {
                cx.prevent_default();
                cx.stop_propagation();
            }
        });
        let ui = self.clone();
        let focused_target = target.clone();
        let focus_card = card.downgrade();
        card.on_focus(move |cx, focused| {
            if !focused ||
                cx.is_selecting() ||
                cx.selected_text().is_some() ||
                ui.model.borrow().dialog.is_some()
            {
                return;
            }
            // Focus notifications are deferred. A palette can restore an invoker and then
            // focus another card in one turn; an obsolete gain must not reselect its card.
            if let Some(card) = focus_card.upgrade() &&
                card.is_focused() &&
                let Some((index, message)) = ui.resolve_message_target(&focused_target) &&
                message_interaction::navigable(&message)
            {
                let selected = ui.model.borrow().selected_message == Some(index);
                if !selected ||
                    ui.message_actions.parent().is_none_or(|parent| parent.id() != card.id())
                {
                    ui.select_message_target(cx, &focused_target, Some(card.clone()), false);
                }
                if !ui.message_paging.get() {
                    ui.reveal_message_card(&card);
                }
            }
        });
        let ui = self.clone();
        let resized_card = card.downgrade();
        card.on_resize(move |cx, _| {
            if let Some(card) = resized_card.upgrade() &&
                cx.focused().is_some_and(|focused| focused.id() == card.id()) &&
                ui.model.borrow().dialog.is_none() &&
                !ui.message_paging.get()
            {
                ui.reveal_message_card(&card);
            }
        });
    }

    fn focused_message_target(&self, app: &App) -> Option<message_interaction::Target> {
        if self.model.borrow().dialog.is_some() {
            return None;
        }
        let focused = app.focused()?;
        let view = self.model.borrow().view.clone();
        self.message_cards.borrow().iter().find_map(|(target, weak)| {
            (view.as_ref() == Some(&target.view) &&
                weak.upgrade().is_some_and(|card| card.id() == focused.id()))
            .then(|| target.clone())
        })
    }

    /// Find the card containing an invoking action control without changing native key ownership.
    fn invoking_message_target(&self, app: &App) -> Option<message_interaction::Target> {
        if self.model.borrow().dialog.is_some() {
            return None;
        }
        let view = self.model.borrow().view.clone();
        let cards = self.message_cards.borrow();
        let mut parent = app.focused();
        while let Some(control) = parent {
            if let Some(target) = cards.iter().find_map(|(target, weak)| {
                (view.as_ref() == Some(&target.view) &&
                    weak.upgrade().is_some_and(|card| card.id() == control.id()))
                .then(|| target.clone())
            }) {
                return Some(target);
            }
            parent = control.parent();
        }
        None
    }

    fn visible_message_targets(&self) -> Vec<message_interaction::Target> {
        let m = self.model.borrow();
        let Some(view) = m.view.as_ref() else {
            return vec![];
        };
        let cards = self.message_cards.borrow();
        m.snapshot
            .messages
            .iter()
            .filter(|message| message_interaction::navigable(message))
            .filter_map(|message| message_interaction::Target::new(view, message))
            .filter(|target| cards.get(target).and_then(WeakWidget::upgrade).is_some())
            .collect()
    }

    fn reveal_message_card(&self, card: &AnyWidget) {
        let rect = card.rect();
        let viewport = self.timeline.rect();
        if rect.height > viewport.height && rect.screen_y < viewport.screen_y {
            self.timeline.scroll_by(0.0, rect.screen_y - viewport.screen_y);
        } else {
            self.timeline.scroll_into_view(card);
        }
    }

    fn focus_message_target(&self, app: &App, target: &message_interaction::Target) -> bool {
        self.history_scroll.borrow_mut().armed = None;
        let Some((_, message)) = self.resolve_message_target(target) else {
            return false;
        };
        if !message_interaction::navigable(&message) {
            return false;
        }
        let card = self.message_cards.borrow().get(target).and_then(WeakWidget::upgrade);
        if let Some(card) = card {
            if !self.select_message_target(app, target, Some(card.clone()), false) {
                return false;
            }
            self.reveal_message_card(&card);
            true
        } else {
            false
        }
    }

    fn focus_messages(&self, app: &App) {
        if self.model.borrow().dialog.is_some() || app.selected_text().is_some() {
            return;
        }
        if let Some(target) = self.visible_message_targets().last().cloned() {
            self.focus_message_target(app, &target);
            self.refresh_message_hint();
        } else {
            self.set_status("No messages to select in this conversation.");
        }
    }

    fn handle_message_key(&self, app: &App, key: &KeyEvent) -> bool {
        self.handle_foundation_message_key(app, key)
    }

    fn load_earlier_messages(&self, app: &App) {
        if self.model.borrow().snapshot.history.loading ||
            self.history_scroll.borrow().pending.is_some()
        {
            return;
        }
        self.history_scroll
            .borrow_mut()
            .fenced
            .retain(|edge| edge.direction != HistoryDirection::Older);
        let view = {
            let model = self.model.borrow();
            model.view.clone().filter(|_| model.snapshot.can_load_more)
        };
        if let Some(view) = view {
            self.emit(app, Intent::LoadMore(view));
        }
    }

    fn jump_message_edge(&self, app: &App, bottom: bool) {
        self.cancel_history_anchor_restore();
        let targets = self.visible_message_targets();
        if let Some(target) = if bottom {
            targets.last()
        } else {
            targets.first()
        } {
            self.focus_message_target(app, target);
            self.message_paging.set(true);
            self.timeline.perform(if bottom {
                ScrollAction::Bottom
            } else {
                ScrollAction::Top
            });
            self.arm_history_scroll(
                app,
                if bottom {
                    HistoryDirection::Newer
                } else {
                    HistoryDirection::Older
                },
            );
        }
    }

    fn jump_message_half_page(&self, app: &App, current: &message_interaction::Target, down: bool) {
        let rows = (f64::from(self.timeline.rect().height) / 2.0).floor().max(1.0);
        self.scroll_message_distance(app, current, down, rows);
    }

    fn scroll_message_rows(
        &self,
        app: &App,
        current: &message_interaction::Target,
        down: bool,
        argument: Option<i64>,
    ) {
        let rows = argument
            .or_else(crate::profile_settings::navigation_scroll_lines)
            .map(|rows| rows as f64)
            .unwrap_or_else(|| {
                (f64::from(self.timeline.viewport_rect().height) / 2.0).floor().max(1.0)
            });
        self.scroll_message_distance(app, current, down, rows);
    }

    /// Move in rendered terminal rows, then select the nearest card in that
    /// direction. Geometry is read at invocation time, so resizing and tall cards
    /// do not turn the distance into an implicit number of messages.
    fn scroll_message_distance(
        &self,
        app: &App,
        current: &message_interaction::Target,
        down: bool,
        rows: f64,
    ) {
        let targets = self.visible_message_targets();
        let Some(index) = targets.iter().position(|target| target == current) else {
            return;
        };
        let cards = self.message_cards.borrow();
        let Some(card) = cards.get(current).and_then(WeakWidget::upgrade) else {
            return;
        };
        let viewport = self.timeline.viewport_rect();
        let delta = if down { rows } else { -rows };
        let anchor = card.rect().screen_y.clamp(
            viewport.screen_y,
            viewport.screen_y + f64::from(viewport.height).max(1.0) - 1.0,
        );
        let destination = anchor + delta;
        // Measure rendered rows, so wrapped text and image cards count by their actual height.
        let next = targets
            .iter()
            .enumerate()
            .filter(|(candidate, _)| {
                if down {
                    *candidate >= index
                } else {
                    *candidate <= index
                }
            })
            .filter_map(|(_, target)| {
                let card = cards.get(target).and_then(WeakWidget::upgrade)?;
                let rect = card.rect();
                let nearest = destination
                    .clamp(rect.screen_y, rect.screen_y + f64::from(rect.height).max(1.0) - 1.0);
                Some((target.clone(), (destination - nearest).abs()))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(target, _)| target);
        drop(cards);
        let (x, y) = self.timeline.scroll_position();
        if let Some(target) = next.filter(|target| target != current) {
            self.focus_message_target(app, &target);
        }
        // Apply after focus's reveal request, keeping the viewport and selection moving together.
        self.message_paging.set(true);
        self.record_history_scroll_delta(delta);
        self.timeline.scroll_to(x, y + delta);
        self.arm_history_scroll(
            app,
            if down {
                HistoryDirection::Newer
            } else {
                HistoryDirection::Older
            },
        );
    }

    fn resolve_message_target(
        &self,
        target: &message_interaction::Target,
    ) -> Option<(usize, MessageItem)> {
        let m = self.model.borrow();
        target
            .resolve(m.view.as_ref(), &m.snapshot.messages)
            .map(|(index, message)| (index, message.clone()))
    }

    fn select_message_target(
        &self,
        app: &App,
        target: &message_interaction::Target,
        card: Option<AnyWidget>,
        focus_action: bool,
    ) -> bool {
        if self.model.borrow().dialog.is_some() {
            return false;
        }
        self.message_paging.set(false);
        let Some(card) = card.filter(|card| dialog::is_attached(app, card)) else {
            return false;
        };
        let Some((index, _)) = self.resolve_message_target(target) else {
            return false;
        };
        self.model.borrow_mut().selected_message = Some(index);
        self.refresh_message_hint();
        self.render_message_actions(app);
        message_interaction::attach_strip(&card, &self.message_actions);
        if focus_action {
            if let Some(action) = self
                .message_actions
                .children()
                .iter()
                .find(|control| control.is_focusable())
            {
                action.focus();
            }
        } else {
            card.focus();
        }
        true
    }

    fn render_message_actions(&self, app: &App) {
        let target = {
            let m = self.model.borrow();
            m.view.as_ref().and_then(|view| {
                m.selected_message
                    .and_then(|index| m.snapshot.messages.get(index))
                    .and_then(|message| message_interaction::Target::new(view, message))
            })
        };
        self.message_actions.clear().visible(target.is_some());
        let Some(target) = target else {
            self.message_actions.detach();
            return;
        };
        let Some((_, message)) = self.resolve_message_target(&target) else {
            return;
        };
        for action in
            message_interaction::actions_visible(&message, self.spoilers_revealed(&message))
                .into_iter()
                .filter(|action| message_interaction::contextual(*action))
        {
            let ui = self.clone();
            let target = target.clone();
            self.message_actions.add(&button(app, action.label(), move |cx| {
                ui.execute_message_action(cx, &target, action)
            }));
        }
        let ui = self.clone();
        self.message_actions
            .add(&button(app, "More", move |cx| ui.open_message_actions(cx, target.clone())));
    }

    fn open_message_actions(&self, app: &App, target: message_interaction::Target) {
        if self.resolve_message_target(&target).is_none() {
            return;
        }
        self.rich_messages.borrow_mut().menu_revision = self
            .resolve_message_target(&target)
            .and_then(|(_, message)| message.rich_body.map(|rich| rich.revision));
        self.model.borrow_mut().message_action_target = Some(target);
        self.open_dialog(app, Dialog::MessageActions);
    }

    fn render_message_menu(&self, app: &App) {
        let (target, previous) = {
            let m = self.model.borrow();
            (
                m.message_action_target.clone(),
                m.message_action_choices.get(self.modal_list.selected()).copied(),
            )
        };
        let message = target.as_ref().and_then(|target| self.resolve_message_target(target));
        let Some((_, message)) = message else {
            self.close_dialog(app);
            self.set_status("That message is no longer available.");
            return;
        };
        let choices =
            message_interaction::actions_visible(&message, self.spoilers_revealed(&message));
        if previous.is_some_and(|action| !choices.contains(&action)) {
            self.close_dialog(app);
            self.set_status("That action is no longer available for this message.");
            return;
        }
        let selected = previous
            .and_then(|action| choices.iter().position(|choice| *choice == action))
            .unwrap_or(0);
        self.modal_list
            .options(choices.iter().map(|action| action.label()))
            .select(selected)
            .focusable(true);
        self.model.borrow_mut().message_action_choices = choices;
        self.responsive(app);
    }

    fn submit_message_action(&self, app: &App) {
        let choice = {
            let m = self.model.borrow();
            m.message_action_target
                .clone()
                .zip(m.message_action_choices.get(self.modal_list.selected()).copied())
        };
        let Some((target, action)) = choice else {
            return;
        };
        let revision = self
            .resolve_message_target(&target)
            .and_then(|(_, message)| message.rich_body.map(|rich| rich.revision));
        if revision != self.rich_messages.borrow().menu_revision {
            self.close_dialog(app);
            self.set_status("That message changed. Open its actions again.");
            return;
        }
        self.close_dialog(app);
        self.execute_message_action(app, &target, action);
    }

    fn execute_message_action(
        &self,
        app: &App,
        target: &message_interaction::Target,
        action: message_interaction::Action,
    ) {
        let Some((index, message)) = self.resolve_message_target(target) else {
            self.set_status("That message is no longer available.");
            return;
        };
        if let Some(reason) = message_interaction::unavailable_reason(
            &message,
            action,
            self.spoilers_revealed(&message),
        ) {
            self.set_status(reason);
            return;
        }
        self.model.borrow_mut().selected_message = Some(index);
        match action {
            message_interaction::Action::RetryQueued |
            message_interaction::Action::CancelQueued => {
                self.queue_message_action(
                    app,
                    &target.view,
                    &message,
                    action == message_interaction::Action::RetryQueued,
                );
            },
            message_interaction::Action::Inspect => self.inspect_message(app, target.clone()),
            message_interaction::Action::Original => self.follow_original(app, target),
            message_interaction::Action::Reply => self.reply(app, &message, false),
            message_interaction::Action::Edit => self.reply(app, &message, true),
            message_interaction::Action::Thread => {
                self.select_view(app, ViewKey {
                    room: target.view.room.clone(),
                    thread: Some(target.event.clone()),
                })
            },
            message_interaction::Action::React => self.open_reactions(app),
            message_interaction::Action::ViewImage => {
                self.open_message_image(app, &target.view.room, &target.event)
            },
            message_interaction::Action::PlayAudio => {
                self.play_inline_audio(app, &target.view, &target.event, None);
            },
            message_interaction::Action::PlayVideo => {
                self.open_message_video(app, &target.view.room, &target.event);
            },
            message_interaction::Action::ReactionInfo => {
                self.open_reaction_info(app, &target.view, &target.event, None)
            },
            message_interaction::Action::ReadBy => self.open_read_by(app, target.clone()),
            message_interaction::Action::Download => {
                self.emit(app, Intent::Download {
                    view: target.view.clone(),
                    event: target.event.clone(),
                })
            },
            message_interaction::Action::RevealSpoilers |
            message_interaction::Action::HideSpoilers => {
                if let Some(rich) = &message.rich_body {
                    self.toggle_spoilers(app, target, rich.revision);
                }
            },
            message_interaction::Action::Copy => {
                self.set_status(if app.copy_to_clipboard(&self.visible_message(&message).text) {
                    "Copied message"
                } else {
                    "Clipboard is unavailable in this terminal"
                });
            },
            message_interaction::Action::OpenLink => self.open_message_links(app, target, &message),
        }
    }

    fn reply(&self, _app: &App, message: &MessageItem, edit: bool) {
        if edit &&
            (!message.can_edit ||
                !message.own ||
                message.pending ||
                (message.rich_body.is_some() && message.edit_body.is_none()))
        {
            self.set_status(
                "This message cannot be edited here. Its contents were kept unchanged.",
            );
            return;
        }
        let mut m = self.model.borrow_mut();
        if edit {
            if m.draft.edit.is_none() {
                m.draft.before_edit = Some(m.draft.text.clone());
            }
            m.draft.edit = message.id.clone();
            m.draft.reply = None;
            m.draft.text = message
                .edit_body
                .as_deref()
                .map(str::to_owned)
                .unwrap_or_else(|| message.body.clone());
            m.draft.context = format!("Editing your message from {}", message.time);
            self.composer.set_text(&m.draft.text);
        } else {
            m.draft.reply = message.id.clone();
            m.draft.edit = None;
            m.draft.context = composer_reply_context(message);
        }
        drop(m);
        self.render_context();
        self.composer.focus();
    }

    fn cancel_context(&self) {
        let mut m = self.model.borrow_mut();
        if m.draft.edit.take().is_some() {
            m.draft.text = m.draft.before_edit.take().unwrap_or_default();
            self.composer.set_text(&m.draft.text);
        }
        m.draft.reply = None;
        m.draft.context.clear();
        drop(m);
        self.render_context();
    }

    fn send(&self, app: &App) {
        if let Some(problem) = self.compose_problem() {
            self.set_status(problem);
            return;
        }
        let text = self.composer.text();
        if text.trim().is_empty() {
            return;
        }
        let (view, draft, nonce) =
            {
                let mut m = self.model.borrow_mut();
                let Some(view) = m.view.clone() else {
                    self.set_status("Choose a room before sending a message.");
                    return;
                };
                if m.snapshot.rooms.iter().any(|r| {
                    r.id == view.room && matches!(r.kind, RoomKind::Invite | RoomKind::Space)
                }) {
                    self.set_status("Open a joined conversation to send a message.");
                    return;
                }
                m.draft.text = text;
                let mut draft = std::mem::take(&mut m.draft);
                if let Some(before_edit) = draft.before_edit.take() {
                    m.draft.text = before_edit;
                }
                let nonce = m.next_nonce;
                m.next_nonce += 1;
                m.pending.insert(nonce, (view.clone(), draft.clone()));
                (view, draft, nonce)
            };
        self.composer.set_text(&self.model.borrow().draft.text);
        self.render_context();
        self.set_status("Sending…");
        self.emit(app, Intent::Send {
            view,
            text: draft.text,
            reply: draft.reply,
            edit: draft.edit,
            nonce,
        });
        self.composer.focus();
        self.timeline.scroll_to_bottom();
    }

    fn emit(&self, app: &App, intent: Intent) {
        if let Intent::Read(observation) = intent {
            self.send_read_observation(app, observation);
            return;
        }
        if let Some(tx) = &self.tx {
            if let Err(error) = tx.send(intent) {
                let ui = self.clone();
                let rejected_audio = match &error.intent {
                    Intent::PlayAudio { target, audio, .. } => {
                        Some((target.clone(), audio.clone()))
                    },
                    _ => None,
                };
                let event = super::command_queue::rejection(error.intent, error.reason);
                // A producer may still hold a RefCell borrow or be constructing a dialog. Match
                // asynchronous backend completion rather than re-entering its UI synchronously.
                app.defer(move |cx| {
                    ui.receive(cx, event);
                    // A rejected Play never reached a backend child; this owner is already retired.
                    if let Some((target, audio)) = rejected_audio {
                        ui.receive_audio(
                            cx,
                            target,
                            audio,
                            crate::backend::audio::AudioUpdate::Stopped,
                        );
                    }
                });
            }
            return;
        }
        // The offline preview exercises the same UI and intent paths without a server.
        match intent {
            Intent::PlayAudio { target, audio, .. } => {
                self.receive_audio(
                    app,
                    target.clone(),
                    audio.clone(),
                    crate::backend::audio::AudioUpdate::Failed(
                        "Audio playback needs a Matrix account.".into(),
                    ),
                );
                self.receive_audio(app, target, audio, crate::backend::audio::AudioUpdate::Stopped);
            },
            Intent::StopAudio { owner } => {
                let session = self.audio.borrow().session.clone();
                if let Some(session) = session &&
                    session.target.owner == owner
                {
                    self.receive_audio(
                        app,
                        session.target,
                        session.audio,
                        crate::backend::audio::AudioUpdate::Stopped,
                    );
                }
            },
            Intent::ExportAttachment { .. } => {
                self.set_status("Saving attachments needs a Matrix account.")
            },
            Intent::RefreshPreferences => {},
            Intent::HistoryPins { view, request, events: _ } => {
                self.receive(app, BackendEvent::HistoryPinsUpdated {
                    view,
                    request,
                    messages: Vec::new(),
                });
            },
            Intent::HistoryEdge { request, view, direction, boundary } => {
                self.receive(app, BackendEvent::HistoryEdgeAcknowledged {
                    request,
                    view,
                    direction,
                    boundary,
                    generation: None,
                });
            },
            Intent::LoadAvatar { uri } => {
                let result = if self.demo && uri == super::demo::SPACE_AVATAR_URI {
                    Ok(super::demo::space_avatar())
                } else {
                    Err("Avatar needs a Matrix account".into())
                };
                self.receive_avatar(app, uri, result)
            },
            Intent::LoadVideoPoster { target, video, allow_download } => {
                if allow_download {
                    self.receive_video(
                        app,
                        target.clone(),
                        video.clone(),
                        Err("Video preview needs a Matrix account".into()),
                    );
                }
                self.receive_video_poster(app, target, video, Ok(None));
            },
            Intent::LoadFullImage { target, image } => {
                self.receive(app, BackendEvent::FullImageLoaded {
                    target,
                    image,
                    result: Err("Image needs a Matrix account".into()),
                });
            },
            Intent::Favorite { room, favorite } => {
                if let Some(entry) = self
                    .model
                    .borrow_mut()
                    .snapshot
                    .rooms
                    .iter_mut()
                    .find(|entry| entry.id == room)
                {
                    entry.favorite = favorite;
                }
                self.render_rooms(app);
                self.render_header(app);
            },
            Intent::LoadImage { target, image } => {
                self.receive(app, BackendEvent::ImageLoaded {
                    target,
                    image,
                    result: Err("Image needs a Matrix account".into()),
                });
            },
            Intent::View(view) => {
                let messages = {
                    let mut m = self.model.borrow_mut();
                    m.demo_messages
                        .entry(view.clone())
                        .or_insert_with(|| {
                            if view.thread.is_some() {
                                vec![]
                            } else {
                                super::demo::messages(&view.room)
                            }
                        })
                        .clone()
                };
                let mut snapshot = self.model.borrow().snapshot.clone();
                snapshot.view = Some(view);
                snapshot.messages = messages;
                self.receive(app, BackendEvent::Snapshot(snapshot));
            },
            Intent::Send { view, text, reply: _, edit, nonce } => {
                let mut m = self.model.borrow_mut();
                let messages = m.demo_messages.entry(view.clone()).or_default();
                if let Some(event) = edit {
                    if let Some(message) =
                        messages.iter_mut().find(|message| message.id.as_ref() == Some(&event))
                    {
                        message.body = text;
                        message.rich_body = None;
                        message.edit_body = None;
                        message.inspection_body = None;
                    }
                } else {
                    messages.push(MessageItem {
                        metadata: Default::default(),
                        rich_body: None,
                        edit_body: None,
                        id: Some(format!("$demo-sent-{nonce}")),
                        sender: "You".into(),
                        sender_id: "@you:example.org".into(),
                        time: chrono::Local::now().format("%H:%M").to_string(),
                        timestamp_ms: Some(chrono::Local::now().timestamp_millis()),
                        groupable: true,
                        body: text,
                        own: true,
                        can_edit: true,
                        transaction_id: None,
                        inspection_body: None,
                        content_notice: None,
                        reply: None,
                        capabilities: None,
                        pending: false,
                        reactions: vec![],
                        read_markers: vec![],
                        read_by: Default::default(),
                        reaction_details: vec![],
                        replies: 0,
                        has_attachment: false,
                        image: None,
                        full_image: None,
                        video: None,
                        audio: None,
                        location: None,
                        export: None,
                        gallery: Vec::new(),
                        send_queue: None,
                    });
                }
                let messages = messages.clone();
                m.snapshot.messages = messages;
                drop(m);
                self.receive(app, BackendEvent::Sent { nonce, result: Ok(()) });
                self.render_timeline(app);
            },
            Intent::React { view, event, emoji } => {
                let mut m = self.model.borrow_mut();
                let user = MemberItem {
                    user_id: m.user_id.clone(),
                    display_name: "You".into(),
                    avatar_url: None,
                };
                if let Some(messages) = m.demo_messages.get_mut(&view) {
                    if let Some(message) =
                        messages.iter_mut().find(|message| message.id.as_ref() == Some(&event))
                    {
                        update_own_reaction(message, &user, &emoji, true);
                    }
                    let messages = messages.clone();
                    m.snapshot.messages = messages;
                }
                drop(m);
                self.render_timeline(app);
            },
            Intent::ToggleReaction { view, event, emoji } => {
                let mut m = self.model.borrow_mut();
                let user = MemberItem {
                    user_id: m.user_id.clone(),
                    display_name: "You".into(),
                    avatar_url: None,
                };
                let mut own = false;
                if let Some(message) = m.demo_messages.get_mut(&view).and_then(|messages| {
                    messages.iter_mut().find(|message| message.id.as_deref() == Some(&event))
                }) {
                    own = !reaction_items(message)
                        .iter()
                        .any(|reaction| reaction.emoji == emoji && reaction.own);
                    update_own_reaction(message, &user, &emoji, own);
                }
                drop(m);
                self.receive(app, BackendEvent::ReactionToggled {
                    view,
                    event,
                    emoji,
                    result: Ok(own),
                });
            },
            Intent::CheckRecovery => {
                self.receive(app, BackendEvent::RecoveryStatus(RecoveryStatus::NotConfigured))
            },
            Intent::Recover(_) => {
                self.receive(app, BackendEvent::RecoveryFinished(Err("Demo".into())))
            },
            Intent::Logout => self.receive(app, BackendEvent::LogoutFailed),
            Intent::StartDirectMessage { request, .. } => {
                self.receive(app, BackendEvent::DirectMessageOpened {
                    request,
                    result: Err("Connect a Matrix account to open a direct message.".into()),
                });
            },
            Intent::Join(_) |
            Intent::AcceptInvite(_) |
            Intent::Upload { .. } |
            Intent::Download { .. } |
            Intent::RequestVerification |
            Intent::RequestUserVerification(_) |
            Intent::Verify { .. } => {
                self.set_status(
                    "This action needs a Matrix account. Start ode without --demo to connect.",
                );
            },
            _ => {},
        }
    }

    fn media_message(&self, target: &ImageTarget) -> Option<MessageItem> {
        let m = self.model.borrow();
        if m.view.as_ref().is_none_or(|view| view.room != target.room) {
            return None;
        }
        m.snapshot
            .messages
            .iter()
            .find(|message| message.id.as_deref() == Some(&target.event))
            .cloned()
    }

    fn open_message_image(&self, app: &App, room: &str, event: &str) {
        let target = ImageTarget::new(room, event);
        let Some(message) = self.media_message(&target) else {
            return;
        };
        if message.video.is_some() {
            self.open_message_video(app, room, event);
            return;
        }
        let choices: Vec<_> = message
            .gallery
            .iter()
            .filter_map(|item| {
                let image = item.full_image.as_ref().or(item.image.as_ref())?;
                Some((
                    ImageTarget { item: Some(item.index), ..target.clone() },
                    image.clone(),
                    item.label.clone(),
                ))
            })
            .collect();
        if choices.len() > 1 {
            self.model.borrow_mut().gallery_choices = choices;
            self.open_dialog(app, Dialog::Gallery);
        } else if let Some((target, _, _)) = choices.first() {
            self.open_target_image(app, target);
        } else {
            self.open_target_image(app, &target);
        }
    }

    fn open_target_image(&self, app: &App, target: &ImageTarget) {
        let Some(message) = self.media_message(target) else {
            return;
        };
        if target.item.is_none() && message.video.is_some() {
            self.open_message_video(app, &target.room, &target.event);
            return;
        }
        let Some(image) = message.original_image(target.item).cloned() else {
            return;
        };
        let caption = target
            .item
            .and_then(|index| {
                message
                    .gallery
                    .iter()
                    .find(|item| item.index == index)
                    .map(|item| item.label.as_str())
            })
            .unwrap_or_else(|| message.body.lines().next().unwrap_or("Image"));
        if let Some(viewer) = self.viewer.borrow().as_ref() {
            viewer.reset(app);
            viewer.set_caption(caption);
            viewer.set_status("Loading original image…");
        }
        self.model.borrow_mut().image_request = Some((target.clone(), image.clone()));
        self.open_dialog(app, Dialog::Image);
        self.emit(app, Intent::LoadFullImage { target: target.clone(), image });
    }

    fn reconcile_gallery_media(&self, app: &App) {
        let stale = {
            let m = self.model.borrow();
            let current = |target: &ImageTarget, image: &media::ImageAttachment| {
                m.view.as_ref().is_some_and(|view| view.room == target.room) &&
                    m.snapshot
                        .messages
                        .iter()
                        .find(|message| message.id.as_deref() == Some(&target.event))
                        .and_then(|message| message.original_image(target.item))
                        .is_some_and(|descriptor| descriptor == image)
            };
            m.image_request
                .as_ref()
                .is_some_and(|(target, image)| !current(target, image)) ||
                (m.dialog == Some(Dialog::Gallery) &&
                    m.gallery_choices
                        .iter()
                        .any(|(target, image, _)| !current(target, image)))
        };
        if stale {
            self.close_dialog(app);
        }
        let m = self.model.borrow();
        let room = m.view.as_ref().map(|view| view.room.as_str());
        self.previews.borrow_mut().retain(|target, entry| {
            if room != Some(target.room.as_str()) {
                return true;
            }
            m.snapshot
                .messages
                .iter()
                .find(|message| message.id.as_deref() == Some(&target.event))
                .and_then(|message| message.preview_image(target.item))
                .is_some_and(|image| image == &entry.image)
        });
    }

    fn open_selected_media(&self, app: &App) {
        let target = {
            let m = self.model.borrow();
            m.view.as_ref().and_then(|view| {
                m.selected_message
                    .and_then(|index| m.snapshot.messages.get(index))
                    .and_then(|message| message.id.as_ref())
                    .map(|event| (view.room.clone(), event.clone()))
            })
        };
        if let Some((room, event)) = target {
            self.open_message_image(app, &room, &event);
        }
    }

    fn apply_sidebar_theme(&self, app: &App) {
        let theme = app.theme();
        let background = theme.background;
        self.sidebar.bg(background);
        self.rooms
            .colors(theme.foreground, background)
            .focused_colors(theme.foreground, background)
            .selected_colors(theme.highlight_fg, theme.highlight_bg);
        self.room_filter
            .colors(theme.foreground, background)
            .focused_colors(theme.foreground, background);
    }

    fn set_status(&self, text: impl Into<String>) {
        let text = text.into();
        self.status.set_text(text);
        self.refresh_footer_hint();
    }

    pub(super) fn persistence_status(
        &self,
        app: &App,
        message: Option<&str>,
        previous: Option<&str>,
    ) {
        if let Some(message) = message {
            self.status.fg(app.theme().error);
            self.set_status(message);
        } else if let Some(previous) = previous {
            self.status.fg(app.theme().muted);
            if self.status.text() == previous {
                self.set_status("");
            }
        }
    }

    fn refresh_footer_hint(&self) {
        if let Ok(binding) = self.binding_hint("help.shortcuts") {
            let help = binding.map_or_else(|| "Help".into(), |key| format!("{key} Help"));
            let profile = super::preference_profiles::active_label();
            self.footer_hint.set_text(if super::preference_profiles::available() {
                format!("{help} · {profile}")
            } else {
                help
            });
        }
        self.footer_hint.visible(self.footer_width.get() >= 32);
    }

    fn render_connection(&self, app: &App) {
        let theme = app.theme();
        let (label, color) = if self.demo {
            ("Demo", theme.muted)
        } else {
            match self.model.borrow().connection_status {
                ConnectionStatus::Connecting => ("Connecting…", theme.muted),
                ConnectionStatus::Connected => ("Connected", theme.success),
                ConnectionStatus::Disconnected => ("Disconnected", theme.error),
                ConnectionStatus::SessionExpired => ("Session expired", theme.error),
            }
        };
        self.connection_dot.fg(color);
        self.connection_label.set_text(label).fg(theme.muted);
    }

    fn open_search(&self, app: &App) {
        self.open_message_find(app);
    }
    fn toggle_sidebar(&self, app: &App) {
        let mut m = self.model.borrow_mut();
        m.sidebar_open = !m.sidebar_open;
        drop(m);
        self.responsive(app);
    }
    fn toggle_details(&self, app: &App) {
        self.suspend_message_find();
        let mut m = self.model.borrow_mut();
        let was_inspector = self.message_details.borrow().target.is_some();
        self.message_details.borrow_mut().target = None;
        self.message_details.borrow_mut().shown = false;
        self.message_details.borrow_mut().page = message_details_ui::Page::Members;
        m.reaction_info = None;
        let was_readers = m.read_by_in_panel || was_inspector;
        if was_readers {
            m.read_by_in_panel = false;
            m.read_by_target = None;
            m.read_by_restore_message = false;
            m.details_open = true;
        } else {
            m.details_open = !m.details_open;
        }
        drop(m);
        if was_readers {
            self.details_body.scroll_to(0.0, 0.0);
        }
        self.responsive(app);
        self.render_details(app);
    }

    fn responsive(&self, app: &App) {
        if let Some(viewer) = self.viewer.borrow().as_ref() {
            viewer.resize(app);
        }
        self.refresh_inline_audio(app);
        if let Some(viewer) = self.audio_viewer.borrow().as_ref() {
            viewer.resize(app);
        }
        if let Some(viewer) = self.video_viewer.borrow().as_ref() {
            viewer.resize(app);
        }
        self.resize_video_posters(app);
        let (width, height) = app.size();
        let m = self.model.borrow();
        let sidebar_width = if width < 72 {
            (width / 2).max(12).min(width.saturating_sub(8).max(1))
        } else if width < 90 {
            24
        } else {
            29
        };
        self.sidebar
            .width(sidebar_width)
            .visible(m.sidebar_open && (width >= 72 || m.compact_sidebar_focus));
        self.space_rail.visible(self.sidebar.is_visible() && width >= 100);
        let chrome_inset = if self.space_rail.is_visible() { 7 } else { 1 };
        self.header_leading
            .padding_edge(Edge::Left, if self.space_rail.is_visible() { 1 } else { 2 });
        self.footer.padding_edge(Edge::Left, chrome_inset);
        let header_leading = if self.sidebar.is_visible() {
            sidebar_width + if self.space_rail.is_visible() { 6 } else { 0 }
        } else {
            8
        };
        self.header_leading.width(header_leading);
        self.footer_width.set(width);
        self.refresh_footer_hint();
        let details_width = if width >= 120 { 34 } else { 29 };
        self.details.width(details_width).visible(m.details_open && width >= 100);
        let breathing_rows = u16::from(height >= 24);
        self.composer_frame
            .padding_x(if width < 60 { 1 } else { 2 })
            .padding_edge(Edge::Top, breathing_rows);
        self.compose_footer
            .height(1 + breathing_rows)
            .padding_edge(Edge::Top, breathing_rows)
            .gap(if width < 60 { 1 } else { 3 });
        // The border title saves a content row; normal heights separate the editor and action row.
        self.composer_rows
            .set((height / 3).saturating_sub(3 + 2 * breathing_rows).max(1));
        self.composer.max_height(
            self.composer_rows
                .get()
                .saturating_sub(u16::from(self.context.is_visible()))
                .max(1),
        );
        let mut layout = m.dialog.unwrap_or(Dialog::Palette).layout();
        if m.dialog == Some(Dialog::MessageActions) {
            layout.content_rows = m.message_action_choices.len().clamp(1, 8) as u16;
        } else if m.dialog == Some(Dialog::Upload) {
            let preview_rows = self.attachment.borrow().rows;
            layout.content_rows = 1 + preview_rows;
            layout.sections = if preview_rows > 0 { 4 } else { 3 };
        }
        dialog::apply_geometry(&self.modal, width, layout.geometry(width, height));
        if matches!(m.dialog, Some(Dialog::Palette | Dialog::RoomPicker)) {
            self.layout_quick_picker(app);
        }
        if m.dialog == Some(Dialog::Help) && height <= 12 {
            // Keep both search and scrollable results usable on short terminals.
            self.modal.gap(0);
        }
        self.compact_dialog_footer(app, m.dialog, width);
        if m.dialog == Some(Dialog::Upload) {
            self.upload_browse.set_text(if width < 50 {
                "Browse…"
            } else {
                "Browse… · Ctrl+B"
            });
            components::restyle_action(app, &self.upload_browse, ActionRole::Secondary);
            self.resize_attachment_preview(width);
        }
        // Keep navigation and sending accessible on smaller terminals.
        let buttons = self.chrome_buttons.borrow();
        let header_width = width.saturating_sub(header_leading).saturating_sub(2);
        let chat_width = width
            .saturating_sub(if self.sidebar.is_visible() {
                sidebar_width + if self.space_rail.is_visible() { 6 } else { 0 }
            } else {
                0
            })
            .saturating_sub(if self.details.is_visible() {
                details_width
            } else {
                0
            })
            .saturating_sub(2);
        if let Some(button) = buttons.first() {
            button.visible(width < 72 || !m.sidebar_open);
        }
        if let Some(button) = buttons.get(1) {
            button.visible(header_width >= 76);
        }
        if let Some(problem) = self.compose_problem() {
            self.compose_hint.set_text(problem);
        } else {
            self.compose_hint
                .set_text(match (self.mention_list.is_visible(), chat_width < 64) {
                    (true, true) => "Tab insert",
                    (true, false) => "↑↓ choose · Tab/Enter insert · Esc close",
                    (false, _) => "",
                });
        }
        drop(m);
        self.reconcile_message_find_layout(app);
        self.reconcile_read_by_layout(app);
        self.reconcile_message_details_layout(app);
        self.refresh_details_focus(app);
        self.clear_hidden_message_surfaces();
    }

    fn chrome_button(
        &self,
        app: &App,
        label: &str,
        action: impl Fn(&mut Cx<'_>) + 'static,
    ) -> Text {
        let result = button(app, label, action);
        self.chrome_buttons.borrow_mut().push(result.clone());
        result
    }

    fn compact_dialog_footer(&self, app: &App, kind: Option<Dialog>, width: u16) {
        let compact = width < 40;
        self.modal_buttons.gap(if compact { 1 } else { 2 });
        let footer: HashSet<_> =
            self.modal_buttons.children().iter().map(|control| control.id()).collect();
        for (control, role, canonical) in self.dialog_actions.borrow().iter() {
            let label = if !compact {
                canonical.as_str()
            } else if footer.contains(&control.id()) {
                match (kind, *role, canonical.as_str()) {
                    (_, _, "Close · Esc") => "Esc",
                    (Some(Dialog::Join), ActionRole::Primary, _) => "Join",
                    (Some(Dialog::DirectMessage), ActionRole::Primary, _) => "Open",
                    (Some(Dialog::Upload), ActionRole::Primary, _) => "Attach",
                    (Some(Dialog::Recovery), _, "Skip for now") => "Skip",
                    _ => canonical,
                }
            } else {
                match canonical.as_str() {
                    "Verify with another device" => "Verify device",
                    "Request verification" => "Request verify",
                    _ => canonical,
                }
            };
            control.set_text(label);
            components::restyle_action(app, control, *role);
        }
    }

    fn register_dialog_action(&self, app: &App, control: &Text, role: ActionRole) {
        let mut actions = self.dialog_actions.borrow_mut();
        actions.retain(|(text, _, _)| dialog::is_attached(app, text));
        let text = control.text();
        let canonical = text
            .strip_prefix("› ")
            .or_else(|| text.strip_prefix("  "))
            .unwrap_or(&text)
            .to_owned();
        actions.push((control.clone(), role, canonical));
        self.dialog_controls.borrow_mut().push(control.as_any());
    }

    fn dialog_button(
        &self,
        app: &App,
        label: &str,
        action: impl Fn(&mut Cx<'_>) + 'static,
    ) -> Text {
        let result = components::action_text(app, label, ActionRole::Secondary, action);
        self.register_dialog_action(app, &result, ActionRole::Secondary);
        result
    }

    fn render_details(&self, app: &App) {
        if self.finder.borrow().shown {
            self.render_message_find(app);
            return;
        }
        if self.inspector_visible() && !self.model.borrow().read_by_in_panel {
            self.render_message_inspector(app);
            return;
        }
        if self.model.borrow().read_by_in_panel {
            if self.model.borrow().details_open {
                self.render_read_by(app);
            }
            return;
        }
        self.read_by_header.visible(false);
        if !matches!(self.model.borrow().dialog, Some(Dialog::ReadBy | Dialog::ReactionInfo)) {
            self.read_by_filter.visible(false);
        }
        self.details_body.clear();
        let m = self.model.borrow();
        let Some(room) = m
            .view
            .as_ref()
            .and_then(|v| m.snapshot.rooms.iter().find(|r| r.id == v.room))
        else {
            self.details_body.add(
                &Text::new(app, "Choose a conversation to view its details.").fg(app.theme().muted),
            );
            return;
        };
        let theme = app.theme();
        self.details_body.add(
            &Text::new(app, &room.name)
                .bold()
                .fg(theme.foreground)
                .wrap(WrapMode::Word)
                .shrink(0.0),
        );
        if !room.topic.trim().is_empty() {
            self.details_body.add(
                &Text::new(app, &room.topic)
                    .fg(theme.muted)
                    .wrap(WrapMode::Word)
                    .shrink(0.0),
            );
        }
        let room_id = room.id.clone();
        let ui = self.clone();
        let copy_id =
            components::action_text(app, "Copy room ID", ActionRole::Secondary, move |cx| {
                ui.set_status(if cx.copy_to_clipboard(&room_id) {
                    "Copied room ID"
                } else {
                    "Clipboard is unavailable in this terminal"
                });
            });
        self.bind_details_control(&copy_id);
        self.details_body.add(&copy_id);
        self.details_body.add(
            &Text::new(app, vec![
                Span::styled("Members", Style::new().fg(theme.foreground).bold()),
                Span::styled(format!(" · {}", room.members), Style::new().fg(theme.muted)),
            ])
            .shrink(0.0),
        );
        for member in &m.snapshot.members {
            if let Some((name, id)) = member.rsplit_once("  ") &&
                <&matrix_sdk::ruma::UserId>::try_from(id).is_ok()
            {
                self.details_body.add(
                    &View::new(app)
                        .gap(0)
                        .shrink(0.0)
                        .child(
                            &Text::new(app, name.to_owned())
                                .fg(theme.foreground)
                                .wrap(WrapMode::Word),
                        )
                        .child(
                            &Text::new(app, id.to_owned())
                                .fg(theme.muted)
                                .wrap(WrapMode::Word)
                                .selectable(true),
                        ),
                );
            } else {
                self.details_body.add(
                    &Text::new(app, member.clone())
                        .fg(theme.foreground)
                        .wrap(WrapMode::Word)
                        .shrink(0.0),
                );
            }
        }
        if m.snapshot.members.is_empty() {
            self.details_body
                .add(&Text::new(app, "No member list available.").fg(theme.muted));
        }
    }

    fn inline_image_opacity(&self) -> f32 {
        if self.model.borrow().dialog.is_some() {
            0.0
        } else {
            1.0
        }
    }

    fn sync_inline_image_opacity(&self) {
        // Terminal graphics live above cell backgrounds, so modal paint alone cannot cover them.
        // Zero opacity removes their placements without changing chat layout or decoded image data.
        let opacity = self.inline_image_opacity();
        // Follow attached widgets, including ones evicted from the bounded media cache.
        for widget in self.inline_images.borrow().iter() {
            widget.opacity(opacity);
        }
        self.sync_sidebar_avatar_opacity(opacity);
        self.sync_video_opacity(opacity);
    }

    fn open_dialog(&self, app: &App, dialog: Dialog) {
        if !matches!(dialog, Dialog::Image | Dialog::Audio | Dialog::Video) {
            self.cancel_inspector_media_return();
        }
        if dialog == Dialog::Palette && self.model.borrow().dialog != Some(Dialog::Palette) {
            self.capture_palette_help_origin(app);
            let inspector = self.inspector_visible() &&
                (self.details_focused(app) ||
                    self.model.borrow().dialog == Some(Dialog::MessageDetails));
            let target = self.help.borrow().palette_origin.message.clone().or_else(|| {
                inspector.then(|| self.message_details.borrow().target.clone()).flatten()
            });
            let message = target
                .as_ref()
                .and_then(|target| self.resolve_message_target(target))
                .map(|(_, message)| message);
            let revealed = message.as_ref().is_some_and(|message| self.spoilers_revealed(message));
            let mut disclosure = self.rich_messages.borrow_mut();
            disclosure.palette_target = target;
            disclosure.palette_revision =
                message.and_then(|message| message.rich_body.map(|rich| rich.revision));
            disclosure.palette_revealed = revealed;
            disclosure.palette_inspector = inspector;
        }
        self.cancel_read_observation(app);
        if dialog != Dialog::Upload {
            self.clear_attachment();
        }
        if dialog != Dialog::MessageActions {
            self.model.borrow_mut().message_action_target = None;
            self.model.borrow_mut().message_action_choices.clear();
        }
        self.dialog_actions.borrow_mut().clear();
        if self.model.borrow().dialog.is_none() {
            *self.dialog_return_focus.borrow_mut() = app.focused().map(|widget| widget.downgrade());
        }
        if dialog != Dialog::ReactionInfo &&
            self.message_details.borrow().page != message_details_ui::Page::Reactions
        {
            self.model.borrow_mut().reaction_info = None;
        }
        if !matches!(dialog, Dialog::ReadBy | Dialog::ReactionInfo) &&
            !self.model.borrow().read_by_in_panel &&
            !matches!(
                self.message_details.borrow().page,
                message_details_ui::Page::Readers | message_details_ui::Page::Reactions
            )
        {
            let mut model = self.model.borrow_mut();
            model.read_by_target = None;
            model.read_by_restore_message = false;
            drop(model);
            self.read_by_filter.visible(false);
            self.mount_read_by_filter(false);
        }
        if dialog != Dialog::Reaction {
            self.model.borrow_mut().reaction_target = None;
        }
        if dialog != Dialog::Gallery {
            self.model.borrow_mut().gallery_choices.clear();
        }
        if dialog != Dialog::Image {
            self.model.borrow_mut().image_request = None;
            if let Some(viewer) = self.viewer.borrow().as_ref() {
                viewer.root.visible(false);
                viewer.reset(app);
            }
        }
        if dialog != Dialog::Audio {
            self.hide_audio_panel(app);
        }
        if dialog != Dialog::Video {
            self.reset_video_viewer(app);
        }
        self.recovery_field.update(|field| field.clear());
        {
            let mut m = self.model.borrow_mut();
            m.dialog = Some(dialog);
            m.dialog_epoch += 1;
            if dialog == Dialog::DirectMessage {
                m.direct_message = direct_message_ui::State::default();
            }
            if dialog == Dialog::Recovery {
                m.recovery_prompted = true;
            }
        }
        self.sync_inline_image_opacity();
        self.responsive(app);
        self.backdrop.visible(true);
        if matches!(dialog, Dialog::Image | Dialog::Video | Dialog::Audio) {
            self.modal.visible(false);
            if dialog == Dialog::Image &&
                let Some(viewer) = self.viewer.borrow().as_ref()
            {
                viewer.root.visible(true);
                *self.dialog_controls.borrow_mut() = viewer.controls.clone();
                viewer.canvas.focusable(true).focus();
            }
            if dialog == Dialog::Audio &&
                let Some(viewer) = self.audio_viewer.borrow().as_ref()
            {
                viewer.root.visible(true);
                *self.dialog_controls.borrow_mut() = viewer.controls.clone();
                viewer.canvas.focusable(true).focus();
            }
            if dialog == Dialog::Video &&
                let Some(viewer) = self.video_viewer.borrow().as_ref()
            {
                viewer.root.visible(true);
                *self.dialog_controls.borrow_mut() = viewer.controls.clone();
                viewer.canvas.focusable(true).focus();
            }
            return;
        }
        self.modal.visible(true).bg(overlay_color(app));
        self.mount_quick_picker(app, matches!(dialog, Dialog::Palette | Dialog::RoomPicker));
        self.dialog_controls.borrow_mut().clear();
        self.modal_input.set_value("").visible(matches!(
            dialog,
            Dialog::Palette |
                Dialog::RoomPicker |
                Dialog::Reaction |
                Dialog::Join |
                Dialog::DirectMessage |
                Dialog::Upload |
                Dialog::Help
        ));
        self.modal_input_row.visible(self.modal_input.is_visible());
        self.upload_browse.visible(dialog == Dialog::Upload);
        if dialog == Dialog::Upload {
            let label = self
                .binding_hint("attachment.browse")
                .ok()
                .flatten()
                .map_or_else(|| "Browse…".into(), |key| format!("Browse… · {key}"));
            self.upload_browse.set_text(label);
        }
        self.modal_list
            .visible(matches!(
                dialog,
                Dialog::Palette |
                    Dialog::RoomPicker |
                    Dialog::Reaction |
                    Dialog::MessageActions |
                    Dialog::Gallery |
                    Dialog::Links
            ))
            .show_description(false)
            .show_indicator(!matches!(dialog, Dialog::Palette | Dialog::RoomPicker))
            .item_spacing(0);
        self.modal_body.visible(matches!(
            dialog,
            Dialog::MessageFind |
                Dialog::DirectMessage |
                Dialog::Help |
                Dialog::Verification |
                Dialog::Recovery |
                Dialog::Logout |
                Dialog::ReactionInfo |
                Dialog::ReadBy |
                Dialog::MessageDetails
        ));
        self.modal_body.content_padding(0).scroll_to(0.0, 0.0);
        self.modal_buttons.height(1);
        self.modal_buttons.clear();
        if self.modal_input.is_visible() {
            self.dialog_controls.borrow_mut().push(self.modal_input.as_any());
        }
        if matches!(
            dialog,
            Dialog::Palette |
                Dialog::RoomPicker |
                Dialog::Reaction |
                Dialog::MessageActions |
                Dialog::Gallery |
                Dialog::Links
        ) {
            self.dialog_controls.borrow_mut().push(self.modal_list.as_any());
        }
        if !matches!(
            dialog,
            Dialog::Recovery |
                Dialog::Logout |
                Dialog::Upload |
                Dialog::Palette |
                Dialog::RoomPicker
        ) {
            self.modal_buttons.add(&self.dialog_button(app, "Close · Esc", {
                let ui = self.clone();
                move |cx| ui.close_dialog(cx)
            }));
        }
        let title = match dialog {
            Dialog::Palette => "Command palette",
            Dialog::RoomPicker => "Rooms and Spaces",
            Dialog::MessageFind => "Find · Loaded messages",
            Dialog::Join => "Join a room",
            Dialog::DirectMessage => "New direct message",
            Dialog::Upload => "Attach a file",
            Dialog::Help => "Keyboard shortcuts",
            Dialog::Verification => "Verify devices",
            Dialog::Recovery => "Restore encrypted history",
            Dialog::Logout => "Log out?",
            Dialog::Image => "Image",
            Dialog::Gallery => "Gallery images",
            Dialog::Links => "Open message link",
            Dialog::Video => "Video",
            Dialog::Audio => "Audio",
            Dialog::Reaction => "React to message",
            Dialog::ReactionInfo => "Reactions",
            Dialog::ReadBy => "Readers",
            Dialog::MessageActions => "Message actions",
            Dialog::MessageDetails => "Message",
        };
        self.modal_title.set_text(title);
        match dialog {
            Dialog::Palette => {
                self.modal_input.placeholder("Search commands…");
                self.render_palette(app);
            },
            Dialog::MessageFind => {
                self.mount_message_find(true);
                self.render_message_find(app);
            },
            Dialog::RoomPicker => {
                self.modal_input.placeholder("Search rooms and Spaces…");
                self.render_room_picker(app);
            },
            Dialog::Reaction => {
                self.modal_input.placeholder("Search emoji or paste one…");
                self.render_reactions();
            },
            Dialog::ReactionInfo => self.render_reaction_info(app),
            Dialog::ReadBy => self.render_read_by(app),
            Dialog::MessageDetails => self.render_message_inspector(app),
            Dialog::MessageActions => self.render_message_menu(app),
            Dialog::Links => {},
            Dialog::Gallery => {
                let choices = self
                    .model
                    .borrow()
                    .gallery_choices
                    .iter()
                    .map(|(_, _, label)| (label.clone(), String::new()))
                    .collect::<Vec<_>>();
                self.modal_list.options(choices).select(0);
            },
            Dialog::Upload => self.open_attachment(app),
            Dialog::DirectMessage => {
                self.modal_input.placeholder("@alice:example.org");
                self.render_direct_message(app);
            },
            Dialog::Join => {
                self.modal_input.placeholder("#room:server.org or !room:server.org");
                self.modal_buttons.add(&self.dialog_primary(app, "Join room", {
                    let ui = self.clone();
                    move |cx| ui.submit_dialog(cx)
                }));
            },
            Dialog::Help => {
                self.modal_input.placeholder("Search shortcuts…");
                self.render_help(app);
                self.modal_body.focusable(true);
            },
            Dialog::Verification => self.render_verifications(app),
            Dialog::Recovery => {
                self.render_recovery(app);
                return;
            },
            Dialog::Logout => {
                self.render_logout(app);
                return;
            },
            Dialog::Image | Dialog::Video | Dialog::Audio => {},
        }
        self.compact_dialog_footer(app, Some(dialog), app.size().0);
        if self.modal_input.is_visible() {
            self.modal_input.focus();
        } else if matches!(dialog, Dialog::MessageActions | Dialog::Gallery | Dialog::Links) {
            self.modal_list.focus();
        } else {
            self.modal_body.focusable(true).focus();
            if !self
                .dialog_controls
                .borrow()
                .iter()
                .any(|control| control.id() == self.modal_body.id())
            {
                self.dialog_controls.borrow_mut().insert(0, self.modal_body.as_any());
            }
        }
    }

    fn close_dialog(&self, app: &App) {
        self.keyboard.borrow_mut().links = None;
        let returning_image = matches!(
            self.model.borrow().dialog,
            Some(Dialog::Image | Dialog::Audio | Dialog::Video)
        );
        if matches!(
            self.model.borrow().dialog,
            Some(Dialog::MessageDetails | Dialog::ReadBy | Dialog::ReactionInfo)
        ) {
            self.close_context_surface(app);
            return;
        }
        if self.model.borrow().dialog == Some(Dialog::MessageFind) {
            self.close_message_find(app);
            return;
        }
        let help_return = match self.model.borrow().dialog {
            Some(Dialog::Help) => self.help.borrow().origin.message.clone(),
            Some(Dialog::Palette) => self.help.borrow().palette_origin.message.clone(),
            Some(Dialog::RoomPicker) => self.room_picker.borrow().origin.clone(),
            _ => None,
        };
        if matches!(self.model.borrow().dialog, Some(Dialog::MessageDetails | Dialog::ReadBy)) &&
            self.message_details.borrow().target.is_some()
        {
            self.message_details.borrow_mut().shown = false;
            self.model.borrow_mut().details_open = false;
        }
        let keep_reactions =
            self.message_details.borrow().page == message_details_ui::Page::Reactions;
        let read_modal = self.model.borrow().dialog == Some(Dialog::ReadBy);
        let (read_target, restore_message) = {
            let model = self.model.borrow();
            (
                if read_modal {
                    model.read_by_target.clone()
                } else {
                    None
                },
                read_modal && model.read_by_restore_message,
            )
        };
        let invoking_control_exists = self
            .dialog_return_focus
            .borrow()
            .as_ref()
            .and_then(WeakWidget::upgrade)
            .is_some_and(|control| {
                control.is_shown() && control.is_focusable() && dialog::is_attached(app, &control)
            });
        self.clear_attachment();
        self.reset_video_viewer(app);
        self.hide_audio_panel(app);
        self.dialog_actions.borrow_mut().clear();
        self.recovery_field.update(|field| field.clear());
        {
            let mut m = self.model.borrow_mut();
            m.dialog = None;
            m.dialog_epoch += 1;
            m.direct_message = direct_message_ui::State::default();
            m.image_request = None;
            m.gallery_choices.clear();
            m.reaction_target = None;
            if !keep_reactions {
                m.reaction_info = None;
            }
            if read_modal {
                m.read_by_target = None;
                m.read_by_restore_message = false;
            }
            m.message_action_target = None;
            m.message_action_choices.clear();
        }
        self.sync_inline_image_opacity();
        self.modal.visible(false);
        if let Some(viewer) = self.viewer.borrow().as_ref() {
            viewer.root.visible(false);
            viewer.reset(app);
        }
        self.backdrop.visible(false);
        if read_modal {
            self.read_by_filter.visible(false);
            self.modal_body.clear();
            self.mount_read_by_filter(false);
            self.read_by_return_focus.borrow_mut().take();
        }
        dialog::restore_focus(app, self.dialog_return_focus.borrow_mut().take(), &self.composer);
        if !invoking_control_exists && let Some(target) = help_return {
            self.focus_message_target(app, &target);
        }
        if restore_message &&
            !invoking_control_exists &&
            let Some(target) = read_target
        {
            self.focus_message_target(app, &target);
        }
        self.clear_hidden_message_surfaces();
        if returning_image {
            self.resume_inspector_after_media(app);
        }
        let ui = self.clone();
        app.defer(move |cx| {
            ui.maybe_prompt_recovery(cx);
            ui.mark_read(cx);
        });
    }

    fn open_reactions(&self, app: &App) {
        let target = {
            let m = self.model.borrow();
            m.view.as_ref().and_then(|view| {
                m.selected_message
                    .and_then(|index| m.snapshot.messages.get(index))
                    .filter(|message| {
                        message_interaction::actions(message)
                            .contains(&message_interaction::Action::React)
                    })
                    .and_then(|message| message.id.clone())
                    .map(|event| (view.clone(), event))
            })
        };
        if let Some(target) = target {
            self.model.borrow_mut().reaction_target = Some(target);
            self.open_dialog(app, Dialog::Reaction);
        }
    }

    fn render_reactions(&self) {
        let choices = reactions::choices(&self.modal_input.value());
        self.modal_title.set_text(if choices.is_empty() {
            "No matching emoji"
        } else {
            "React to message"
        });
        self.modal_list
            .options(choices.iter().map(|choice| format!("{}  {}", choice.emoji, choice.label)))
            .select(0);
        self.model.borrow_mut().reaction_choices = choices;
    }

    fn submit_reaction(&self, app: &App) {
        let selected = {
            let m = self.model.borrow();
            m.reaction_choices
                .get(self.modal_list.selected())
                .cloned()
                .zip(m.reaction_target.clone())
        };
        let Some((choice, (view, event))) = selected else {
            return;
        };
        let valid = self.can_react_to(&view, &event);
        self.close_dialog(app);
        if valid {
            self.set_status("Adding reaction…");
            self.emit(app, Intent::React { view, event, emoji: choice.emoji });
        }
    }

    fn open_reaction_info(&self, app: &App, view: &ViewKey, event: &str, emoji: Option<String>) {
        let target = message_interaction::Target {
            view: view.clone(),
            event: event.into(),
            transaction_id: None,
        };
        if self.resolve_message_target(&target).is_none() {
            return;
        }
        let same = self.message_details.borrow().page == message_details_ui::Page::Reactions &&
            self.model.borrow().read_by_target.as_ref() == Some(&target);
        self.begin_participant_page(app, message_details_ui::Page::Reactions, &target);
        self.model.borrow_mut().reaction_info = Some((view.clone(), event.into(), emoji));
        if !same {
            self.read_by_filter.set_value("");
        }
        self.mount_participant_page(app, target);
    }

    fn render_reaction_info(&self, app: &App) {
        if self.model.borrow().read_by_in_panel && !self.model.borrow().details_open {
            return;
        }
        if !self.model.borrow().read_by_in_panel &&
            self.model.borrow().dialog != Some(Dialog::ReactionInfo)
        {
            return;
        }
        let (target, filter, panel, user_id) = {
            let model = self.model.borrow();
            (
                model.read_by_target.clone(),
                model.reaction_info.as_ref().and_then(|(_, _, emoji)| emoji.clone()),
                model.read_by_in_panel,
                model.user_id.clone(),
            )
        };
        let message = target.as_ref().and_then(|target| self.resolve_message_target(target));
        if message.is_none() {
            self.dismiss_unavailable_participants(app);
            return;
        }
        let body = if panel {
            &self.details_body
        } else {
            &self.modal_body
        };
        let position = body.scroll_position();
        let had_focus = body.is_focused();
        let had_control_focus = body.children().iter().any(|control| control.is_focused());
        body.clear().content_gap(0);
        if panel {
            body.add(&Text::new(app, "Reactions").bold().shrink(0.0));
        }
        let ui = self.clone();
        let back = components::action_text(app, "Back · b", ActionRole::Secondary, move |cx| {
            ui.return_from_readers(cx)
        });
        self.bind_details_control(&back);
        body.add(&back);
        let query = self.read_by_filter.value().trim().to_lowercase();
        let mut shown = 0;
        if let Some((_, message)) = message {
            for reaction in reaction_items(&message)
                .into_iter()
                .filter(|reaction| filter.as_ref().is_none_or(|emoji| emoji == &reaction.emoji))
            {
                let users: Vec<_> = reaction
                    .users
                    .iter()
                    .filter(|user| {
                        query.is_empty() ||
                            reaction.emoji.contains(&query) ||
                            user.display_name.to_lowercase().contains(&query) ||
                            user.user_id.to_lowercase().contains(&query)
                    })
                    .collect();
                if !query.is_empty() && users.is_empty() && !reaction.emoji.contains(&query) {
                    continue;
                }
                shown += 1;
                let group = View::new(app).shrink(0.0);
                group.add(
                    &Text::new(
                        app,
                        format!(
                            "{}  {}{}",
                            if reaction.emoji.starts_with("mxc://") {
                                "Custom emoji"
                            } else {
                                &reaction.emoji
                            },
                            reaction.count,
                            if reaction.own { " · includes you" } else { "" }
                        ),
                    )
                    .bold()
                    .fg(app.theme().accent)
                    .wrap(WrapMode::Word)
                    .shrink(0.0),
                );
                for user in users {
                    group.add(
                        &Text::new(
                            app,
                            format!(
                                "{}{}\n{}",
                                user.display_name,
                                if user.user_id == user_id && user.display_name != "You" {
                                    " (you)"
                                } else {
                                    ""
                                },
                                user.user_id
                            ),
                        )
                        .wrap(WrapMode::Word)
                        .selectable(true)
                        .shrink(0.0),
                    );
                }
                if reaction.users.len() < reaction.count {
                    group.add(
                        &Text::new(app, "Some participant details are not loaded yet.")
                            .fg(app.theme().muted)
                            .wrap(WrapMode::Word)
                            .shrink(0.0),
                    );
                }
                body.add(&group);
            }
        }
        if shown == 0 {
            body.add(
                &Text::new(
                    app,
                    if query.is_empty() {
                        "No reactions yet."
                    } else {
                        "No matching reactions."
                    },
                )
                .fg(app.theme().muted)
                .wrap(WrapMode::Word)
                .shrink(0.0),
            );
        }
        if !panel {
            self.rebuild_participant_controls();
        }
        body.scroll_to(position.0, position.1);
        if had_control_focus {
            if let Some(control) =
                body.children().into_iter().find(|control| control.is_focusable())
            {
                control.focus();
            }
        } else if had_focus {
            body.focus();
        }
    }

    fn render_palette(&self, app: &App) {
        let query = self.modal_input.value().to_lowercase();
        let origin = self.help.borrow().palette_origin.clone();
        if self.model.borrow().preference_picker {
            self.modal_title.set_text("Switch preference profile…");
            self.modal_input.placeholder("Search preference profiles…");
            let entries: Vec<_> = super::preference_profiles::entries()
                .into_iter()
                .filter(|(id, label, _)| {
                    format!("{id} {label}").to_lowercase().contains(query.trim())
                })
                .collect();
            self.modal_list.options(entries.iter().map(|(_, label, active)| {
                if *active {
                    format!("{label} · Active")
                } else {
                    label.clone()
                }
            }));
            let mut model = self.model.borrow_mut();
            model.palette_actions = entries
                .into_iter()
                .map(|(id, _, _)| Action::PreferenceProfile(id))
                .collect();
            model.palette_query = query;
            return;
        }
        self.modal_title.set_text("Command palette");
        let selected_message = origin
            .message
            .as_ref()
            .and_then(|target| self.resolve_message_target(target))
            .map(|(_, message)| message);
        let disclosure_message = self
            .rich_messages
            .borrow()
            .palette_target
            .as_ref()
            .and_then(|target| self.resolve_message_target(target))
            .map(|(_, message)| message);
        let m = self.model.borrow();
        let previous = (m.palette_query == query)
            .then(|| m.palette_actions.get(self.modal_list.selected()).cloned())
            .flatten();
        let context = commands::Context {
            focus: origin.context,
            rooms: &m.snapshot.rooms,
            view: m.view.as_ref(),
            selected: if origin.context == commands::HelpContext::Message {
                selected_message.as_ref()
            } else {
                None
            },
            selected_revealed: disclosure_message
                .as_ref()
                .or(selected_message.as_ref())
                .is_some_and(|message| self.spoilers_revealed(message)),
            disclosure: disclosure_message.as_ref(),
            can_load_newer: m.snapshot.history_is_historical,
            can_load_older: m.snapshot.can_load_more,
            session_expired: m.connection_status == ConnectionStatus::SessionExpired,
        };
        let mut entries = if query.trim().is_empty() {
            commands::palette(context, "")
        } else {
            commands::commands(context)
                .into_iter()
                .filter(|entry| entry.palette)
                .collect()
        };
        drop(m);
        if origin.context == commands::HelpContext::Composer {
            entries.extend(self.custom_commands());
        }
        self.navigation_effective(&origin.interaction);
        let bindings = super::keyboard_surfaces::query_winners(&origin.interaction);
        // Captured entity actions remain discoverable after their live target vanishes.
        if origin.context == commands::HelpContext::Message && origin.message.is_some() {
            for command in commands::registered_commands().into_iter().filter(|command| {
                command.palette &&
                    command.id.starts_with("message.") &&
                    (!query.trim().is_empty() ||
                        matches!(
                            command.action,
                            Action::Inspect | Action::Original | Action::MessageActions
                        ))
            }) {
                if !entries.iter().any(|entry| entry.id == command.id) {
                    entries.push(command);
                }
            }
        }
        let words: Vec<_> = query.split_whitespace().collect();
        entries.retain(|entry| {
            let keys = bindings
                .iter()
                .filter(|rule| rule.action.as_deref() == Some(&entry.id))
                .map(|rule| format!("{} {}", rule.key, keyboard_client::binding_label(&rule.key)))
                .collect::<Vec<_>>()
                .join(" ");
            let haystack = format!(
                "{} {} {} {} {}",
                entry.id, entry.title, entry.description, entry.group, keys
            )
            .to_lowercase();
            words.iter().all(|word| haystack.contains(word))
        });
        if !query.trim().is_empty() {
            entries.sort_by_key(|entry| {
                let title = entry.title.to_lowercase();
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
        let selected = previous
            .and_then(|action| entries.iter().position(|entry| entry.action == action))
            .unwrap_or(0);
        let mut m = self.model.borrow_mut();
        m.palette_actions = entries.iter().map(|entry| entry.action.clone()).collect();
        m.palette_query = query;
        drop(m);
        self.modal_list
            .options(entries.into_iter().map(|entry| {
                let shortcut = bindings
                    .iter()
                    .filter(|rule| rule.action.as_deref() == Some(&entry.id))
                    .map(|rule| keyboard_client::binding_label(&rule.key))
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>()
                    .join(" / ");
                let title = if let Some(reason) =
                    self.foundation_action_availability(app, &entry.id, &origin)
                {
                    format!("{} · {}", entry.title, reason)
                } else {
                    entry.title
                };
                quick_picker_ui::option_label(
                    &title,
                    (!shortcut.is_empty()).then_some(shortcut.as_str()),
                    app.size().0,
                )
            }))
            .select(selected);
        self.finish_quick_picker(app, "No matching commands");
    }

    fn custom_commands(&self) -> Vec<commands::Command> {
        self.foundation
            .borrow()
            .custom_actions
            .as_ref()
            .map(|runtime| commands::custom_commands(&runtime.definitions()))
            .unwrap_or_default()
    }

    /// Discovery keeps its original composer identity while its query owns live focus.
    fn custom_action_origin_availability(
        &self,
        app: &App,
        origin: &help_ui::Origin,
    ) -> Result<(), String> {
        if origin.context != commands::HelpContext::Composer ||
            !origin.interaction.path.iter().any(|part| part == "composer") ||
            origin
                .focus
                .as_ref()
                .and_then(WeakWidget::upgrade)
                .is_none_or(|focus| focus.id() != self.composer.id()) ||
            origin.interaction.instance as u32 != self.composer.id()
        {
            return Err("Focus the message composer before invoking this action.".into());
        }
        if !dialog::is_attached(app, &self.header) ||
            !dialog::is_attached(app, &self.composer) ||
            !self.composer.is_shown() ||
            !self.composer.is_focusable()
        {
            return Err("The originating composer is no longer available.".into());
        }
        let current = self.keyboard_interaction(app);
        if origin.interaction.app_instance != current.app_instance ||
            origin.interaction.session != current.session ||
            !origin.interaction.facts.contains(&format!(
                "client.instance:{}",
                self.foundation.borrow().client_session
            )) ||
            self.model.borrow().view.is_none() ||
            self.model.borrow().connection_status == ConnectionStatus::SessionExpired
        {
            return Err("The originating conversation is no longer available.".into());
        }
        let pinned = self
            .foundation
            .borrow()
            .custom_actions
            .clone()
            .ok_or("Lua actions are not available.")?;
        if super::preference_profiles::action_runtime()
            .is_none_or(|active| !Rc::ptr_eq(&pinned, &active))
        {
            return Err("The action configuration has changed. Reopen the client.".into());
        }
        Ok(())
    }

    fn execute_custom_action(
        &self,
        app: &App,
        id: &str,
        argument: &crate::frontend::keyboard::Argument,
        origin: &help_ui::Origin,
    ) {
        if let Err(reason) = self.custom_action_origin_availability(app, origin) {
            self.set_status(reason);
            return;
        }
        let runtime = self
            .foundation
            .borrow()
            .custom_actions
            .clone()
            .expect("availability checked action runtime");
        let effects = match runtime.invoke(id, argument) {
            Ok(effects) => effects,
            Err(reason) => {
                self.set_status(reason);
                return;
            },
        };
        // No mutation occurs until every Lua operation has returned successfully.
        if let Err(reason) = self.custom_action_origin_availability(app, origin) {
            self.set_status(reason);
            return;
        }
        let mut text = String::new();
        for effect in effects {
            match effect {
                crate::lua_actions::Effect::ComposerInsert(insert) => text.push_str(&insert),
            }
        }
        if !text.is_empty() {
            self.composer.insert(&text);
            self.model.borrow_mut().draft.text = self.composer.text();
            self.update_mentions(app);
        }
        self.set_status("Custom action completed.");
    }

    fn execute_action(&self, app: &App, action: Action) {
        if let Some(local) = commands::message_action(&action) {
            if let Some(target) = self.invoking_message_target(app) {
                self.execute_message_action(app, &target, local);
            } else {
                self.set_status("Choose a message before invoking this action.");
            }
            return;
        }
        match action {
            Action::Custom { id, argument } => {
                let origin = self.help_origin(app);
                self.execute_custom_action(app, &id, &argument, &origin);
            },
            Action::PaneLeft | Action::PaneDown | Action::PaneUp | Action::PaneRight => {
                self.focus_pane(app, &action)
            },
            Action::Reply |
            Action::Thread |
            Action::Edit |
            Action::Copy |
            Action::Download |
            Action::OpenLink => {
                if let Some(target) = self.invoking_message_target(app) &&
                    let Some(local) = commands::message_action(&action)
                {
                    self.execute_message_action(app, &target, local);
                }
            },
            Action::Palette => {
                self.model.borrow_mut().preference_picker = false;
                self.open_dialog(app, Dialog::Palette);
            },
            Action::PreferenceProfiles => {
                self.model.borrow_mut().preference_picker = true;
                self.open_dialog(app, Dialog::Palette);
            },
            Action::PreferenceProfile(id) => {
                match super::preference_profiles::switch(&id) {
                    Ok(label) => {
                        self.retheme(app);
                        self.set_status(format!("Preference profile: {label}"));
                        self.emit(app, Intent::RefreshPreferences);
                    },
                    Err(reason) => self.set_status(reason),
                }
            },
            Action::RoomPicker => self.open_room_picker(app),
            Action::SpacePicker => self.open_space_picker(app),
            Action::FocusToggle => {
                if self.rooms.is_focused() || self.room_filter.is_focused() {
                    self.composer.focus();
                } else {
                    self.focus_rooms(app);
                }
            },
            Action::ToggleSidebar => self.toggle_sidebar(app),
            Action::ToggleDetails => self.toggle_context_panel(app),
            Action::PreviousRoom => self.adjacent_room(app, -1),
            Action::NextRoom => self.adjacent_room(app, 1),
            Action::PreviousUnreadRoom => {
                self.adjacent_unread_room(app, super::unread_rooms::Direction::Previous)
            },
            Action::NextUnreadRoom => {
                self.adjacent_unread_room(app, super::unread_rooms::Direction::Next)
            },
            Action::PageUp => {
                self.record_history_scroll_delta(-f64::from(self.timeline.viewport_rect().height));
                self.timeline
                    .scroll_by(0.0, -f64::from(self.timeline.viewport_rect().height));
                self.arm_history_scroll(app, HistoryDirection::Older);
            },
            Action::PageDown => {
                self.record_history_scroll_delta(f64::from(self.timeline.viewport_rect().height));
                self.timeline
                    .scroll_by(0.0, f64::from(self.timeline.viewport_rect().height));
                self.arm_history_scroll(app, HistoryDirection::Newer);
            },
            Action::Latest => self.jump_to_latest(app),
            Action::LoadOlder => self.load_earlier_messages(app),
            Action::LoadNewer => {
                let view = self.model.borrow().view.clone();
                if let Some(view) = view {
                    self.emit(app, Intent::LoadNewer(view));
                }
            },
            Action::Accounts => self.open_accounts(app),
            Action::SignIn => self.sign_in_again(app),
            Action::Audio => {
                let selected = {
                    let model = self.model.borrow();
                    model.view.clone().zip(
                        model
                            .selected_message
                            .and_then(|index| model.snapshot.messages.get(index))
                            .and_then(|message| message.id.clone()),
                    )
                };
                if let Some((view, event)) = selected {
                    self.play_inline_audio(app, &view, &event, None);
                }
            },
            Action::Image | Action::Video => self.open_selected_media(app),
            Action::RetryQueued | Action::CancelQueued => {
                let selected = {
                    let model = self.model.borrow();
                    model.view.clone().zip(
                        model
                            .selected_message
                            .and_then(|index| model.snapshot.messages.get(index))
                            .cloned(),
                    )
                };
                if let Some((view, message)) = selected {
                    self.queue_message_action(app, &view, &message, action == Action::RetryQueued);
                }
            },
            Action::RevealSpoilers | Action::HideSpoilers => {
                let (target, expected, was_revealed, inspector) = {
                    let state = self.rich_messages.borrow();
                    (
                        state.palette_target.clone(),
                        state.palette_revision,
                        state.palette_revealed,
                        state.palette_inspector,
                    )
                };
                if let Some(target) = target &&
                    let Some((_, message)) = self.resolve_message_target(&target)
                {
                    if let Some(rich) = &message.rich_body &&
                        expected == Some(rich.revision) &&
                        self.spoilers_revealed(&message) == was_revealed &&
                        was_revealed == matches!(action, Action::HideSpoilers)
                    {
                        self.toggle_spoilers(app, &target, rich.revision);
                    }
                    if inspector {
                        self.inspect_message(app, target);
                    }
                }
            },
            Action::Inspect => self.inspect_selected_message(app),
            Action::Original => {
                if let Some(target) = self.selected_message_target() {
                    self.follow_original(app, &target);
                }
            },
            Action::ReferenceBack => self.back_to_reference(app),
            Action::React => self.open_reactions(app),
            Action::MessageActions => {
                if let Some(target) = self.invoking_message_target(app) {
                    self.open_message_actions(app, target);
                } else {
                    self.set_status("Choose a message before opening its actions.");
                }
            },
            Action::ReactionInfo => {
                let target = {
                    let m = self.model.borrow();
                    m.view.clone().zip(
                        m.selected_message
                            .and_then(|index| m.snapshot.messages.get(index))
                            .and_then(|message| message.id.clone()),
                    )
                };
                if let Some((view, event)) = target {
                    self.open_reaction_info(app, &view, &event, None);
                }
            },
            Action::ReadBy => self.open_selected_read_by(app),
            Action::Rooms => self.focus_rooms(app),
            Action::Messages => self.focus_messages(app),
            Action::Favorite => self.toggle_favorite(app),
            Action::Room(room) => {
                if self
                    .model
                    .borrow()
                    .snapshot
                    .rooms
                    .iter()
                    .any(|candidate| candidate.id == room)
                {
                    self.select_view(app, ViewKey { room, thread: None });
                } else {
                    self.set_status("That room is no longer available in this account.");
                }
            },
            Action::Compose => {
                self.composer.focus();
            },
            Action::Send => self.send(app),
            Action::FocusRight => self.focus_details(app),
            Action::Search => self.open_search(app),
            Action::Members => {
                if !self.model.borrow().details_open ||
                    self.model.borrow().read_by_in_panel ||
                    self.message_details.borrow().target.is_some()
                {
                    self.toggle_details(app);
                }
                self.focus_details(app);
            },
            Action::Join => self.open_dialog(app, Dialog::Join),
            Action::DirectMessage => self.open_dialog(app, Dialog::DirectMessage),
            Action::Upload => {
                if let Some(problem) = self.attachment_target_problem() {
                    self.set_status(problem);
                } else {
                    self.open_dialog(app, Dialog::Upload);
                }
            },
            Action::Verify => self.open_dialog(app, Dialog::Verification),
            Action::Recovery => {
                self.open_dialog(app, Dialog::Recovery);
                self.emit(app, Intent::CheckRecovery);
            },
            Action::Logout => self.open_dialog(app, Dialog::Logout),
            Action::Help => self.open_contextual_help(app),
            Action::NotificationSettings => {
                if let Err(error) = super::notification_permission::open_settings() {
                    self.set_status(error);
                }
            },
            Action::Quit => {
                self.release_audio(app);
                app.quit();
            },
            Action::Appearance(value) => {
                if let Err(reason) = super::preference_profiles::remember_appearance(value) {
                    self.set_status(reason);
                    return;
                }
                self.model.borrow_mut().appearance = value;
                self.retheme(app);
                self.set_status(format!("Appearance: {}", value.label()));
            },
        }
    }

    fn submit_dialog(&self, app: &App) {
        let dialog = self.model.borrow().dialog;
        match dialog {
            Some(Dialog::Palette) => {
                // Native editor change notifications can trail a pasted query. Resolve the
                // current field value at activation, never a previously painted default.
                self.render_palette(app);
                let action = self
                    .model
                    .borrow()
                    .palette_actions
                    .get(self.modal_list.selected())
                    .cloned();
                let Some(action) = action else {
                    return;
                };
                let help_origin =
                    (action == Action::Help).then(|| self.help.borrow().palette_origin.clone());
                let local = commands::message_action(&action);
                let origin = self.help.borrow().palette_origin.clone();
                self.close_dialog(app);
                let independent = matches!(
                    action,
                    Action::Help |
                        Action::PreferenceProfiles |
                        Action::PreferenceProfile(_) |
                        Action::Quit |
                        Action::NotificationSettings |
                        Action::Appearance(_) |
                        Action::Accounts |
                        Action::SignIn |
                        Action::Logout
                );
                if !independent &&
                    origin.interaction.session != self.keyboard_interaction(app).session
                {
                    self.set_status("The originating conversation is no longer available.");
                    return;
                }
                if let Some(local) = local {
                    if origin.interaction.session != self.keyboard_interaction(app).session {
                        self.set_status("The originating conversation is no longer available.");
                    } else if let Some(target) = origin.message {
                        if self.keyboard_message_revision(&target) != origin.message_revision {
                            self.set_status("That message changed. Open its actions again.");
                        } else {
                            self.execute_message_action(app, &target, local);
                        }
                    } else {
                        self.set_status("The originating message is no longer available.");
                    }
                } else if let Some(origin) = help_origin {
                    self.open_help_with_origin(app, origin);
                } else if let Action::Custom { id, argument } = action {
                    self.execute_custom_action(app, &id, &argument, &origin);
                } else {
                    self.execute_action(app, action);
                }
            },
            Some(Dialog::RoomPicker) => self.submit_room_picker(app),
            Some(Dialog::Links) => self.submit_message_link(app),
            Some(Dialog::Gallery) => {
                let selected = self
                    .model
                    .borrow()
                    .gallery_choices
                    .get(self.modal_list.selected())
                    .cloned();
                if let Some((target, _, _)) = selected {
                    self.open_target_image(app, &target);
                }
            },
            Some(Dialog::Recovery) => self.submit_recovery(app),
            Some(Dialog::Reaction) => self.submit_reaction(app),
            Some(Dialog::MessageActions) => self.submit_message_action(app),
            Some(Dialog::Logout) => self.submit_logout(app),
            Some(Dialog::Join) => {
                let value = self.modal_input.value();
                if !value.trim().is_empty() {
                    self.emit(app, Intent::Join(value.trim().into()));
                    self.close_dialog(app);
                }
            },
            Some(Dialog::DirectMessage) => self.submit_direct_message(app),
            Some(Dialog::Upload) => self.submit_attachment(app),
            _ => {},
        }
    }

    pub fn enable_recovery_prompt(&self) {
        self.model.borrow_mut().recovery_prompt_enabled = true;
    }

    fn maybe_prompt_recovery(&self, app: &App) {
        let should_prompt = {
            let m = self.model.borrow();
            m.recovery_prompt_enabled &&
                !m.recovery_prompted &&
                m.recovery_status == RecoveryStatus::Needed &&
                m.dialog.is_none()
        };
        if should_prompt {
            self.open_dialog(app, Dialog::Recovery);
        }
    }

    fn dialog_primary(
        &self,
        app: &App,
        label: &str,
        action: impl Fn(&mut Cx<'_>) + 'static,
    ) -> Text {
        self.dialog_action(app, label, ActionRole::Primary, action)
    }

    fn dialog_secondary(
        &self,
        app: &App,
        label: &str,
        action: impl Fn(&mut Cx<'_>) + 'static,
    ) -> Text {
        self.dialog_action(app, label, ActionRole::Secondary, action)
    }

    fn dialog_action(
        &self,
        app: &App,
        label: &str,
        role: ActionRole,
        action: impl Fn(&mut Cx<'_>) + 'static,
    ) -> Text {
        let control = components::action_text(app, label, role, action);
        self.register_dialog_action(app, &control, role);
        control
    }

    fn render_recovery(&self, app: &App) {
        self.dialog_actions.borrow_mut().clear();
        self.modal_body.clear().content_gap(1).content_padding(0);
        self.modal_buttons.height(1);
        self.responsive(app);
        self.modal_buttons.clear();
        self.dialog_controls.borrow_mut().clear();
        let (status, busy, feedback) = {
            let m = self.model.borrow();
            (m.recovery_status.clone(), m.recovery_busy, m.recovery_feedback.clone())
        };
        self.recovery_enabled.set(!busy);
        let explanation = if busy {
            "Restoring encrypted history…"
        } else {
            match &status {
                RecoveryStatus::Checking => "Checking your encrypted history…",
                RecoveryStatus::Ready => {
                    "Your encryption keys are already available on this device. You can restore them again if needed."
                },
                RecoveryStatus::Needed => {
                    "Restore older encrypted messages with your Matrix recovery key."
                },
                RecoveryStatus::NotConfigured => {
                    "Recovery is not configured for this account. You can verify with another signed-in device."
                },
                RecoveryStatus::Unavailable(_) => {
                    "Could not check your encrypted-history backup. Try again or verify with another device."
                },
            }
        };
        self.modal_body.add(&Text::new(app, explanation).fg(app.theme().muted));
        if let Some(feedback) = feedback {
            self.modal_body.add(&Text::new(app, feedback).fg(app.theme().foreground));
        }
        let can_restore = matches!(status, RecoveryStatus::Needed | RecoveryStatus::Ready) && !busy;
        if can_restore {
            let field = View::new(app)
                .height(3)
                .border(BorderStyle::Rounded)
                .title(" Recovery key ")
                .padding_x(1)
                .highlight_focus()
                .border_color(app.theme().border)
                .focus_border_color(app.theme().focus)
                .child(&self.recovery_field);
            self.modal_body.add(&field);
            self.dialog_controls.borrow_mut().push(self.recovery_field.as_any());
        }
        if !busy && status != RecoveryStatus::Ready {
            self.modal_body
                .add(&self.dialog_button(app, "Verify with another device", {
                    let ui = self.clone();
                    move |cx| {
                        ui.open_dialog(cx, Dialog::Verification);
                        ui.emit(cx, Intent::RequestVerification);
                    }
                }));
        }
        if can_restore {
            self.modal_buttons.add(&self.dialog_primary(app, "Restore", {
                let ui = self.clone();
                move |cx| ui.submit_recovery(cx)
            }));
        } else if !busy &&
            matches!(status, RecoveryStatus::Unavailable(_) | RecoveryStatus::Checking)
        {
            self.modal_buttons.add(&self.dialog_primary(app, "Try again", {
                let ui = self.clone();
                move |cx| {
                    ui.model.borrow_mut().recovery_status = RecoveryStatus::Checking;
                    ui.render_recovery(cx);
                    ui.emit(cx, Intent::CheckRecovery);
                }
            }));
        }
        self.modal_buttons.add(&self.dialog_secondary(
            app,
            if status == RecoveryStatus::Ready {
                "Done"
            } else {
                "Skip for now"
            },
            {
                let ui = self.clone();
                move |cx| ui.close_dialog(cx)
            },
        ));
        self.compact_dialog_footer(app, self.model.borrow().dialog, app.size().0);
        self.modal_body.focusable(true);
        self.dialog_controls.borrow_mut().push(self.modal_body.as_any());
        if can_restore {
            self.recovery_field.focus();
        } else if let Some(control) = self.dialog_controls.borrow().first() {
            control.focus();
        }
    }

    fn submit_recovery(&self, app: &App) {
        if self.model.borrow().recovery_busy ||
            !matches!(
                self.model.borrow().recovery_status,
                RecoveryStatus::Needed | RecoveryStatus::Ready
            )
        {
            return;
        }
        let key = self.recovery_field.update(|field| field.secret.take());
        if key.trim().is_empty() {
            use zeroize::Zeroize;
            let mut key = key;
            key.zeroize();
            self.model.borrow_mut().recovery_feedback = Some("Enter your recovery key.".into());
            self.render_recovery(app);
            return;
        }
        {
            let mut m = self.model.borrow_mut();
            m.recovery_busy = true;
            m.recovery_owner = Some(m.dialog_epoch);
            m.recovery_feedback = None;
        }
        self.render_recovery(app);
        self.emit(app, Intent::Recover(RecoveryKey::new(key)));
    }

    fn render_logout(&self, app: &App) {
        self.dialog_actions.borrow_mut().clear();
        self.modal_body.clear().content_gap(1).content_padding(0);
        self.modal_buttons.height(1);
        self.responsive(app);
        self.modal_buttons.clear();
        self.dialog_controls.borrow_mut().clear();
        let m = self.model.borrow();
        self.modal_body.add(&Text::new(app, "Log out of this account on this device? Your other accounts and local encryption data will be kept.").fg(app.theme().muted));
        if let Some(message) = &m.logout_feedback {
            self.modal_body.add(&Text::new(app, message));
        }
        if m.logout_busy {
            self.modal_body.add(&Text::new(app, "Logging out…"));
        } else {
            self.modal_buttons
                .add(&self.dialog_action(app, "Log out", ActionRole::Destructive, {
                    let ui = self.clone();
                    move |cx| ui.submit_logout(cx)
                }));
        }
        self.modal_buttons.add(&self.dialog_secondary(
            app,
            if m.logout_busy { "Close" } else { "Cancel" },
            {
                let ui = self.clone();
                move |cx| ui.close_dialog(cx)
            },
        ));
        self.compact_dialog_footer(app, self.model.borrow().dialog, app.size().0);
        self.modal_body.focusable(true);
        self.dialog_controls.borrow_mut().push(self.modal_body.as_any());
        if let Some(control) = self.dialog_controls.borrow().first() {
            control.focus();
        }
    }

    fn submit_logout(&self, app: &App) {
        {
            let mut m = self.model.borrow_mut();
            if m.logout_busy {
                return;
            }
            if !m.pending.is_empty() {
                m.logout_feedback =
                    Some("Wait for your message to queue before logging out.".into());
                drop(m);
                self.render_logout(app);
                return;
            }
            m.logout_busy = true;
            m.logout_feedback = None;
        }
        self.render_logout(app);
        self.emit(app, Intent::Logout);
    }

    fn render_verifications(&self, app: &App) {
        self.modal_body.clear();
        self.dialog_controls.borrow_mut().clear();
        for control in self.modal_buttons.children() {
            self.dialog_controls.borrow_mut().push(control);
        }
        let (warnings, requests) = {
            let model = self.model.borrow();
            (model.trust_warnings.clone(), model.snapshot.verifications.clone())
        };
        if !warnings.is_empty() {
            self.modal_body.add(
                &Text::new(app, "Identity changed · verify before trusting.")
                    .fg(app.theme().error)
                    .height(1)
                    .truncate(true),
            );
            for warning in &warnings {
                let label = if warning.own {
                    "Your account".to_owned()
                } else if warning.display_name.trim().is_empty() {
                    warning.user_id.clone()
                } else {
                    warning.display_name.clone()
                };
                let ui = self.clone();
                let target = warning.clone();
                let verify = self.dialog_button(app, &format!("Verify {label}"), move |cx| {
                    if ui.model.borrow().connection_status == ConnectionStatus::SessionExpired {
                        ui.set_status("Sign in again before requesting verification.");
                        return;
                    }
                    ui.emit(
                        cx,
                        if target.own {
                            Intent::RequestVerification
                        } else {
                            Intent::RequestUserVerification(target.user_id.clone())
                        },
                    );
                });
                self.modal_body.add(
                    &View::new(app)
                        .row()
                        .gap(1)
                        .align_items(Align::Center)
                        .child(&verify.max_width(28).truncate(true).shrink(1.0))
                        .child(
                            &Text::new(app, &warning.user_id)
                                .fg(app.theme().muted)
                                .height(1)
                                .truncate(true)
                                .min_width(0)
                                .grow(1.0),
                        ),
                );
            }
        }
        if requests.iter().any(|request| request.can_confirm) {
            self.modal_body.add(
                &Text::new(app, "Only confirm when every emoji matches your other device.")
                    .fg(app.theme().muted),
            );
        } else if requests.is_empty() && warnings.is_empty() {
            self.modal_body.add(&Text::new(app,
                "No verification requests. Request verification from another signed-in device, or use the button below."
            ).fg(app.theme().muted));
        }
        for request in requests {
            self.modal_body.add(&Text::new(app, &request.label).bold());
            self.modal_body.add(&Text::new(app, &request.detail));
            let row = View::new(app).row().flex_wrap(Wrap::Wrap).gap(1);
            let actions = if request.can_confirm {
                vec![
                    ("They match", VerifyAction::Confirm),
                    ("Mismatch", VerifyAction::Mismatch),
                ]
            } else if request.can_accept {
                vec![("Accept", VerifyAction::Accept)]
            } else {
                vec![("Start emoji", VerifyAction::Emoji)]
            };
            for (label, action) in actions {
                let ui = self.clone();
                let id = request.id.clone();
                row.add(&self.dialog_button(app, label, move |cx| {
                    ui.emit(cx, Intent::Verify { id: id.clone(), action: action.clone() })
                }));
            }
            let ui = self.clone();
            let id = request.id;
            row.add(&self.dialog_button(app, "Cancel", move |cx| {
                ui.emit(cx, Intent::Verify { id: id.clone(), action: VerifyAction::Cancel })
            }));
            self.modal_body.add(&row);
        }
        self.modal_body.add(&self.dialog_button(app, "Request verification", {
            let ui = self.clone();
            move |cx| ui.emit(cx, Intent::RequestVerification)
        }));
        self.compact_dialog_footer(app, self.model.borrow().dialog, app.size().0);
    }

    fn restyle_actions(&self, app: &App) {
        for button in self.chrome_buttons.borrow().iter() {
            components::restyle_action(app, button, ActionRole::Secondary);
        }
        for (control, role, _) in self.dialog_actions.borrow().iter() {
            components::restyle_action(app, control, *role);
        }
    }

    fn retheme(&self, app: &App) {
        appearance::apply(app, self.model.borrow().appearance);
        let theme = app.theme();
        self.refresh_inline_audio(app);
        if let Some(viewer) = self.audio_viewer.borrow().as_ref() {
            viewer.retheme(app);
        }
        if let Some(viewer) = self.video_viewer.borrow().as_ref() {
            viewer.retheme(app);
        }
        self.sidebar.border_color(theme.border).bg(theme.background);
        self.scope_empty.fg(theme.muted);
        self.refresh_space_navigation(app);
        self.details.border_color(theme.border).bg(theme.background);
        self.modal.bg(overlay_color(app)).border_color(theme.border);
        self.backdrop.bg(
            if matches!(self.model.borrow().dialog, Some(Dialog::Palette | Dialog::RoomPicker)) {
                Color::TRANSPARENT
            } else {
                backdrop_color(app)
            },
        );
        self.composer_frame
            .border_color(theme.border)
            .focus_border_color(theme.accent);
        self.composer
            .colors(theme.foreground, Color::TRANSPARENT)
            .focused_colors(theme.foreground, Color::TRANSPARENT)
            .cursor_color(theme.cursor);
        for input in [
            &self.room_filter,
            &self.search,
            &self.modal_input,
            &self.read_by_filter,
        ] {
            input
                .colors(theme.foreground, theme.input_bg)
                .focused_colors(theme.foreground, theme.input_focused_bg)
                .cursor_color(theme.cursor);
        }
        for select in [&self.modal_list, &self.mention_list] {
            components::style_list(app, select);
        }
        components::restyle_action(app, &self.read_by_close, ActionRole::Secondary);
        components::restyle_action(app, &self.latest_button, ActionRole::Secondary);
        self.heading.fg(theme.foreground);
        self.brand.fg(theme.accent);
        self.favorite_button.fg(theme.accent);
        components::restyle_compact_action(app, &self.footer_hint);
        components::restyle_compact_action(app, &self.quick_prompt);
        self.render_connection(app);
        self.topic.fg(theme.muted);
        self.typing.fg(theme.muted);
        self.status.fg(theme.muted);
        self.context.fg(theme.muted);
        self.composer_title.fg(theme.muted);
        self.modal_title.fg(theme.foreground);
        self.recovery_field.update(|field| field.theme = theme);
        self.restyle_actions(app);
        self.render_safety(app);
        for (text, accent) in self.chrome_labels.borrow().iter() {
            text.fg(if *accent { theme.accent } else { theme.muted });
        }
        self.apply_sidebar_theme(app);
        self.render_timeline(app);
        self.render_details(app);
        let dialog = self.model.borrow().dialog;
        match dialog {
            Some(Dialog::Verification) => self.render_verifications(app),
            Some(Dialog::Recovery) => self.render_recovery(app),
            Some(Dialog::Logout) => self.render_logout(app),
            Some(Dialog::ReactionInfo) => self.render_reaction_info(app),
            Some(Dialog::ReadBy) => self.render_read_by(app),
            Some(Dialog::Upload) => self.render_attachment(app),
            _ => {},
        }
    }
}

fn overlay_color(app: &App) -> Color {
    let theme = app.theme();
    if theme.surface.a != 0 {
        return theme.surface;
    }
    // Opaque overlays need RGB here: native composition/output can materialize a
    // terminal-default background as black even with a correct fallback snapshot.
    app.palette()
        .and_then(|palette| palette.background)
        .map(|background| Color::rgb(background.r, background.g, background.b))
        .unwrap_or(Color::DEFAULT_BACKGROUND)
}

fn backdrop_color(app: &App) -> Color {
    // Default terminal colors cannot safely participate in native alpha blending.
    // Preserve the terminal canvas in Auto; explicit themes have known RGB colors.
    if app.theme().foreground.intent() == opentui::style::Intent::Default {
        Color::TRANSPARENT
    } else {
        Color::rgba(0, 0, 0, 100)
    }
}

fn reaction_label(key: &str) -> &str {
    if key.starts_with("mxc://") {
        "Custom emoji"
    } else {
        key
    }
}

fn reaction_items(message: &MessageItem) -> Vec<ReactionItem> {
    let mut details = message.reaction_details.clone();
    for (emoji, count) in &message.reactions {
        if !details.iter().any(|reaction| &reaction.emoji == emoji) {
            details.push(ReactionItem {
                emoji: emoji.clone(),
                count: *count,
                ..Default::default()
            });
        }
    }
    details.retain(|reaction| reaction.count > 0);
    details
}

fn update_own_reaction(message: &mut MessageItem, user: &MemberItem, emoji: &str, own: bool) {
    let mut details = reaction_items(message);
    if let Some(reaction) = details.iter_mut().find(|reaction| reaction.emoji == emoji) {
        if reaction.own != own {
            reaction.count = if own {
                reaction.count.saturating_add(1)
            } else {
                reaction.count.saturating_sub(1)
            };
        }
        reaction.own = own;
        reaction.users.retain(|member| member.user_id != user.user_id);
        if own {
            reaction.users.push(user.clone());
        }
    } else if own {
        details.push(ReactionItem {
            emoji: emoji.into(),
            count: 1,
            own: true,
            users: vec![user.clone()],
        });
    }
    details.retain(|reaction| reaction.count > 0);
    message.reactions = details
        .iter()
        .map(|reaction| (reaction.emoji.clone(), reaction.count))
        .collect();
    message.reaction_details = details;
}

fn image_error(error: &str) -> &str {
    match error {
        "Image is too large to preview. Download it to view the original." |
        "Image dimensions are too large to preview." |
        "Image is empty or too large to preview." |
        "Image preview exceeds the display limit." |
        "Could not read this image." |
        "Could not decode this image." |
        "Could not prepare this image for preview." |
        "Could not display this image." |
        "Image download timed out. Try again." |
        "Could not download or decrypt this image. Try again or download the attachment." => error,
        _ => "Could not load this image. Retry or download the attachment.",
    }
}

#[cfg(test)]
#[path = "interaction_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "navigation_tests.rs"]
mod navigation_tests;

#[cfg(test)]
#[path = "emoji_completion_ui_tests.rs"]
mod emoji_completion_ui_tests;

#[cfg(test)]
#[path = "preview_tests.rs"]
mod preview_tests;

#[cfg(test)]
#[path = "expanded_image_tests.rs"]
mod expanded_image_tests;

#[cfg(test)]
#[path = "reaction_tests.rs"]
mod reaction_tests;

#[cfg(test)]
#[path = "reaction_toggle_tests.rs"]
mod reaction_toggle_tests;

#[cfg(test)]
#[path = "sidebar_interaction_tests.rs"]
mod sidebar_interaction_tests;

#[cfg(test)]
#[path = "dialog_tests.rs"]
mod dialog_tests;

#[cfg(test)]
#[path = "command_ui_tests.rs"]
mod command_ui_tests;
#[cfg(test)]
#[path = "direct_message_ui_tests.rs"]
mod direct_message_ui_tests;

#[cfg(test)]
#[path = "notification_activation_ui_tests.rs"]
mod notification_activation_ui_tests;

#[cfg(test)]
#[path = "composer_layout_tests.rs"]
mod composer_layout_tests;

#[cfg(test)]
#[path = "message_presentation_tests.rs"]
mod message_presentation_tests;

#[cfg(test)]
#[path = "message_interaction_tests.rs"]
mod message_interaction_tests;

#[cfg(test)]
#[path = "details_layout_tests.rs"]
mod details_layout_tests;

#[cfg(test)]
#[path = "chrome_layout_tests.rs"]
mod chrome_layout_tests;

#[cfg(test)]
#[path = "trust_ui_tests.rs"]
mod trust_ui_tests;

#[cfg(test)]
#[path = "gallery_tests.rs"]
mod gallery_tests;

#[cfg(test)]
#[path = "read_admission_ui_tests.rs"]
mod read_admission_ui_tests;

#[cfg(test)]
#[path = "message_details_tests.rs"]
mod message_details_tests;

#[cfg(test)]
#[path = "message_fallback_tests.rs"]
mod message_fallback_tests;

#[cfg(test)]
#[path = "help_ui_tests.rs"]
mod help_ui_tests;

#[cfg(test)]
#[path = "message_find_tests.rs"]
mod message_find_tests;

#[cfg(test)]
#[path = "space_navigation_tests.rs"]
mod space_navigation_tests;

fn composer_reply_context(message: &MessageItem) -> String {
    let body = message.inspection_body.as_deref().unwrap_or(&message.body);
    format!("↳ {}: {}", message.sender, body.lines().next().unwrap_or(""))
}

#[cfg(test)]
#[path = "rich_message_tests.rs"]
mod rich_message_tests;

#[cfg(test)]
#[path = "keyboard_ui_tests.rs"]
mod keyboard_ui_tests;

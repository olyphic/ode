//! Offline widget and sign-in regressions. Run explicitly against a built binary.
use std::fs;
use std::time::Duration;

use anyhow::Result;
use ode_terminal_harness::{Fixture, Terminal};
use zeroize::Zeroizing;

fn row_text(screen: &vt100::Screen, row: u16, left: u16, right: u16) -> String {
    (left..right)
        .filter_map(|column| screen.cell(row, column))
        .map(|cell| cell.contents())
        .collect()
}

fn sidebar_text(screen: &vt100::Screen) -> String {
    let (rows, _) = screen.size();
    (0..rows.get())
        .map(|row| row_text(screen, row, 0, 29))
        .collect::<Vec<_>>()
        .join("\n")
}

fn click_sidebar(terminal: &mut Terminal, label: &str) -> Result<()> {
    let screen = terminal.screen();
    let (rows, columns) = screen.size();
    let mut position = None;
    for row in 0..rows.get() {
        for column in 0..29.min(columns.get()) {
            if row_text(screen, row, column, 29.min(columns.get())).starts_with(label) {
                position = Some((column, row));
                break;
            }
        }
        if position.is_some() {
            break;
        }
    }
    terminal.require(position.is_some(), "the requested room/Space is visible in the sidebar")?;
    let (column, row) = position.unwrap();
    terminal.click_at(column, row)
}

fn composer_bounds(screen: &vt100::Screen) -> Option<(u16, u16, u16, u16)> {
    let (rows, columns) = screen.size();
    for top in (0..rows.get()).rev() {
        let row = row_text(screen, top, 0, columns.get());
        if !row.contains("Message") {
            continue;
        }
        let left = (0..columns.get())
            .find(|column| screen.cell(top, *column).is_some_and(|cell| cell.contents() == "╭"));
        let right = (0..columns.get())
            .rev()
            .find(|column| screen.cell(top, *column).is_some_and(|cell| cell.contents() == "╮"));
        let (Some(left), Some(right)) = (left, right) else {
            continue;
        };
        for bottom in top + 1..rows.get() {
            if screen.cell(bottom, left).is_some_and(|cell| cell.contents() == "╰") &&
                screen.cell(bottom, right).is_some_and(|cell| cell.contents() == "╯")
            {
                return Some((left, right, top, bottom));
            }
        }
    }
    None
}

fn composer(screen: &vt100::Screen) -> Option<String> {
    let (left, right, top, bottom) = composer_bounds(screen)?;
    Some(
        (top + 1..bottom)
            .map(|row| row_text(screen, row, left + 1, right))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn conversation_row(screen: &vt100::Screen, text: &str) -> Option<u16> {
    let (left, right, top, _) = composer_bounds(screen)?;
    (0..top).find(|row| row_text(screen, *row, left, right).contains(text))
}

fn wait_conversation(terminal: &mut Terminal, text: &str) -> Result<()> {
    terminal.wait("the expected message is painted in the conversation", |screen| {
        conversation_row(screen, text).is_some()
    })
}

fn wait_draft(terminal: &mut Terminal, draft: &str) -> Result<()> {
    terminal.wait("the unsent draft remains inside the composer", |screen| {
        composer(screen).is_some_and(|value| value.contains(draft))
    })
}

fn demo(fixture: &Fixture, name: &str) -> Result<Terminal> {
    let mut terminal = Terminal::spawn(fixture, name, &["--demo"], 120, 40)?;
    terminal.set_session_timeout(Duration::from_secs(120));
    terminal.wait_text("OFFLINE DEMO")?;
    terminal.wait_text("Nothing leaves your machine.")?;
    Ok(terminal)
}

fn clear_composer(terminal: &mut Terminal) -> Result<()> {
    terminal.focus_composer()?;
    terminal.send(b"\x1b[F\x15")?;
    terminal.wait("clearing the composer restores its placeholder", |screen| {
        composer(screen).is_some_and(|value| value.contains("Write a message…"))
    })
}

#[derive(Clone)]
struct EmojiChoice {
    emoji: String,
    alias: String,
    column: u16,
    row: u16,
}

fn emoji_choices(screen: &vt100::Screen) -> Vec<EmojiChoice> {
    let Some((_, _, top, _)) = composer_bounds(screen) else {
        return vec![];
    };
    let (_, columns) = screen.size();
    let mut choices = Vec::new();
    for row in top.saturating_sub(8)..top {
        for column in 0..columns.get() {
            if screen.cell(row, column).is_none_or(|cell| cell.contents() != ":") {
                continue;
            }
            let mut alias = String::new();
            for end in column + 1..columns.get() {
                let value = screen.cell(row, end).map(|cell| cell.contents()).unwrap_or_default();
                if value == ":" && !alias.is_empty() {
                    let prefix = row_text(screen, row, 0, column);
                    if let Some(emoji) =
                        prefix.split_whitespace().last().filter(|value| !value.is_ascii())
                    {
                        choices.push(EmojiChoice { emoji: emoji.to_owned(), alias, column, row });
                    }
                    break;
                }
                if value.len() == 1 &&
                    value
                        .as_bytes()
                        .iter()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_+-".contains(byte))
                {
                    alias.push_str(value);
                } else {
                    break;
                }
            }
        }
    }
    choices
}

fn wait_emoji(terminal: &mut Terminal, alias: &str) -> Result<()> {
    terminal.wait("the expected shortcode is inside the completion popup", |screen| {
        emoji_choices(screen).iter().any(|choice| choice.alias == alias)
    })
}

#[test]
#[ignore = "requires ODE_TEST_BINARY pointing to a prebuilt ode; no account or network"]
fn demo_shortcuts_palette_focus_and_resize_preserve_an_unsent_draft() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut terminal = Terminal::spawn(&fixture, "demo-shortcuts", &["--demo"], 120, 40)?;
    terminal.wait_text("OFFLINE DEMO")?;
    terminal.wait_text("Nothing leaves your machine.")?;
    terminal.focus_composer()?; // Explicit composer focus.
    terminal.paste("Rust PTY unsent canary")?;
    wait_draft(&mut terminal, "Rust PTY unsent canary")?;
    terminal.send(b"\x1bOP")?; // F1; the fixture reports a 0x111111 terminal background.
    terminal.wait_text("Keyboard shortcuts")?;
    let (help_x, help_y) = terminal.locate_last("Keyboard shortcuts").unwrap();
    // The dark terminal's raised surface blends 7% white into its #111111 background.
    terminal.wait(
        "Auto Help uses a raised surface and keeps the backdrop default",
        |screen| {
            screen
                .cell(help_y, help_x)
                .is_some_and(|cell| cell.bgcolor() == vt100::Color::Rgb(34, 34, 34)) &&
                screen
                    .cell(0, 0)
                    .is_some_and(|cell| cell.bgcolor() == vt100::Color::Default)
        },
    )?;
    terminal.send(b"\x1b")?;
    terminal.wait("Escape closes Help before room navigation", |screen| {
        !screen.contents().contains("Keyboard shortcuts")
    })?;

    terminal.send(b"\x00/")?; // Ctrl+Space, then room-filter shortcut.
    terminal.paste("Maya")?;
    terminal.wait("room filter is focused and filters the sidebar", |screen| {
        let sidebar = sidebar_text(screen);
        sidebar.contains("Maya Chen") && !sidebar.contains("Design & ideas")
    })?;
    wait_draft(&mut terminal, "Rust PTY unsent canary")?;
    terminal.send(b"\x1b")?;
    terminal.wait("Escape restores unfiltered rooms in the sidebar", |screen| {
        sidebar_text(screen).contains("Design & ideas")
    })?;
    terminal.send(b"\x00!")?; // Rooms -> composer, then literal text.
    wait_draft(&mut terminal, "Rust PTY unsent canary!")?;

    terminal.send(b"\x1b[112;6u")?; // Ctrl+Shift+P.
    terminal.wait_text("Command palette")?;
    terminal.paste("Appearance: Light")?;
    terminal.send(b"\r")?;
    terminal.wait("the palette applies an appearance action and closes", |screen| {
        let text = screen.contents();
        text.contains("Appearance: Light") && !text.contains("Command palette")
    })?;
    wait_draft(&mut terminal, "Rust PTY unsent canary!")?;

    terminal.send(b"\x10")?; // Ctrl+P invokes the shared room-picker action.
    terminal.wait_text("Rooms ·")?;
    terminal.paste("Maya Chen")?;
    terminal.send(b"\r")?;
    wait_conversation(&mut terminal, "Hey! This is a direct conversation.")?;
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.paste("Go to room")?;
    terminal.send(b"\r")?;
    terminal.wait_text("Rooms ·")?;
    terminal.paste("The studio")?;
    terminal.send(b"\r")?;
    wait_conversation(&mut terminal, "Nothing leaves your machine.")?;
    wait_draft(&mut terminal, "Rust PTY unsent canary!")?;

    terminal.send(b"\x0b")?; // Ctrl+K: messages.
    terminal.wait_text("? Help")?;
    terminal.send(b"\r")?;
    terminal.wait_text("Message actions")?;
    terminal.send(b"\x1b")?;
    terminal
        .wait("message actions close", |screen| !screen.contents().contains("Message actions"))?;
    terminal.send(b"\x1b")?;
    terminal.wait("Escape returns keyboard focus to the composer", |screen| {
        let (rows, columns) = screen.size();
        row_text(screen, rows.get() - 1, 0, columns.get()).contains("F1 Help")
    })?;
    terminal.send(b"?")?;
    wait_draft(&mut terminal, "Rust PTY unsent canary!?")?;
    terminal.resize(82, 28)?;
    wait_draft(&mut terminal, "Rust PTY unsent canary!?")?;
    terminal.resize(120, 40)?;
    terminal.wait("widening repaints the composer to the new viewport", |screen| {
        composer_bounds(screen).is_some_and(|(_, right, _, _)| right > 82)
    })?;
    wait_draft(&mut terminal, "Rust PTY unsent canary!?")?;
    terminal.require(
        !terminal.text().contains("Message queued"),
        "a navigation shortcut unexpectedly submitted the draft",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "requires ODE_TEST_BINARY; isolated form-only test, no authentication or OS keychain"]
fn login_validation_masks_pasted_password_and_saves_no_credentials() -> Result<()> {
    let fixture = Fixture::new()?;
    let original_config = fs::read(fixture.config())?;
    let mut terminal = Terminal::spawn(&fixture, "login-masking", &["--login"], 120, 40)?;
    terminal.wait_text("Matrix ID")?;
    terminal.paste("local-username")?;
    terminal.send(b"\r")?;
    terminal.wait_text("Enter your full Matrix ID")?;
    terminal.set_input("Matrix ID", "@terminal-fixture:example.invalid")?;
    terminal.click("Connection settings")?;
    terminal.wait_text("Homeserver")?;
    terminal.set_input("Homeserver", "ftp://example.invalid")?;
    terminal.click("Continue")?;
    terminal.wait_text("Homeservers need an HTTP or HTTPS URL.")?;
    terminal.set_input("Homeserver", "http://127.0.0.1:9")?;
    let (column, row) = terminal.locate_last("Continue").expect("Continue is visible");
    terminal.click_at(column, row.checked_sub(1).expect("primary action has top padding"))?;
    terminal.wait_text("Password")?;
    let text = terminal.text();
    terminal.require(
        !text.contains("Matrix ID") && !text.contains("Connection settings"),
        "the password step retained editable account settings",
    )?;
    terminal.require(
        !text.contains("Enter your password, or choose browser sign-in."),
        "Continue also submitted an empty password",
    )?;

    let password = Zeroizing::new("synthetic-Rust-PTY-password-canary".to_owned());
    terminal.register_secret(&password); // Register before input, including on early failures.
    terminal.focus_field("Password")?;
    terminal.paste(&password)?;
    terminal.pump(Duration::from_millis(150))?;
    terminal.assert_masked()?;
    terminal.require(
        terminal.text().contains("•••"),
        "the password field did not paint its masking glyphs",
    )?;
    let masked_before = terminal.text().chars().filter(|glyph| *glyph == '•').count();
    terminal.require(masked_before >= 3, "the secret has enough masked graphemes for editing")?;
    // Kitty release must not insert `a`. Home/Delete and End/legacy Backspace
    // then remove exactly two existing graphemes, without exposing their values.
    terminal.send(b"\x1b[97;1:3u\x1b[H\x1b[3~\x1b[F\x7f")?;
    terminal.wait(
        "registered secret editing ignores releases and deletes two graphemes",
        |screen| {
            screen.contents().chars().filter(|glyph| *glyph == '•').count() == masked_before - 2
        },
    )?;
    terminal.assert_masked()?;
    terminal.send(b"\x01\x7f")?;
    terminal.wait("select-all and Backspace clear only the masked secret field", |screen| {
        screen.contents().contains("Enter your password") && !screen.contents().contains('•')
    })?;
    terminal.paste(&password)?;
    terminal.wait("the cleared secret accepts masked paste again", |screen| {
        screen.contents().chars().filter(|glyph| *glyph == '•').count() == masked_before
    })?;
    terminal.send(b"\t\x1b[Z")?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.assert_masked()?;
    terminal.require(
        terminal.text().contains("•••"),
        "Tab navigation lost the masked password field",
    )?;
    terminal.require(
        fs::read(fixture.config())? == original_config,
        "validation or password entry changed account metadata",
    )?;
    terminal.require(
        !fixture.root().join("data/profiles").exists(),
        "a form-only test created saved credential data",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; Space scopes, cross-scope unread/picker navigation, resize and room drafts"]
fn demo_space_scopes_unread_navigation_and_room_pickers_preserve_drafts() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut terminal = demo(&fixture, "demo-space-scopes")?;
    terminal.send(b"\x1b[1;4B")?;
    wait_conversation(&mut terminal, "Hey! This is a direct conversation.")?;
    terminal.send(b"\x1b[1;4B")?;
    wait_conversation(&mut terminal, "Welcome in.")?;
    terminal.send(b"\x1b[1;4A")?;
    wait_conversation(&mut terminal, "Hey! This is a direct conversation.")?;
    terminal.wait("unread jump scopes the room list to direct messages", |screen| {
        let sidebar = sidebar_text(screen);
        sidebar.contains("Maya Chen") &&
            !sidebar.contains("Engineering") &&
            !sidebar.contains("Design & ideas")
    })?;
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.paste("Switch space")?;
    terminal.send(b"\r")?;
    terminal.wait_text("Spaces")?;
    terminal.paste("Workspace")?;
    terminal.send(b"\r")?;
    wait_conversation(&mut terminal, "Welcome in.")?;
    terminal.wait("selected Space shows its own room list", |screen| {
        let sidebar = sidebar_text(screen);
        sidebar.contains("Engineering") &&
            sidebar.contains("Design & ideas") &&
            !sidebar.contains("Maya Chen")
    })?;
    terminal.focus_composer()?;
    terminal.paste("Scoped sidebar draft")?;
    wait_draft(&mut terminal, "Scoped sidebar draft")?;
    terminal.resize(82, 28)?;
    terminal.wait_text("Workspace")?;
    wait_draft(&mut terminal, "Scoped sidebar draft")?;
    terminal.send(b"\x10")?;
    terminal.wait_text("Rooms · Workspace")?;
    terminal.paste("Maya Chen")?;
    terminal.wait_text("Other Spaces")?;
    terminal.send(b"\r")?;
    wait_conversation(&mut terminal, "Hey! This is a direct conversation.")?;
    terminal.require(
        !composer(terminal.screen())
            .unwrap_or_default()
            .contains("Scoped sidebar draft"),
        "cross-scope room jump leaked the previous room draft",
    )?;
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.paste("Switch space")?;
    terminal.send(b"\r")?;
    terminal.wait_text("Spaces")?;
    terminal.paste("Workspace")?;
    terminal.send(b"\r")?;
    wait_draft(&mut terminal, "Scoped sidebar draft")?;
    terminal.resize(120, 40)?;
    wait_draft(&mut terminal, "Scoped sidebar draft")?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; native keyboard/pointer shortcode and mention completion, no sends"]
fn demo_emoji_and_mention_completion_preserve_literal_context_and_unsent_drafts() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut terminal = demo(&fixture, "demo-completion")?;
    for (prefix, key) in [
        ("Emoji Tab ", b"\t".as_slice()),
        ("Emoji Enter ", b"\r".as_slice()),
    ] {
        clear_composer(&mut terminal)?;
        terminal.send(format!("{prefix}:tada").as_bytes())?;
        wait_emoji(&mut terminal, "tada")?;
        terminal.send(key)?;
        wait_draft(&mut terminal, &format!("{prefix}🎉"))?;
    }
    clear_composer(&mut terminal)?;
    terminal.send(b"Emoji arrows :grin")?;
    terminal.wait("the emoji popup contains two to six named choices", |screen| {
        (2..=6).contains(&emoji_choices(screen).len())
    })?;
    let choices = emoji_choices(terminal.screen());
    let selected = choices
        .iter()
        .enumerate()
        .find(|(index, choice)| *index > 0 && choice.emoji != choices[0].emoji)
        .map(|(index, _)| index);
    terminal.require(selected.is_some(), "the popup has a distinct nonfirst emoji choice")?;
    let selected = selected.unwrap();
    for _ in 0..selected {
        terminal.send(b"\x1b[B")?;
    }
    terminal.send(b"\t")?;
    wait_draft(&mut terminal, &format!("Emoji arrows {}", choices[selected].emoji))?;

    clear_composer(&mut terminal)?;
    terminal.send(b"Emoji click :tada")?;
    wait_emoji(&mut terminal, "tada")?;
    let choice = emoji_choices(terminal.screen())
        .into_iter()
        .find(|choice| choice.alias == "tada")
        .unwrap();
    terminal.click_at(choice.column, choice.row)?;
    wait_draft(&mut terminal, "Emoji click 🎉")?;

    clear_composer(&mut terminal)?;
    terminal.send(b"Emoji Escape :tada")?;
    wait_emoji(&mut terminal, "tada")?;
    terminal.send(b"\x1b")?;
    wait_draft(&mut terminal, "Emoji Escape :tada")?;
    terminal.wait("Escape dismisses completion without editing the literal", |screen| {
        emoji_choices(screen).is_empty()
    })?;
    clear_composer(&mut terminal)?;
    terminal.send(b"Emoji typed :thumbsup:")?;
    wait_draft(&mut terminal, "Emoji typed 👍")?;
    terminal.require(
        !composer(terminal.screen()).unwrap_or_default().contains(":thumbsup:"),
        "typed closing colon left the exact shortcode unconverted",
    )?;

    for literal in [
        "`:tada:`",
        "https://example.org/:tada:",
        "12:30",
        r"\:tada:",
    ] {
        clear_composer(&mut terminal)?;
        terminal.send(literal.as_bytes())?;
        wait_draft(&mut terminal, literal)?;
        terminal.require(
            emoji_choices(terminal.screen()).is_empty(),
            "literal code/URL/time/escaped text opened emoji completion",
        )?;
    }
    clear_composer(&mut terminal)?;
    terminal.paste("Pasted message :tada: stays literal")?;
    wait_draft(&mut terminal, "Pasted message :tada: stays literal")?;
    terminal.require(
        emoji_choices(terminal.screen()).is_empty(),
        "pasting a full message triggered an unrelated completion",
    )?;
    clear_composer(&mut terminal)?;
    terminal.send(b"Emoji pasted ")?;
    terminal.paste(":thumbsup:")?;
    wait_draft(&mut terminal, "Emoji pasted :thumbsup:")?;
    wait_emoji(&mut terminal, "thumbsup")?;
    terminal.send(b"\r")?;
    wait_draft(&mut terminal, "Emoji pasted 👍")?;

    clear_composer(&mut terminal)?;
    terminal.send(b"Hello @ma")?;
    terminal.wait_text("@maya:example.org")?;
    terminal.send(b"\t")?;
    wait_draft(&mut terminal, "Hello @maya:example.org")?;
    for prefix in [
        "Emoji Tab",
        "Emoji Enter",
        "Emoji arrows",
        "Emoji click",
        "Emoji Escape",
        "Emoji typed",
        "Pasted message",
        "Emoji pasted",
        "Hello @maya",
    ] {
        terminal.require(
            conversation_row(terminal.screen(), prefix).is_none(),
            "completion accidentally submitted a draft into the conversation",
        )?;
    }
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; local PNG review/cancel/confirmation and offline Send control"]
fn demo_attachment_review_requires_confirmation_and_send_button_queues_only_the_message()
-> Result<()> {
    let fixture = Fixture::new()?;
    let mut terminal = demo(&fixture, "demo-attachment-review")?;
    let path = fixture.root().join("attachment-preview-smoke.png");
    let bytes = include_bytes!("../fixtures/tiny.png");
    fs::write(&path, bytes)?;
    terminal.focus_composer()?;
    terminal.paste("Attachment confirmation draft")?;
    wait_draft(&mut terminal, "Attachment confirmation draft")?;
    terminal.send(b"\x0f")?;
    terminal.wait_text("Attach a file")?;
    terminal.wait_text("Browse…")?;
    terminal.paste(&path.to_string_lossy())?;
    terminal.wait_text("image/png")?;
    terminal.wait_text("32 × 16")?;
    terminal.wait_text(&format!("{} B", bytes.len()))?;
    terminal.wait_text("attachment-preview-smoke.png")?;
    terminal.pump(Duration::from_millis(200))?;
    terminal.require(
        terminal.text().contains("Attach a file") &&
            !terminal.text().contains("This action needs a Matrix account"),
        "pasted PNG escaped review or attempted an upload before confirmation",
    )?;
    terminal.send(b"\x1b")?;
    terminal.wait("Escape closes attachment review", |screen| {
        !screen.contents().contains("Attach a file")
    })?;
    wait_draft(&mut terminal, "Attachment confirmation draft")?;
    terminal.send(b"\x0f")?;
    terminal.wait_text("Attach a file")?;
    terminal.paste(&path.to_string_lossy())?;
    terminal.send(b"\r")?;
    terminal.wait_text("This action needs a Matrix account")?;
    terminal.require(
        !terminal.text().contains("Attach a file"),
        "early Enter left validated attachment review open",
    )?;
    wait_draft(&mut terminal, "Attachment confirmation draft")?;
    terminal.require(
        conversation_row(terminal.screen(), "Attachment confirmation draft").is_none(),
        "attachment confirmation submitted its composer draft",
    )?;
    clear_composer(&mut terminal)?;
    terminal.paste("PTY demo message")?;
    terminal.click("Send")?;
    terminal.wait_text("Message queued")?;
    wait_conversation(&mut terminal, "PTY demo message")?;
    terminal.require(
        !composer(terminal.screen())
            .unwrap_or_default()
            .contains("PTY demo message"),
        "the Send button left its sent text in the composer",
    )?;
    terminal.quit_cleanly()
}

fn half_page_number(screen: &vt100::Screen) -> Option<u32> {
    let text = screen.contents();
    text.lines()
        .filter_map(|line| {
            line.split_once("Half-page fixture line ")?
                .1
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
        .min()
}

fn close_reaction_participants(terminal: &mut Terminal) -> Result<()> {
    // Reactions now shares the contextual participant surface: an empty focused filter
    // leaves editing on the first Escape, and the second closes the results surface.
    terminal.send(b"\x1b")?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.wait(
        "Escape leaves the empty reaction filter without closing its participants",
        |screen| {
            screen.contents().contains("Filter reactions…") &&
                screen.contents().contains("@you:example.org")
        },
    )?;
    terminal.send(b"\x1b")?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.wait("Escape from reaction results closes the complete contextual surface", |screen| {
        !screen.contents().contains("Filter reactions…") &&
            !screen.contents().contains("@you:example.org")
    })
}

#[test]
#[ignore = "prebuilt ode; native message actions, clipboard, reaction participants, search and paging"]
fn demo_message_actions_reactions_search_resize_and_half_pages_preserve_the_draft() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut terminal = demo(&fixture, "demo-message-actions")?;
    click_sidebar(&mut terminal, "Maya Chen")?;
    wait_conversation(&mut terminal, "Hey! This is a direct conversation.")?;
    terminal.focus_composer()?;
    terminal.paste("PTY demo message")?;
    terminal.click("Send")?;
    wait_conversation(&mut terminal, "PTY demo message")?;
    terminal.focus_composer()?;
    terminal.paste("Unsent reaction draft")?;
    wait_draft(&mut terminal, "Unsent reaction draft")?;
    terminal.focus_messages()?;
    terminal.wait_text("? Help")?;
    terminal.send(b"y")?;
    terminal.wait_text("Copied message")?;
    terminal.wait_state("copy emits the selected message through terminal OSC52", |terminal| {
        terminal.clipboard_matches("PTY demo message")
    })?;
    terminal.send(b"r")?;
    terminal.wait_text("Message · reply")?;
    terminal.send(b"\x1b")?;
    wait_draft(&mut terminal, "Unsent reaction draft")?;
    terminal.focus_messages()?;
    terminal.send(b"e")?;
    terminal.wait_text("React to message")?;
    terminal.send(b"\x1b")?;
    terminal.wait("Escape closes the keyboard reaction picker", |screen| {
        !screen.contents().contains("React to message")
    })?;
    terminal.send(b"\r")?;
    terminal.wait_text("Message actions")?;
    terminal.send(b"\x1b")?;
    terminal.wait("Escape closes message actions", |screen| {
        !screen.contents().contains("Message actions")
    })?;
    terminal.send(b"\x1b")?;
    wait_draft(&mut terminal, "Unsent reaction draft")?;
    terminal.click("PTY demo message")?;
    terminal.wait_text("React")?;
    terminal.click("React")?;
    terminal.wait_text("React to message")?;
    terminal.paste("tada")?;
    terminal.wait_text("🎉")?;
    terminal.send(b"\r")?;
    terminal.wait_text("🎉 1")?;
    terminal.require(
        !terminal.text().contains("React to message"),
        "choosing a reaction left its picker open",
    )?;
    let message_row = conversation_row(terminal.screen(), "PTY demo message");
    let reaction_row = conversation_row(terminal.screen(), "🎉 1");
    terminal.require(matches!((message_row,reaction_row), (Some(message),Some(reaction)) if reaction > message && reaction-message <=2), "the chosen reaction was not attached to the selected message")?;
    wait_draft(&mut terminal, "Unsent reaction draft")?;
    for shortcut in [b"a".as_slice(), b"\x1b[13;3u".as_slice()] {
        terminal.focus_messages()?;
        terminal.send(shortcut)?;
        terminal.wait_text("Filter reactions…")?;
        terminal.wait_text("@you:example.org")?;
        close_reaction_participants(&mut terminal)?;
        terminal.wait_text("More")?;
        wait_draft(&mut terminal, "Unsent reaction draft")?;
    }
    terminal.click("More")?;
    terminal.wait_text("Message actions")?;
    terminal.click("Who reacted")?;
    terminal.wait_text("@you:example.org")?;
    terminal.wait_text("includes you")?;
    let (_, row) = terminal.locate_last("@you:example.org").unwrap();
    terminal.require(
        row > 0 &&
            row_text(terminal.screen(), row - 1, 0, terminal.screen().size().1.get())
                .contains("You"),
        "reaction participant Matrix ID was not paired with its display name",
    )?;
    close_reaction_participants(&mut terminal)?;
    wait_draft(&mut terminal, "Unsent reaction draft")?;
    terminal.click("🎉 1")?;
    terminal.wait_text("Reaction removed")?;
    terminal.require(
        !terminal.text().contains("🎉 1"),
        "clicking my existing reaction failed to remove its chip",
    )?;
    wait_conversation(&mut terminal, "PTY demo message")?;
    wait_draft(&mut terminal, "Unsent reaction draft")?;

    terminal.send(b"\x06")?;
    terminal.paste("no-match-pty-12876")?;
    terminal.wait_text("No loaded messages match.")?;
    wait_conversation(&mut terminal, "PTY demo message")?;
    terminal.send(b"\x1b")?;
    wait_conversation(&mut terminal, "PTY demo message")?;
    wait_draft(&mut terminal, "Unsent reaction draft")?;
    terminal.resize(82, 28)?;
    terminal.wait_text("Maya Chen")?;
    wait_conversation(&mut terminal, "PTY demo message")?;
    wait_draft(&mut terminal, "Unsent reaction draft")?;
    terminal.resize(120, 40)?;
    terminal.wait("widening repaints the conversation composer", |screen| {
        composer_bounds(screen).is_some_and(|(_, right, _, _)| right > 82)
    })?;
    wait_conversation(&mut terminal, "PTY demo message")?;
    wait_draft(&mut terminal, "Unsent reaction draft")?;

    clear_composer(&mut terminal)?;
    let tall = (0..160)
        .map(|line| format!("Half-page fixture line {line:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    terminal.paste(&tall)?;
    terminal.send(b"\x1b[13;5u")?;
    wait_conversation(&mut terminal, "Half-page fixture line 159")?;
    terminal.require(
        !composer(terminal.screen())
            .unwrap_or_default()
            .contains("Half-page fixture line"),
        "Ctrl+Enter left the multiline message in the composer",
    )?;
    terminal.focus_messages()?;
    terminal.wait_text("Half-page fixture line 000")?;
    let before = half_page_number(terminal.screen()).unwrap();
    terminal.send(b"\x04")?;
    terminal
        .wait("Ctrl+D jumps multiple rendered rows in the selected tall message", |screen| {
            half_page_number(screen).is_some_and(|after| after.saturating_sub(before) >= 5)
        })?;
    terminal.send(b"\x15")?;
    terminal.wait_text("Half-page fixture line 000")?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; native message find, context jumps, responsive finder and draft preservation"]
fn demo_message_search_finds_without_filtering_jumps_and_restores_context() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut terminal = demo(&fixture, "demo-message-find")?;
    terminal.focus_composer()?;
    terminal.paste("Search canary draft")?;
    wait_draft(&mut terminal, "Search canary draft")?;
    terminal.send(b"\x0b")?;
    wait_conversation(&mut terminal, "This is the offline demo.")?;
    terminal.send(b"\x06")?;
    terminal.wait_text("Loaded messages only")?;
    terminal.paste("no-match-search-7391")?;
    terminal.wait_text("No loaded messages match.")?;
    wait_conversation(&mut terminal, "This is the offline demo.")?;
    terminal.send(b"\x15")?;
    terminal.paste("Love the direction")?;
    terminal.wait_text("Context preview")?;
    terminal.send(b"\r")?;
    wait_conversation(&mut terminal, "Love the direction")?;
    wait_conversation(&mut terminal, "And it should feel")?;
    terminal.wait_text("Back to source")?;
    wait_draft(&mut terminal, "Search canary draft")?;
    terminal.click("Back to source")?;
    wait_conversation(&mut terminal, "This is the offline demo.")?;
    terminal.send(b"\x06")?;
    terminal.resize(82, 28)?;
    terminal.wait_text("Find · Loaded messages")?;
    terminal.wait_text("Love the direction")?;
    terminal.send(b"\r")?;
    wait_conversation(&mut terminal, "Love the direction")?;
    wait_draft(&mut terminal, "Search canary draft")?;
    terminal.send(b"\x06")?;
    terminal.wait_text("Find · Loaded messages")?;
    terminal.wait_text("Love the direction")?;
    terminal.send(b"\x1b")?;
    wait_draft(&mut terminal, "Search canary draft")?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "requires ODE_TEST_BINARY pointing to a prebuilt ode; no account or network"]
fn demo_directional_keyboard_and_lifecycle_preserve_a_composer_draft() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut terminal = demo(&fixture, "demo-directional-keyboard")?;
    terminal.focus_composer()?;
    terminal.paste("Directional keyboard canary")?;
    wait_draft(&mut terminal, "Directional keyboard canary")?;
    terminal.send(b"\x03")?; // Ctrl+C must never terminate the client.
    terminal.send(b"\x0b")?; // Ctrl+K: timeline above composer.
    terminal.send(b"\x1b[104;5u")?; // Distinct Ctrl+H: visible room list.
    terminal.send(b"\x0c")?; // Ctrl+L restores the selected message.
    terminal.send(b"y")?;
    terminal.wait("restored message can be copied from the keyboard", |screen| {
        let text = screen.contents();
        text.contains("Copied message") || text.contains("Clipboard is unavailable")
    })?;
    terminal.send(b"\x1b[106;5u")?; // Distinct Ctrl+J: composer below timeline.
    terminal.paste(" preserved")?;
    wait_draft(&mut terminal, "Directional keyboard canary preserved")?;
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.paste("Focus pane left")?;
    terminal.send(b"\r")?;
    terminal.send(b"\x0c")?;
    terminal.paste(" again")?;
    wait_draft(&mut terminal, "Directional keyboard canary preserved again")?;
    terminal.send(b"\x03\x1bOP")?;
    terminal.wait_text("Keyboard shortcuts")?;
    terminal.paste("undo")?;
    terminal.wait("effective Help lists the undo binding", |screen| {
        screen.contents().to_lowercase().contains("ctrl+z")
    })?;
    terminal.send(b"\x1b")?; // Clear Help search before closing.
    terminal.send(b"\x1b")?;
    wait_draft(&mut terminal, "Directional keyboard canary preserved again")?;
    terminal.quit_cleanly()
}

fn foundation_copy_is(terminal: &mut Terminal, expected: &str) -> Result<()> {
    let checkpoint = terminal.output_checkpoint();
    terminal.send(b"y")?;
    terminal
        .wait_state("the selected synthetic message is copied without retargeting", |terminal| {
            terminal.clipboard_matches_since(expected, checkpoint)
        })
}

fn foundation_help_origin(terminal: &mut Terminal, expected_context: &str) -> Result<()> {
    terminal.send(b"\x1bOP")?;
    terminal.wait_text("Keyboard shortcuts")?;
    terminal.paste("path")?;
    terminal.wait("Help inspects its captured origin while its own query has focus", |screen| {
        let text = screen.contents();
        text.contains("Context inspector") &&
            text.contains(expected_context) &&
            text.contains("path app")
    })?;
    // F1 refocuses Help's own input, but must not replace its captured origin.
    terminal.send(b"\x1bOP")?;
    terminal.wait("refocusing Help retains the original interaction", |screen| {
        let text = screen.contents();
        text.contains(expected_context) && text.contains("path app")
    })?;
    terminal.send(b"\x1b")?;
    terminal.wait("Escape clears the query before closing Help", |screen| {
        let text = screen.contents();
        text.contains("Keyboard shortcuts") && text.contains("Search shortcuts")
    })?;
    terminal.send(b"\x1b")?;
    terminal.wait("Help closes before the next interaction begins", |screen| {
        !screen.contents().contains("Keyboard shortcuts")
    })
}

#[test]
#[ignore = "prebuilt ode; native foundation chords, enhanced key lifetimes and captured Help origins"]
fn demo_foundation_chords_and_help_origins_preserve_native_input_and_the_draft() -> Result<()> {
    const LAST: &str = "Foundation terminal chord target";
    const DRAFT: &str = "Foundation terminal unsent draft";
    const FIRST: &str = "Hey! This is a direct conversation. Drafts stay with each room, so you can switch back and forth without losing what you were writing.";
    let fixture = Fixture::new()?;
    let mut terminal = demo(&fixture, "demo-keyboard-foundation")?;
    click_sidebar(&mut terminal, "Maya Chen")?;
    wait_conversation(&mut terminal, "Hey! This is a direct conversation.")?;
    terminal.focus_composer()?;
    terminal.paste(LAST)?;
    terminal.send(b"\r")?;
    wait_conversation(&mut terminal, LAST)?;
    terminal.focus_composer()?;
    terminal.paste(DRAFT)?;
    wait_draft(&mut terminal, DRAFT)?;
    terminal.focus_messages()?;
    foundation_copy_is(&mut terminal, LAST)?;

    // This elapsed interval is the contract under test: the declared one-second
    // chord timeout. Pumping remains bounded and keeps terminal replies serviced.
    terminal.send(b"g")?;
    terminal.pump(Duration::from_millis(1200))?;
    terminal.send(b"g\x1b[27u")?;
    foundation_copy_is(&mut terminal, LAST)?;

    terminal.send(b"gzg\x1b[27u")?; // A mismatch cancels; the next prefix starts fresh.
    foundation_copy_is(&mut terminal, LAST)?;
    terminal.send(b"g\x1b[106;5u\x0b")?; // Pending g, enhanced Ctrl+J, legacy Ctrl+K.
    terminal.send(b"g\x1b[27u")?;
    foundation_copy_is(&mut terminal, LAST)?;

    // Kitty press/repeat/release must not complete gg from one physical press.
    terminal.send(b"\x1b[103;1:1u\x1b[103;1:2u\x1b[103;1:3u\x1b[27u")?;
    foundation_copy_is(&mut terminal, LAST)?;
    terminal.send(b"gg")?;
    foundation_copy_is(&mut terminal, FIRST)?;
    terminal.send(b"\x1bOQ")?; // F2 selects Edit on a remote message.
    terminal.wait_text("That action is no longer available for this message.")?;
    foundation_copy_is(&mut terminal, FIRST)?;
    foundation_help_origin(&mut terminal, "message")?;

    terminal.focus_composer()?;
    foundation_help_origin(&mut terminal, "composer")?;
    wait_draft(&mut terminal, DRAFT)?;
    for width in [120, 70] {
        terminal.resize(width, 40)?;
        terminal.focus_composer()?;
        terminal.send(b"\x10")?; // Ctrl+P opens a fresh picker query.
        terminal.wait_text("Find a room")?;
        foundation_help_origin(&mut terminal, "room_picker.query")?;
        terminal.focus_composer()?;
        terminal.send(b"\x10")?;
        terminal.wait_text("Find a room")?;
        terminal.send(b"\t")?; // Explicit focus traversal to the result control.
        foundation_help_origin(&mut terminal, "room_picker.results")?;
        terminal.focus_composer()?;
        wait_draft(&mut terminal, DRAFT)?;
    }
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; startup TOML bindings, native completion, typed chords and picker remaps"]
fn configured_keyboard_toml_drives_native_widgets_before_and_after_login() -> Result<()> {
    const FIRST: &str = "Hey! This is a direct conversation. Drafts stay with each room, so you can switch back and forth without losing what you were writing.";
    const BODY: &str = "Configured terminal canary\n👍";
    const DRAFT: &str = "Configured terminal preserved draft";
    let fixture = Fixture::new()?;
    let mut config = fs::read_to_string(fixture.config())?;
    config.push_str(
        r#"
[keyboard]
version = 1
[[keyboard.bind]]
context = "composer"
keys = ["enter"]
action = "editor.newline"
[[keyboard.unbind]]
context = "composer"
action = "composer.send"
[[keyboard.bind]]
context = "composer"
keys = ["ctrl+enter"]
action = "composer.send"
[[keyboard.bind]]
context = "message"
keys = ["j"]
action = "selection.previous"
[[keyboard.bind]]
context = "message"
keys = ["g 3"]
action = "selection.move"
argument = 3
[[keyboard.bind]]
context = "room_picker.results"
keys = ["alt+z"]
action = "selection.last"
"#,
    );
    fs::write(fixture.config(), &config)?;
    // Supported message/composer metadata is accepted even before those surfaces exist.
    let mut login = Terminal::spawn(&fixture, "configured-keyboard-login", &[], 120, 40)?;
    login.wait_text("Matrix ID")?;
    login.quit_cleanly()?;

    let mut terminal = demo(&fixture, "configured-keyboard-demo")?;
    click_sidebar(&mut terminal, "Maya Chen")?;
    wait_conversation(&mut terminal, "Hey! This is a direct conversation.")?;
    terminal.focus_composer()?;
    terminal.paste("Configured terminal canary")?;
    terminal.send(b"\r")?;
    terminal.paste(":thumbsup:")?;
    wait_emoji(&mut terminal, "thumbsup")?;
    terminal.send(b"\r")?;
    wait_draft(&mut terminal, "Configured terminal canary")?;
    wait_draft(&mut terminal, "👍")?;
    terminal.require(
        conversation_row(terminal.screen(), "Configured terminal canary").is_none(),
        "configured Enter sent the draft instead of editing or accepting completion",
    )?;
    terminal.send(b"\x1b[13;5u")?; // Configured Ctrl+Enter submits one multiline body.
    wait_conversation(&mut terminal, "Configured terminal canary")?;
    terminal.wait("configured send clears the composer", |screen| {
        composer(screen).is_some_and(|value| value.contains("Write a message…"))
    })?;
    terminal.focus_composer()?;
    terminal.paste(DRAFT)?;
    terminal.focus_messages()?;
    foundation_copy_is(&mut terminal, BODY)?;
    terminal.send(b"j")?; // Opposite to the default message j direction.
    foundation_copy_is(&mut terminal, FIRST)?;
    terminal.send(b"g3")?; // A single argument-bearing invocation clamps to the final message.
    foundation_copy_is(&mut terminal, BODY)?;
    terminal.focus_composer()?;
    wait_draft(&mut terminal, DRAFT)?;

    terminal.send(b"\x10")?;
    terminal.wait_text("Find a room")?;
    terminal.send(b"g3")?;
    terminal.wait_text("No matching rooms")?;
    terminal.send(b"\x1b[27u")?; // Unambiguous Escape closes the picker.
    terminal.wait("picker closes after literal query editing", |screen| {
        !screen.contents().contains("Rooms · Home") &&
            !screen.contents().contains("No matching rooms")
    })?;
    terminal.send(b"\x10")?;
    terminal.wait_text("Find a room")?;
    terminal.paste("example.org")?; // Every synthetic room matches, across scopes.
    terminal.wait_text("Off topic")?;
    terminal.send(b"\t\x1b[122;3u\r")?; // Results focus, configured Alt+Z, activate last.
    wait_conversation(&mut terminal, "Welcome in. This room has its own conversation")?;
    terminal.send(b"\x10")?;
    terminal.wait_text("Find a room")?;
    terminal.paste("Maya Chen")?;
    terminal.send(b"\r")?;
    wait_conversation(&mut terminal, "Configured terminal canary")?;
    wait_draft(&mut terminal, DRAFT)?;
    terminal.quit_cleanly()?;
    anyhow::ensure!(
        fs::read_to_string(fixture.config())? == config,
        "startup modified keyboard configuration"
    );
    Ok(())
}

fn choose_preference_profile(terminal: &mut Terminal, label: &str) -> Result<()> {
    terminal.invoke_command("Switch preference profile")?;
    terminal.wait_text("Search preference profiles")?;
    terminal.paste(label)?;
    terminal.wait("the filtered preference profile row is published", |screen| {
        screen.contents().matches(label).count() >= 2
    })?;
    terminal.send(b"\r")?;
    terminal.wait("the profile picker closes after activation", |screen| {
        !screen.contents().contains("Switch preference profile")
    })?;
    terminal.wait_text(&format!("Preference profile: {label}"))
}

fn copy_with_shared_alias(terminal: &mut Terminal, expected: &str) -> Result<()> {
    let checkpoint = terminal.output_checkpoint();
    terminal.send(b"\x1b[121;3u")?; // Alt+Y comes only from Shared.
    terminal.wait_state("the shared map copies the focused synthetic message", |terminal| {
        terminal.clipboard_matches_since(expected, checkpoint)
    })
}

#[test]
#[ignore = "prebuilt ode; declaration Lua C/D keymaps, profile switching/restart and navigation counts"]
fn lua_profiles_compose_maps_switch_before_login_and_preserve_completion_counts_and_typing()
-> Result<()> {
    let fixture = Fixture::new()?;
    let parent = fixture.lua_config().parent().unwrap().to_owned();
    fs::create_dir_all(parent.join("keymaps"))?;
    fs::create_dir_all(parent.join("profiles"))?;
    let path = |name: &str| serde_json::to_string(&fixture.root().join(name).to_string_lossy());
    let source = format!(
        r#"local ode=require('ode')
        ode.set('default_profile','c')
        ode.use_keymaps('shared')
        ode.set('storage.data_directory',{})
        ode.set('storage.cache_directory',{})
        ode.set('storage.downloads_directory',{})
        ode.set('storage.new_vault_provider','passphrase')
        ode.set('logging.level','off')
        ode.set('logging.directory',{})
        require('profiles.c')
        require('profiles.d')
        require('keymaps.shared')
        require('keymaps.shared') -- Side-effect modules must run only once.
        require('keymaps.a')
        require('keymaps.b')
        "#,
        path("data")?,
        path("cache")?,
        path("downloads")?,
        path("logs")?
    );
    fs::write(fixture.lua_config(), &source)?;
    fs::write(
        parent.join("keymaps/shared.lua"),
        r#"
        local ode=require('ode')
        ode.keymap('shared',function(map)
            map:bind('message','alt+y','message.copy')
            map:bind('message','j','selection.next')
            map:bind('message','k','selection.previous')
        end)
    "#,
    )?;
    fs::write(
        parent.join("keymaps/a.lua"),
        r#"
        local ode=require('ode')
        ode.keymap('a',function(map)
            map:unbind('composer',{action='composer.send'})
            map:bind('composer','enter','editor.newline')
            map:bind('composer','ctrl+enter','composer.send')
        end)
    "#,
    )?;
    fs::write(
        parent.join("keymaps/b.lua"),
        r#"
        local ode=require('ode')
        ode.keymap('b',function(map)
            map:unbind('composer',{action='composer.send'})
            map:bind('composer','enter','composer.send')
            map:bind('composer','ctrl+enter','editor.newline')
        end)
    "#,
    )?;
    for (id, map, label) in [("c", "a", "Profile C"), ("d", "b", "Profile D")] {
        fs::write(
            parent.join(format!("profiles/{id}.lua")),
            format!(
                "local ode=require('ode');ode.profile('{id}',function(profile) profile:label('{label}');profile:use_keymaps('{map}') end)"
            ),
        )?;
    }
    let original_legacy = fs::read(fixture.config())?;
    let mut login = Terminal::spawn(&fixture, "lua-profile-login", &[], 120, 40)?;
    login.wait_text("Matrix ID")?;
    login.wait_text("Preference profile: Profile C")?;
    choose_preference_profile(&mut login, "Profile D")?;
    login.require(
        fixture.app_state("selected_profile")?.as_deref() == Some("d"),
        "preauthentication profile selection was not remembered",
    )?;
    login.quit_cleanly()?;

    let mut terminal = demo(&fixture, "lua-profile-demo")?;
    click_sidebar(&mut terminal, "Maya Chen")?;
    wait_conversation(&mut terminal, "Hey! This is a direct conversation.")?;
    terminal.focus_composer()?;
    terminal.paste("Profile D restored Enter send")?;
    terminal.send(b"\r")?;
    wait_conversation(&mut terminal, "Profile D restored Enter send")?;
    choose_preference_profile(&mut terminal, "Profile C")?;
    terminal.focus_composer()?;
    terminal.paste("Profile C multiline canary")?;
    terminal.send(b"\r")?;
    terminal.paste(":thumbsup:")?;
    wait_emoji(&mut terminal, "thumbsup")?;
    terminal.send(b"\r")?;
    wait_draft(&mut terminal, "Profile C multiline canary")?;
    wait_draft(&mut terminal, "👍")?;
    terminal.require(
        conversation_row(terminal.screen(), "Profile C multiline canary").is_none(),
        "profile C Enter sent instead of editing or accepting completion",
    )?;
    terminal.send(b"\x1b[13;5u")?;
    wait_conversation(&mut terminal, "Profile C multiline canary")?;
    terminal.focus_messages()?;
    copy_with_shared_alias(&mut terminal, "Profile C multiline canary\n👍")?;
    terminal.send(b"gg")?;
    terminal.send(b"12j")?;
    copy_with_shared_alias(&mut terminal, "Profile C multiline canary\n👍")?;
    terminal.send(b"k")?;
    copy_with_shared_alias(&mut terminal, "Profile D restored Enter send")?;
    terminal.send(b"j")?;
    copy_with_shared_alias(&mut terminal, "Profile C multiline canary\n👍")?;
    terminal.send(b"3k")?;
    copy_with_shared_alias(
        &mut terminal,
        "Hey! This is a direct conversation. Drafts stay with each room, so you can switch back and forth without losing what you were writing.",
    )?;
    terminal.send(b"12j")?;
    copy_with_shared_alias(&mut terminal, "Profile C multiline canary\n👍")?;
    terminal.focus_composer()?;
    terminal.paste("12j literal draft survives profile changes")?;
    wait_draft(&mut terminal, "12j literal draft survives profile changes")?;
    terminal.send(b"\x10")?;
    terminal.wait_text("Find a room")?;
    terminal.send(b"12j")?;
    terminal.wait_text("No matching rooms")?;
    terminal.wait_text("12j")?;
    terminal.send(b"\x1b[27u")?;
    terminal.wait("the literal numeric room query closes", |screen| {
        !screen.contents().contains("No matching rooms")
    })?;
    choose_preference_profile(&mut terminal, "Profile D")?;
    terminal.focus_composer()?;
    wait_draft(&mut terminal, "12j literal draft survives profile changes")?;
    terminal.send(b"\r")?;
    wait_conversation(&mut terminal, "12j literal draft survives profile changes")?;
    terminal.require(
        fixture.app_state("selected_profile")?.as_deref() == Some("d"),
        "authenticated profile selection was not remembered",
    )?;
    terminal.quit_cleanly()?;

    let mut restarted = demo(&fixture, "lua-profile-restart")?;
    restarted.focus_composer()?;
    restarted.paste("Profile D survives restart")?;
    restarted.send(b"\r")?;
    wait_conversation(&mut restarted, "Profile D survives restart")?;
    restarted.require(
        fs::read(fixture.config())? == original_legacy &&
            fs::read_to_string(fixture.lua_config())? == source,
        "profile switching rewrote user configuration",
    )?;
    restarted.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; deferred Lua composer actions, palette arguments and atomic callback failure"]
fn lua_composer_actions_accept_arguments_preserve_context_and_commit_only_successful_effects()
-> Result<()> {
    let fixture = Fixture::new()?;
    let path = |name: &str| serde_json::to_string(&fixture.root().join(name).to_string_lossy());
    let source = format!(
        r#"local ode=require('ode')
        ode.set('storage.data_directory',{})
        ode.set('storage.cache_directory',{})
        ode.set('storage.downloads_directory',{})
        ode.set('storage.new_vault_provider','passphrase')
        ode.set('logging.level','off')
        ode.set('logging.directory',{})
        ode.keymap('custom',function(map)
            map:bind('composer','alt+s','user.insert_signature',{{argument=' [key]'}})
            map:bind('composer','alt+x','user.fail_atomically')
        end)
        ode.use_keymaps('custom')
        ode.action('user.insert_signature',function(ctx,text)
            ctx.composer:insert(text)
        end,{{title='Insert signature',context='composer',
            argument={{type='string',default=' [palette]'}}}})
        ode.action('user.fail_atomically',function(ctx)
            ctx.composer:insert('DISCARDED_INSERT')
            error('lua-runtime-private-canary')
        end,{{title='Fail atomically',context='composer'}})
        "#,
        path("data")?,
        path("cache")?,
        path("downloads")?,
        path("logs")?
    );
    fs::write(fixture.lua_config(), &source)?;
    let original_legacy = fs::read(fixture.config())?;
    let mut terminal = demo(&fixture, "lua-composer-actions")?;
    terminal.register_secret("lua-runtime-private-canary");
    terminal.focus_composer()?;
    terminal.paste("Lua action draft")?;
    terminal.send(b"\x1b[115;3u")?; // Configured Alt+S supplies an explicit argument.
    wait_draft(&mut terminal, "Lua action draft [key]")?;
    terminal.invoke_command("Insert signature")?;
    wait_draft(&mut terminal, "Lua action draft [key] [palette]")?;
    terminal.require(
        conversation_row(terminal.screen(), "Lua action draft").is_none(),
        "the custom composer insertion submitted a message",
    )?;

    let before = composer(terminal.screen()).expect("visible composer draft");
    terminal.focus_messages()?;
    terminal.send(b"\x1b[115;3u")?;
    terminal.focus_composer()?;
    terminal.require(
        composer(terminal.screen()).as_deref() == Some(before.as_str()),
        "a composer-only Lua binding ran while message navigation had focus",
    )?;
    terminal.paste(" :thumbsup:")?;
    wait_emoji(&mut terminal, "thumbsup")?;
    terminal.send(b"\r")?;
    wait_draft(&mut terminal, "👍")?;
    terminal.require(
        conversation_row(terminal.screen(), "Lua action draft").is_none(),
        "custom action registration stole completion or submitted the draft",
    )?;

    let before_failure = composer(terminal.screen()).expect("visible completed draft");
    terminal.send(b"\x1b[120;3u")?; // Callback queues an insertion, then raises an error.
    terminal.wait_text("Lua action failed")?;
    terminal.require(
        composer(terminal.screen()).as_deref() == Some(before_failure.as_str()) &&
            !terminal.text().contains("DISCARDED_INSERT") &&
            !terminal.text().contains("lua-runtime-private-canary"),
        "a failed Lua action partially edited the draft or exposed its error payload",
    )?;
    terminal.send(b"\x1b[115;3u")?;
    wait_draft(&mut terminal, "👍 [key]")?;
    terminal.send(b"12j")?;
    wait_draft(&mut terminal, "👍 [key]12j")?;
    terminal.require(
        !terminal.text().contains("Message queued") &&
            fs::read(fixture.config())? == original_legacy &&
            fs::read_to_string(fixture.lua_config())? == source,
        "Lua composer actions sent a message or changed user configuration",
    )?;
    terminal.quit_cleanly()
}

fn first_scroll_marker(screen: &vt100::Screen) -> Option<(u16, u16)> {
    let (left, right, top, _) = composer_bounds(screen)?;
    (0..top).find_map(|row| {
        let text = row_text(screen, row, left, right);
        let start = text.find("ODE_ROW_")? + "ODE_ROW_".len();
        let index = text.get(start..start + 3)?.parse().ok()?;
        Some((index, row))
    })
}

fn scroll_marker_delta(terminal: &mut Terminal, bytes: &[u8], delta: i32) -> Result<()> {
    let before = first_scroll_marker(terminal.screen());
    terminal.require(before.is_some(), "a tall plaintext message exposes row markers")?;
    let (index, row) = before.unwrap();
    let expected = i32::from(index) + delta;
    terminal.send(bytes)?;
    terminal.wait(
        "row navigation moves the painted plaintext by the exact terminal-row distance",
        |screen| {
            first_scroll_marker(screen)
                .is_some_and(|(next, next_row)| i32::from(next) == expected && next_row == row)
        },
    )
}

fn position_scroll_markers(terminal: &mut Terminal) -> Result<()> {
    terminal.send(b"1000\x04")?;
    wait_conversation(terminal, "ODE_ROW_139")?;
    terminal.send(b"40\x15")?;
    terminal.wait("the tall message is scrolled away from both boundaries", |screen| {
        first_scroll_marker(screen).is_some_and(|(index, _)| (20..110).contains(&index)) &&
            conversation_row(screen, "Jump to latest").is_some()
    })
}

#[test]
#[ignore = "prebuilt ode; native terminal-row navigation, live scroll preferences and resize"]
fn lua_navigation_scroll_rows_respect_arguments_prefixes_profiles_and_live_viewport() -> Result<()>
{
    let fixture = Fixture::new()?;
    let original_legacy = fs::read(fixture.config())?;
    let path = |name: &str| serde_json::to_string(&fixture.root().join(name).to_string_lossy());
    let source = format!(
        r#"
        local ode=require('ode')
        ode.set('storage.data_directory',{})
        ode.set('storage.cache_directory',{})
        ode.set('storage.new_vault_provider','passphrase')
        ode.set('logging.level','off')
        ode.set('logging.directory',{})
        ode.set('messaging.default_markup','plaintext')
        ode.set('default_profile','fixed')
        ode.keymap('rows',function(map)
            map:bind('message','x','viewport.scroll_down',{{argument=3}})
        end)
        ode.use_keymaps('rows')
        ode.profile('fixed',function(p)
            p:label('Seven rows')
            p:set('navigation.scroll_lines',7)
        end)
        ode.profile('auto',function(p)
            p:label('Automatic rows')
            p:set('navigation.scroll_lines','auto')
        end)
    "#,
        path("data")?,
        path("cache")?,
        path("logs")?
    );
    fs::write(fixture.lua_config(), &source)?;
    let mut terminal = demo(&fixture, "lua-navigation-rows")?;
    click_sidebar(&mut terminal, "Maya Chen")?;
    terminal.focus_composer()?;
    let message = (0..140).map(|n| format!("ODE_ROW_{n:03}")).collect::<Vec<_>>().join("\n");
    terminal.paste(&message)?;
    terminal.send(b"\r")?;
    terminal.wait("the tall plaintext message is painted", |screen| {
        first_scroll_marker(screen).is_some()
    })?;
    terminal.focus_messages()?;
    position_scroll_markers(&mut terminal)?;
    scroll_marker_delta(&mut terminal, b"\x15", -7)?; // Ctrl+U: live preference.
    scroll_marker_delta(&mut terminal, b"1\x04", 1)?; // Explicit one stays one.
    scroll_marker_delta(&mut terminal, b"x", 3)?; // Binding argument overrides preference.
    scroll_marker_delta(&mut terminal, b"2x", 2)?; // Prefix overrides binding argument.
    scroll_marker_delta(&mut terminal, b"\x15", -7)?; // Prefix is not remembered.
    choose_preference_profile(&mut terminal, "Automatic rows")?;
    terminal.focus_messages()?;
    position_scroll_markers(&mut terminal)?;
    let (_, viewport_top) = first_scroll_marker(terminal.screen()).unwrap();
    let latest = conversation_row(terminal.screen(), "Jump to latest").unwrap();
    let half = i32::from((latest - viewport_top) / 2).max(1);
    scroll_marker_delta(&mut terminal, b"\x15", -half)?;
    terminal.resize(120, 28)?;
    terminal.wait("the resized composer and tall-message viewport are painted", |screen| {
        screen.size().0.get() == 28 &&
            composer_bounds(screen).is_some() &&
            first_scroll_marker(screen).is_some() &&
            conversation_row(screen, "Jump to latest").is_some()
    })?;
    // Establish an interior anchor after resize; native focus/reveal and layout
    // may adjust the offset, but the next invocation must use the new height.
    position_scroll_markers(&mut terminal)?;
    let (_, viewport_top) = first_scroll_marker(terminal.screen()).unwrap();
    let latest = conversation_row(terminal.screen(), "Jump to latest").unwrap();
    let resized_half = i32::from((latest - viewport_top) / 2).max(1);
    terminal
        .require(resized_half < half, "resizing reduces the computed half-viewport distance")?;
    scroll_marker_delta(&mut terminal, b"\x15", -resized_half)?;
    terminal.require(
        fs::read(fixture.config())? == original_legacy &&
            fs::read_to_string(fixture.lua_config())? == source,
        "navigation or profile switching changed user configuration",
    )?;
    terminal.quit_cleanly()
}

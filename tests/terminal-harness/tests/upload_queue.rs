//! Native terminal upload regressions against an isolated synthetic Matrix server.
//! Coverage parity with the retired Python upload-queue smoke script is recorded next to this crate.
use std::fs;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use ode_terminal_harness::matrix::{Gate, MatrixFixture, MatrixOptions};
use ode_terminal_harness::{Fixture, Terminal};

#[path = "support/account_flow.rs"]
mod account_flow;
use account_flow::Credentials;

const PNG: &[u8] = include_bytes!("../fixtures/tiny.png");
const ERROR: &str = "Attachment exceeds the homeserver's upload limit.";
const STEP: Duration = Duration::from_secs(30);

struct ReleaseGate(Gate);
impl ReleaseGate {
    fn closed() -> Self {
        Self(Gate::closed())
    }
}
impl Drop for ReleaseGate {
    fn drop(&mut self) {
        self.0.release();
    }
}

fn launch(
    fixture: &Fixture,
    server: &MatrixFixture,
    credentials: &Credentials,
    name: &str,
    restore: bool,
) -> Result<Terminal> {
    let mut terminal =
        Terminal::spawn(fixture, name, if restore { &[] } else { &["--login"] }, 120, 52)?;
    terminal.set_session_timeout(Duration::from_secs(180));
    if restore {
        account_flow::wait_connected(&mut terminal, server, credentials)?;
    } else {
        account_flow::sign_in(&mut terminal, server, credentials)?;
    }
    Ok(terminal)
}

fn attach(terminal: &mut Terminal, path: &Path) -> Result<()> {
    terminal.focus_composer()?;
    terminal.send(b"\x0f")?; // Composer, then attachment review.
    terminal.wait_text("Attach a file")?;
    terminal.paste(&path.to_string_lossy())?;
    terminal.send(b"\r")?; // Also exercises confirmation before asynchronous inspection finishes.
    terminal.wait_for(STEP, "validated attachment review closes", |screen| {
        !screen.contents().contains("Attach a file")
    })
}

fn draft(terminal: &mut Terminal, text: &str) -> Result<()> {
    terminal.focus_composer()?;
    terminal.paste(text)?;
    account_flow::wait_draft(terminal, text)
}

fn send_text(terminal: &mut Terminal, text: &str) -> Result<()> {
    draft(terminal, text)?;
    terminal.send(b"\r")
}

fn bodies(server: &MatrixFixture) -> Vec<String> {
    server
        .snapshot()
        .message_contents
        .iter()
        .filter_map(|message| {
            message
                .content
                .get("body")
                .and_then(|body| body.as_str())
                .map(str::to_owned)
        })
        .collect()
}

fn rejections(server: &MatrixFixture) -> usize {
    server.snapshot().uploads.iter().filter(|attempt| attempt.rejected).count()
}

fn permanent_file_attempts(server: &MatrixFixture) -> usize {
    // Both permanent files contain this exact PNG; the later valid files are smaller text.
    // Count attempts regardless of the current rejection setting, so a silently successful
    // automatic retry cannot evade the no-retry assertion.
    server
        .snapshot()
        .uploads
        .iter()
        .filter(|attempt| attempt.size == PNG.len() as u64)
        .count()
}

fn focus_failure(terminal: &mut Terminal) -> Result<()> {
    terminal.focus_messages()?; // Messages, preserving the unsent composer draft.
    for _ in 0..16 {
        terminal.pump(Duration::from_millis(100))?;
        // The selected failed message exposes these actions in its action strip;
        // the compact footer now points to Help instead of listing shortcuts.
        if terminal
            .text()
            .lines()
            .any(|line| line.contains("Retry send") && line.contains("Cancel send"))
        {
            return Ok(());
        }
        terminal.send(b"k")?;
    }
    terminal.require(false, "a retained failed attachment must expose keyboard retry/cancel")
}

fn wait_errors(terminal: &mut Terminal, count: usize) -> Result<()> {
    terminal.wait_for(STEP, "the retained permanent upload errors remain visible", |screen| {
        screen.contents().matches(ERROR).count() >= count
    })
}

#[derive(Debug)]
struct ByteDetail {
    current: f64,
    total: f64,
}

fn unit(name: &str) -> Option<f64> {
    match name {
        "B" => Some(1.0),
        "KiB" => Some(1024.0),
        "MiB" => Some(1024.0 * 1024.0),
        "GiB" => Some(1024.0 * 1024.0 * 1024.0),
        _ => None,
    }
}

fn byte_detail(line: &str) -> Option<ByteDetail> {
    let (left, right) = line.split_once('/')?;
    let mut right = right.split_whitespace();
    let total = right.next()?.parse::<f64>().ok()?;
    let total_unit = right.next()?;
    let left: Vec<_> = left.split_whitespace().collect();
    let (current, current_unit) = match left.as_slice() {
        [.., number, name] if unit(name).is_some() => (number.parse::<f64>().ok()?, *name),
        [.., number] => (number.parse::<f64>().ok()?, total_unit),
        _ => return None,
    };
    Some(ByteDetail {
        current: current * unit(current_unit)?,
        total: total * unit(total_unit)?,
    })
}

fn progress_card(screen: &vt100::Screen, filename: &str) -> (String, Option<ByteDetail>) {
    let text = screen.contents();
    let rows: Vec<_> = text.lines().collect();
    let Some(index) = rows.iter().position(|line| line.contains(filename)) else {
        return (String::new(), None);
    };
    let mut state = rows[index].to_lowercase();
    if ![
        "uploading",
        "waiting for server",
        "sending",
        "queued",
        "failed",
    ]
    .iter()
    .any(|label| state.contains(label)) &&
        index > 0
    {
        state = rows[index - 1].to_lowercase();
    }
    (state, rows.get(index + 1).and_then(|line| byte_detail(line)))
}

fn partial_percent(state: &str) -> Option<u32> {
    state.split_once("uploading ")?.1.split_once('%')?.0.trim().parse().ok()
}

#[test]
#[ignore = "requires ODE_TEST_BINARY; synthetic loopback accounts and temporary passphrase profiles"]
fn preflight_limit_blocks_upload_and_send_without_losing_the_draft() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = MatrixFixture::start(MatrixOptions { upload_limit: 1, ..Default::default() })?;
    let credentials = Credentials::new("@alice:example.invalid", "alice");
    let path = fixture.root().join("oversize-preflight.png");
    fs::write(&path, PNG)?;
    let mut terminal = launch(&fixture, &server, &credentials, "upload-preflight", false)?;
    draft(&mut terminal, "Preflight draft stays here")?;
    terminal.send(b"\x0f")?;
    terminal.wait_text("Attach a file")?;
    terminal.paste(&path.to_string_lossy())?;
    terminal.wait_text_for(STEP, "File exceeds this server’s")?;
    terminal.send(b"\r")?;
    terminal.pump(Duration::from_millis(500))?;
    terminal.require(
        terminal.text().contains("Attach a file"),
        "oversized attachment escaped review after Enter",
    )?;
    let snapshot = server.snapshot();
    terminal.require(
        snapshot.uploads.is_empty() && snapshot.message_sends.is_empty(),
        "preflight rejection reached upload or message-send endpoints",
    )?;
    terminal.require(
        !snapshot.media_configs.is_empty(),
        "attachment preflight did not fetch server media configuration",
    )?;
    terminal.send(b"\x1b")?;
    // The composer draft is also visible behind the modal. Wait for the Escape transition,
    // rather than letting that unchanged background text satisfy readiness too early.
    terminal.wait_for(STEP, "attachment review closes after Escape", |screen| {
        !screen.contents().contains("Attach a file")
    })?;
    account_flow::wait_draft(&mut terminal, "Preflight draft stays here")?;
    terminal.require(
        !terminal.text().contains("oversize-preflight.png"),
        "preflight rejection left an oversized attachment queued",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "requires ODE_TEST_BINARY; synthetic loopback accounts and temporary passphrase profiles"]
fn permanent_failure_restores_without_resend_and_keyboard_retry_cancel_preserve_draft() -> Result<()>
{
    let fixture = Fixture::new()?;
    let server =
        MatrixFixture::start(MatrixOptions { reject_uploads: true, ..Default::default() })?;
    let credentials = Credentials::new("@alice:example.invalid", "alice");
    let path = fixture.root().join("forced-upload-rejection.png");
    fs::write(&path, PNG)?;
    let mut terminal = launch(&fixture, &server, &credentials, "upload-rejection-initial", false)?;
    attach(&mut terminal, &path)?;
    terminal.wait_text_for(STEP, ERROR)?;
    terminal.wait_text("failed")?;
    terminal.wait_for(STEP, "the server actually rejects the upload", |_| {
        !server.snapshot().uploads.is_empty()
    })?;
    terminal.pump(Duration::from_millis(800))?;
    let initial = server.snapshot();
    let attempts = initial.uploads.len();
    terminal.require(
        initial.uploads.iter().all(|attempt| attempt.authorized) &&
            initial.message_sends.is_empty(),
        "a rejected upload bypassed authentication or sent a message",
    )?;
    terminal.quit_cleanly()?;
    drop(terminal);

    let mut terminal = launch(&fixture, &server, &credentials, "upload-rejection-restored", true)?;
    terminal.wait_text("forced-upload-rejection.png")?;
    terminal.wait_text(ERROR)?;
    terminal.wait_text("failed")?;
    terminal.pump(Duration::from_secs(1))?;
    let restored = server.snapshot();
    terminal.require(
        restored.uploads.len() == attempts &&
            restored.logins == initial.logins &&
            restored.message_sends.is_empty(),
        "restoring a failed send retried, relogged in, or sent automatically",
    )?;
    draft(&mut terminal, "Keep restored queue draft")?;
    focus_failure(&mut terminal)?;
    terminal.send(b"r")?;
    terminal.wait_for(STEP, "keyboard r actually retries the media upload", |_| {
        server.snapshot().uploads.len() > attempts
    })?;
    terminal.pump(Duration::from_millis(800))?;
    terminal.wait_text(ERROR)?;
    terminal.wait_text("failed")?;
    account_flow::wait_draft(&mut terminal, "Keep restored queue draft")?;
    let retried = server.snapshot();
    terminal.require(
        retried.message_sends.is_empty(),
        "retrying a rejected attachment sent a Matrix message",
    )?;
    focus_failure(&mut terminal)?;
    terminal.send(b"x")?;
    terminal.wait_for(STEP, "keyboard x removes only the local failed attachment", |screen| {
        !screen.contents().contains("forced-upload-rejection.png")
    })?;
    terminal.pump(Duration::from_secs(1))?;
    let cancelled = server.snapshot();
    terminal.require(
        !terminal.text().contains("forced-upload-rejection.png") &&
            cancelled.uploads.len() == retried.uploads.len() &&
            cancelled.message_sends.is_empty(),
        "cancelled attachment reappeared, retried, or reached message send",
    )?;
    account_flow::wait_draft(&mut terminal, "Keep restored queue draft")?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "requires ODE_TEST_BINARY; synthetic loopback accounts and temporary passphrase profiles"]
fn multiple_failed_heads_allow_later_uploads_and_text_in_order_across_restart() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = MatrixFixture::start(MatrixOptions {
        reject_uploads: true,
        echo_sent_messages: true,
        ..Default::default()
    })?;
    let credentials = Credentials::new("@alice:example.invalid", "alice");
    let names = [
        "permanent-one.png",
        "later-valid-one.txt",
        "permanent-two.png",
        "later-valid-two.txt",
    ];
    let paths = names.map(|name| fixture.root().join(name));
    for path in &paths {
        fs::write(
            path,
            if path.extension().is_some_and(|extension| extension == "png") {
                PNG
            } else {
                b"Small valid attachment fixture\n"
            },
        )?;
    }
    let gate = ReleaseGate::closed();
    let mut terminal = launch(&fixture, &server, &credentials, "upload-unblocked-initial", false)?;
    attach(&mut terminal, &paths[0])?;
    terminal
        .wait_for(STEP, "the first permanent upload is rejected", |_| rejections(&server) > 0)?;
    wait_errors(&mut terminal, 1)?;
    let initial_rejected = rejections(&server);
    let initial_permanent_attempts = permanent_file_attempts(&server);
    server.set_reject_uploads(false);
    attach(&mut terminal, &paths[1])?;
    send_text(&mut terminal, "Text after first permanent upload")?;
    let first_expected = vec![
        names[1].to_owned(),
        "Text after first permanent upload".to_owned(),
    ];
    terminal.wait_for(
        STEP,
        "valid attachment and text send in order behind a permanent failure",
        |_| bodies(&server) == first_expected,
    )?;
    terminal.wait_text(names[0])?;
    terminal.wait_text(ERROR)?;
    terminal.pump(Duration::from_millis(800))?;
    terminal.require(
        rejections(&server) == initial_rejected &&
            permanent_file_attempts(&server) == initial_permanent_attempts,
        "later sends automatically retried a permanent failure",
    )?;

    server.set_reject_uploads(true);
    attach(&mut terminal, &paths[2])?;
    terminal.wait_for(
        STEP,
        "another failed head does not block a later rejected upload",
        |_| rejections(&server) > initial_rejected,
    )?;
    wait_errors(&mut terminal, 2)?;
    let failed_count = rejections(&server);
    let failed_attempts = permanent_file_attempts(&server);
    server.set_reject_uploads(false);
    server.set_upload_gate(Some(gate.0.clone()));
    let before_held = server.snapshot().uploads.len();
    attach(&mut terminal, &paths[3])?;
    terminal.wait_for(STEP, "a valid upload starts behind multiple failed heads", |_| {
        server.snapshot().uploads.len() > before_held
    })?;
    send_text(&mut terminal, "Text queued across restart")?;
    terminal.wait_text("Text queued across restart")?;
    terminal.require(
        bodies(&server) == first_expected,
        "the held attachment or queued text reached message send before restart",
    )?;
    // Graceful exit owns the issued upload until its response settles. Wait until shutdown
    // has disabled queue admission, then release that response; later event/text work must
    // remain durable for restart rather than being sent by the retiring client.
    terminal.send(b"\x11")?;
    terminal.wait_text("Finishing account requests before exiting")?;
    server.set_upload_gate(None);
    gate.0.release();
    terminal.wait_clean_exit()?;
    terminal.require(
        bodies(&server) == first_expected,
        "retiring queue sent later message requests before restart",
    )?;
    drop(terminal);
    let logins = server.snapshot().logins;
    let mut terminal = launch(&fixture, &server, &credentials, "upload-unblocked-restored", true)?;
    let expected = vec![
        names[1].to_owned(),
        "Text after first permanent upload".to_owned(),
        names[3].to_owned(),
        "Text queued across restart".to_owned(),
    ];
    terminal.wait_for(
        STEP,
        "restored failed heads permit the later attachment and text to finish in order",
        |_| bodies(&server) == expected,
    )?;
    terminal.pump(Duration::from_millis(800))?;
    terminal.require(
        rejections(&server) == failed_count &&
            permanent_file_attempts(&server) == failed_attempts &&
            server.snapshot().logins == logins,
        "restart automatically retried a permanent failure or required another password login",
    )?;
    terminal.wait_text(names[0])?;
    terminal.wait_text(names[2])?;
    wait_errors(&mut terminal, 2)?;
    let snapshot = server.snapshot();
    terminal.require(
        snapshot.message_sends.len() == expected.len() &&
            snapshot.message_sends.iter().all(|authorized| *authorized) &&
            snapshot.uploads.iter().all(|attempt| attempt.authorized),
        "queue progress bypassed Matrix authentication",
    )?;

    server.set_reject_uploads(true);
    focus_failure(&mut terminal)?;
    terminal.send(b"r")?;
    terminal.wait_for(STEP, "the retained failure remains explicitly retryable", |_| {
        rejections(&server) > failed_count
    })?;
    terminal.pump(Duration::from_millis(800))?;
    wait_errors(&mut terminal, 2)?;
    focus_failure(&mut terminal)?;
    terminal.send(b"x")?;
    terminal.wait_for(
        STEP,
        "the retained failure remains cancellable after later sends",
        |screen| screen.contents().matches(ERROR).count() == 1,
    )?;
    terminal.pump(Duration::from_millis(800))?;
    terminal.require(
        terminal.text().matches(ERROR).count() == 1 && bodies(&server) == expected,
        "retry/cancel changed or duplicated successful later sends",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "requires ODE_TEST_BINARY; throttles a synthetic16MiB upload without external services"]
fn genuine_upload_progress_covers_queued_waiting_sending_completion_and_failure() -> Result<()> {
    let fixture = Fixture::new()?;
    let server =
        MatrixFixture::start(MatrixOptions { echo_sent_messages: true, ..Default::default() })?;
    let credentials = Credentials::new("@alice:example.invalid", "alice");
    let first = fixture.root().join("slow-one.bin");
    let second = fixture.root().join("queued-two.txt");
    let failure = fixture.root().join("progress-failure.bin");
    fs::write(&first, vec![b'P'; 16 * 1024 * 1024])?;
    fs::write(&second, b"Small attachment queued after the slow upload\n")?;
    fs::write(&failure, vec![b'F'; 2 * 1024 * 1024])?;
    let upload_gate = ReleaseGate::closed();
    let message_gate = ReleaseGate::closed();
    let failure_gate = ReleaseGate::closed();
    let mut terminal = launch(&fixture, &server, &credentials, "upload-progress", false)?;
    draft(&mut terminal, "Keep upload progress draft")?;
    server.set_upload_read_delay(Duration::from_millis(15));
    server.set_upload_read_chunk(16 * 1024);
    server.set_upload_gate(Some(upload_gate.0.clone()));
    server.set_message_gate(Some(message_gate.0.clone()));
    attach(&mut terminal, &first)?;
    terminal.wait_for(
        STEP,
        "the real throttled upload paints partial percent and transferred/total bytes",
        |screen| {
            let (state, detail) = progress_card(screen, "slow-one.bin");
            let Some(percent) = partial_percent(&state) else {
                return false;
            };
            let Some(detail) = detail else {
                return false;
            };
            percent > 0 &&
                percent < 100 &&
                detail.current > 0.0 &&
                detail.current <= detail.total &&
                detail.total == (16 * 1024 * 1024) as f64 &&
                server
                    .snapshot()
                    .upload_reads
                    .iter()
                    .any(|read| read.received > 0 && read.received < read.total && !read.done)
        },
    )?;
    attach(&mut terminal, &second)?;
    terminal.wait_text("queued-two.txt")?;
    let (state, detail) = progress_card(terminal.screen(), "queued-two.txt");
    terminal.require(
        state.contains("queued") && !state.contains("uploading") && detail.is_none(),
        "the queued attachment borrowed the other upload's progress",
    )?;
    terminal.wait_for(
        Duration::from_secs(45),
        "the throttled fixture finishes reading its upload body",
        |_| server.snapshot().upload_reads.first().is_some_and(|read| read.done),
    )?;
    terminal.wait_for(
        STEP,
        "fully transferred media waits for the held server response",
        |screen| progress_card(screen, "slow-one.bin").0.contains("waiting for server"),
    )?;
    terminal.require(
        progress_card(terminal.screen(), "slow-one.bin").1.is_some() &&
            server.snapshot().message_requests.is_empty(),
        "waiting for server lost byte progress or prematurely sent an event",
    )?;
    server.set_upload_read_delay(Duration::ZERO);
    server.set_upload_gate(None);
    upload_gate.0.release();
    terminal.wait_for(STEP, "accepted media advances to the message-event endpoint", |_| {
        server
            .snapshot()
            .message_requests
            .iter()
            .any(|request| request.body.as_deref() == Some("slow-one.bin"))
    })?;
    terminal.wait_for(STEP, "sending the event clears transferred-byte detail", |screen| {
        let (state, detail) = progress_card(screen, "slow-one.bin");
        state.contains("sending") && detail.is_none()
    })?;
    server.set_message_gate(None);
    message_gate.0.release();
    terminal.wait_for(STEP, "both uploads finish in order", |_| {
        bodies(&server) == ["slow-one.bin", "queued-two.txt"]
    })?;
    terminal.pump(Duration::from_millis(500))?;
    for filename in ["slow-one.bin", "queued-two.txt"] {
        terminal.wait_text(filename)?;
        let (state, detail) = progress_card(terminal.screen(), filename);
        terminal.require(
            !["uploading", "waiting for server", "sending"]
                .iter()
                .any(|label| state.contains(label)) &&
                detail.is_none(),
            "a completed attachment retained active upload progress",
        )?;
    }
    account_flow::wait_draft(&mut terminal, "Keep upload progress draft")?;

    server.set_reject_uploads(true);
    server.set_upload_gate(Some(failure_gate.0.clone()));
    attach(&mut terminal, &failure)?;
    terminal.wait_for(
        STEP,
        "the failure case first transfers bytes and waits for a response",
        |screen| {
            progress_card(screen, "progress-failure.bin")
                .0
                .contains("waiting for server")
        },
    )?;
    server.set_upload_gate(None);
    failure_gate.0.release();
    terminal.wait_text_for(STEP, ERROR)?;
    terminal.wait_for(STEP, "permanent upload failure clears active progress", |screen| {
        let (state, detail) = progress_card(screen, "progress-failure.bin");
        state.contains("failed") && detail.is_none()
    })?;
    let attempts = server.snapshot().uploads.len();
    terminal.pump(Duration::from_secs(1))?;
    terminal.require(
        server.snapshot().uploads.len() == attempts &&
            server.snapshot().message_contents.len() == 2,
        "a failed upload automatically retried or sent a message event",
    )?;
    account_flow::wait_draft(&mut terminal, "Keep upload progress draft")?;
    terminal.quit_cleanly()
}

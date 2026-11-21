//! Opt-in measurements of a real signed-in ode process. No timing thresholds or personal accounts.
//! Run the terminal driver with `--cases tests/terminal-harness/baseline-cases.json` on a quiet host.
//! The safe JSON measurement file is under the scenario's ODE_TEST_ARTIFACTS directory.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, Media, Room};
use ode_terminal_harness::{Fixture, Terminal};
use serde_json::{Value, json};

#[path = "support/account_flow.rs"]
pub mod account_flow;

const ROOMS: usize = 10;
const INITIAL_EVENTS: usize = 200;
const HISTORY_EVENTS: usize = 80;
const MEMBERS: usize = 10;
const IDLE_WINDOW: Duration = Duration::from_secs(12);
const SYNC_DELAY: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug)]
struct Metrics {
    cpu_seconds: f64,
    rss_bytes: u64,
}

#[cfg(target_os = "linux")]
fn process_metrics(pid: u32) -> Result<Metrics> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let fields: Vec<_> = stat
        .rsplit_once(')')
        .context("Malformed child stat")?
        .1
        .split_whitespace()
        .collect();
    let ticks = fields.get(11).context("Missing child utime")?.parse::<u64>()? +
        fields.get(12).context("Missing child stime")?.parse::<u64>()?;
    // sysconf has no side effects and these constants query this host's process accounting units.
    let frequency = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    ensure!(frequency > 0 && page_size > 0, "Missing process accounting units");
    let memory = fs::read_to_string(format!("/proc/{pid}/statm"))?;
    let resident = memory
        .split_whitespace()
        .nth(1)
        .context("Missing child RSS")?
        .parse::<u64>()?;
    Ok(Metrics {
        cpu_seconds: ticks as f64 / frequency as f64,
        rss_bytes: resident * page_size as u64,
    })
}

#[cfg(target_os = "macos")]
fn process_metrics(pid: u32) -> Result<Metrics> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-p", &pid.to_string(), "-o", "time=", "-o", "rss="])
        .output()?;
    ensure!(output.status.success(), "Could not sample owned child process");
    let output = std::str::from_utf8(&output.stdout).context("Invalid process metrics encoding")?;
    let mut fields = output.split_whitespace();
    let cpu_seconds = cpu_time(fields.next().context("Missing child CPU time")?)?;
    let rss = fields.next().context("Missing child RSS")?.parse::<u64>()?;
    ensure!(fields.next().is_none(), "Unexpected child process metric columns");
    Ok(Metrics { cpu_seconds, rss_bytes: rss * 1024 })
}

#[cfg(target_os = "macos")]
fn cpu_time(value: &str) -> Result<f64> {
    let (days, clock) = match value.split_once('-') {
        Some((days, clock)) => (days.parse::<u64>()?, clock),
        None => (0, value),
    };
    let mut result = days as f64 * 86400.0;
    let fields: Vec<_> = clock.split(':').collect();
    ensure!((2..=3).contains(&fields.len()), "Unexpected child CPU clock format");
    for (index, value) in fields.iter().rev().enumerate() {
        let number = value.parse::<f64>()?;
        ensure!(number.is_finite() && number >= 0.0, "Invalid child CPU clock value");
        result += number * 60.0_f64.powi(index as i32);
    }
    Ok(result)
}

fn binary_identity() -> Result<Value> {
    let path =
        PathBuf::from(std::env::var_os("ODE_TEST_BINARY").context("Missing measured binary")?);
    let profile = match path
        .parent()
        .and_then(|parent| parent.file_name())
        .and_then(|name| name.to_str())
    {
        Some("debug") => "debug",
        Some("release") => "release",
        _ => "custom",
    };
    let output = std::process::Command::new(&path).arg("--version").output()?;
    ensure!(output.status.success(), "Measured binary did not report its version");
    let version = std::str::from_utf8(&output.stdout)?.trim();
    ensure!(
        version.starts_with("ode ") &&
            version.len() <= 128 &&
            version.chars().all(|character| {
                character.is_ascii_alphanumeric() ||
                    matches!(character, ' ' | '.' | '-' | '_' | '(' | ')' | '+')
            }),
        "Measured binary reported an unexpected version format"
    );
    Ok(json!({"profile":profile,"version":version}))
}

fn room_id(index: usize) -> String {
    format!("!live-baseline-{index:02}:example.invalid")
}
fn room_name(index: usize) -> String {
    format!("Baseline room {index:02}")
}
fn marker(index: usize) -> String {
    if index == 0 {
        "Local conversation for alice".into()
    } else {
        format!("Newest room {index:02} event")
    }
}
fn message(index: usize, event: usize, history: bool, content: Value) -> Value {
    json!({"type":"m.room.message","event_id":format!("$live-{index}-{history}-{event}"),
        "sender":"@alice:example.invalid","origin_server_ts":1_700_000_000_000u64 + if history {event} else {event+HISTORY_EVENTS} as u64,
        "content":content})
}
fn png(index: usize) -> Result<Vec<u8>> {
    let image = image::RgbaImage::from_fn(320, 240, |x, y| {
        image::Rgba([
            ((x + index as u32 * 20) % 255) as u8,
            (y % 255) as u8,
            160,
            255,
        ])
    });
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image).write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}
fn server() -> Result<MatrixFixture> {
    let mut rooms = BTreeMap::new();
    let mut media = BTreeMap::new();
    for index in 0..ROOMS {
        let id = room_id(index);
        let state_event = |kind: &str, key: &str, content: Value| {
            json!({
            "type":kind,"state_key":key,"event_id":format!("$live-state-{index}-{kind}-{key}"),
            "sender":"@alice:example.invalid","origin_server_ts":1_600_000_000_000u64,"content":content})
        };
        let mut state = vec![
            state_event(
                "m.room.create",
                "",
                json!({"creator":"@alice:example.invalid","room_version":"10"}),
            ),
            state_event("m.room.name", "", json!({"name":room_name(index)})),
        ];
        for member in 0..MEMBERS {
            let user = if member == 0 {
                "@alice:example.invalid".into()
            } else {
                format!("@reader-{member}:example.invalid")
            };
            state.push(state_event(
                "m.room.member",
                &user,
                json!({"membership":"join","displayname":format!("Reader {member}")}),
            ));
        }
        let mut timeline: Vec<_> = (0..INITIAL_EVENTS-2).map(|event|message(index,event,false,
            json!({"msgtype":"m.text","body":format!("Room {index:02} text {event:03} synthetic conversation https://example.invalid/reference")}))).collect();
        let bytes = png(index)?;
        let image_id = format!("live-image-{index}");
        timeline.push(message(index,INITIAL_EVENTS-2,false,json!({"msgtype":"m.image","body":format!("baseline-{index:02}.png"),
            "url":format!("mxc://example.invalid/{image_id}"),"info":{"mimetype":"image/png","w":320,"h":240,"size":bytes.len()}})));
        timeline.push(message(
            index,
            INITIAL_EVENTS - 1,
            false,
            json!({"msgtype":"m.text","body":marker(index)}),
        ));
        media.insert(image_id, Media { content_type: "image/png".into(), bytes });
        rooms.insert(id, Room { state, timeline, ..Default::default() });
    }
    let server = MatrixFixture::start(MatrixOptions { rooms, media, ..Default::default() })?;
    server.set_sync_delay(SYNC_DELAY)?;
    server.set_incremental_sync(true);
    for index in 0..ROOMS {
        let history = (0..HISTORY_EVENTS)
            .rev()
            .map(|event| {
                message(
                    index,
                    event,
                    true,
                    json!({
            "msgtype":"m.text","body":format!("Historical room {index:02} event {event:03}")}),
                )
            })
            .collect();
        server.set_room_history(&room_id(index), history)?;
    }
    Ok(server)
}
fn wait_observed(
    terminal: &mut Terminal,
    description: &str,
    predicate: impl Fn() -> bool,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(35);
    while !predicate() {
        terminal.pump(Duration::from_millis(30))?;
        if Instant::now() >= deadline || terminal.process_exited()? {
            return terminal.require(false, description);
        }
    }
    Ok(())
}
fn painted_image(screen: &vt100::Screen) -> bool {
    let (rows, columns) = screen.size();
    (0..rows.get()).any(|row| {
        (0..columns.get()).any(|column| {
            screen.cell(row, column).is_some_and(|cell| {
                cell.contents().chars().any(|glyph| matches!(glyph, '▀' | '▄' | '█')) &&
                    [cell.fgcolor(), cell.bgcolor()]
                        .iter()
                        .any(|color| matches!(color, vt100::Color::Rgb(_, _, 160)))
            })
        })
    })
}

fn scroll_until(
    terminal: &mut Terminal,
    key: &[u8],
    description: &str,
    predicate: impl Fn(&vt100::Screen) -> bool,
) -> Result<()> {
    // Home/End are editor keys, not message-navigation bindings. Drive actual conversation
    // PageUp/PageDown actions and wait for painted evidence after each bounded step.
    for _ in 0..32 {
        if predicate(terminal.screen()) {
            return Ok(());
        }
        terminal.send(key)?;
        terminal.pump(Duration::from_millis(150))?;
    }
    terminal.require(predicate(terminal.screen()), description)
}

fn image_count(server: &MatrixFixture) -> usize {
    server
        .snapshot()
        .media_requests
        .values()
        .filter(|requests| requests.iter().any(|authorized| *authorized))
        .count()
}
fn idle(terminal: &mut Terminal, server: &MatrixFixture, label: &str) -> Result<Value> {
    let pid = terminal.process_id()?;
    let before = process_metrics(pid)?;
    let before_sync = server.snapshot().sequence;
    let before_output = terminal.output_bytes();
    let start = Instant::now();
    let mut samples = Vec::new();
    while start.elapsed() < IDLE_WINDOW {
        terminal.pump(Duration::from_millis(250))?;
        ensure!(!terminal.process_exited()?, "Measured child exited during idle window");
        let current = process_metrics(pid)?;
        samples.push(json!({"elapsed_ms":start.elapsed().as_millis(),"rss_bytes":current.rss_bytes,"process_cpu_seconds":current.cpu_seconds}));
    }
    let after = process_metrics(pid)?;
    let elapsed = start.elapsed().as_secs_f64();
    let after_sync = server.snapshot().sequence;
    terminal.require(
        after_sync > before_sync,
        "live idle window did not complete Matrix sync requests",
    )?;
    Ok(
        json!({"stage":label,"elapsed_seconds":elapsed,"process_cpu_seconds":after.cpu_seconds-before.cpu_seconds,
        "cpu_percent_one_core":100.0*(after.cpu_seconds-before.cpu_seconds)/elapsed,
        "rss_start_bytes":before.rss_bytes,"rss_end_bytes":after.rss_bytes,
        "successful_sync_responses":after_sync-before_sync,"terminal_output_bytes":terminal.output_bytes()-before_output,"samples":samples}),
    )
}
fn launch(fixture: &Fixture, name: &str, login: bool) -> Result<Terminal> {
    let mut terminal =
        Terminal::spawn(fixture, name, if login { &["--login"] } else { &[] }, 120, 44)?;
    terminal.set_session_timeout(Duration::from_secs(300));
    Ok(terminal)
}

#[test]
#[ignore = "opt-in live process baseline; signed-in synthetic 10-room account; run on a quiet host"]
fn live_process_idle_activity_startup_and_reconnect_baseline() -> Result<()> {
    let identity = binary_identity()?;
    let fixture = Fixture::new()?;
    let server = server()?;
    let source = fs::read_to_string(fixture.config())? +
        &format!("\n[settings]\ndefault_room = '{}'\nrequest_timeout = 5\n", room_id(0));
    fs::write(fixture.config(), source)?;
    let credentials = account_flow::Credentials::new("@alice:example.invalid", "alice");
    let cold = Instant::now();
    let mut first = launch(&fixture, "live-baseline-cold", true)?;
    account_flow::sign_in(&mut first, &server, &credentials)?;
    first.wait_text("Connected")?;
    let cold_start_ms = cold.elapsed().as_millis();
    first.quit_cleanly()?;
    drop(first);
    let restored = Instant::now();
    let mut terminal = launch(&fixture, "live-baseline-restored", false)?;
    account_flow::wait_connected(&mut terminal, &server, &credentials)?;
    terminal.wait_text("Connected")?;
    let restored_start_ms = restored.elapsed().as_millis();
    terminal.wait_for(
        Duration::from_secs(20),
        "the initial real PNG preview settles",
        |screen| !screen.contents().contains("Loading image") && painted_image(screen),
    )?;
    wait_observed(&mut terminal, "the initial room preview downloads", || {
        image_count(&server) > 0
    })?;
    let settled_sync = server.snapshot().sequence;
    wait_observed(&mut terminal, "twelve unchanged sync responses warm the active worker", || {
        server.snapshot().sequence >= settled_sync + 12
    })?;
    let before_activity = idle(&mut terminal, &server, "idle_before_room_activity")?;
    let before_memory = process_metrics(terminal.process_id()?)?;
    let activity = Instant::now();
    let mut visits = 0;
    for _ in 0..3 {
        for index in 0..ROOMS {
            terminal.click(&room_name(index))?;
            terminal.wait_text(&marker(index))?;
            terminal.wait_for(
                Duration::from_secs(20),
                "the visited room paints its real PNG",
                |screen| !screen.contents().contains("Loading image") && painted_image(screen),
            )?;
            wait_observed(&mut terminal, "the visited room image downloads", || {
                server.snapshot().media_requests[&format!("live-image-{index}")]
                    .iter()
                    .any(|authorized| *authorized)
            })?;
            visits += 1;
        }
    }
    terminal.click(&room_name(0))?;
    terminal.wait_for(
        Duration::from_secs(20),
        "room zero's conversation settles before paging",
        |screen| {
            let text = screen.contents();
            text.contains(&marker(0)) &&
                !text.contains("Loading conversation") &&
                painted_image(screen)
        },
    )?;
    terminal.send(b"\x0b")?;
    terminal.wait_text("Esc compose")?;
    scroll_until(
        &mut terminal,
        b"\x1b[5~",
        "the earlier-messages control becomes visible",
        |screen| {
            let text = screen.contents();
            text.contains("Load earlier messages") && !text.contains("Loading conversation")
        },
    )?;
    terminal.click("Load earlier messages")?;
    wait_observed(&mut terminal, "history pagination reaches the fixture", || {
        server.snapshot().history_events_served > 0
    })?;
    scroll_until(&mut terminal, b"\x1b[5~", "older history is actually painted", |screen| {
        screen.contents().contains("Historical room 00")
    })?;
    scroll_until(
        &mut terminal,
        b"\x1b[6~",
        "the latest conversation and image return",
        |screen| screen.contents().contains(&marker(0)) && painted_image(screen),
    )?;
    terminal.send(b"\x1b")?;
    terminal.wait_for(
        Duration::from_secs(10),
        "Escape returns focus to the composer",
        |screen| !screen.contents().contains("Esc compose"),
    )?;
    let activity_ms = activity.elapsed().as_millis();
    let after_memory = process_metrics(terminal.process_id()?)?;
    let after_activity = idle(&mut terminal, &server, "idle_after_room_activity")?;
    server.set_sync_unavailable(true);
    terminal.wait_text_for(Duration::from_secs(35), "Disconnected")?;
    let failures = server
        .snapshot()
        .requests
        .iter()
        .filter(|request| request.path.ends_with("/sync") && request.status == 503)
        .count();
    terminal.require(failures > 0, "the reconnect fixture did not actually fail sync")?;
    let recovery_delay = Duration::from_millis(600);
    server.set_sync_delay(recovery_delay)?;
    let recovery = Instant::now();
    server.set_sync_unavailable(false);
    terminal.wait_text_for(Duration::from_secs(35), "Connected")?;
    let reconnect_ms = recovery.elapsed().as_millis();
    let snapshot = server.snapshot();
    terminal.require(
        snapshot.logins.get(&credentials.user) == Some(&1),
        "restoring/reconnecting performed a new password login",
    )?;
    terminal.require(
        snapshot.message_sends.is_empty(),
        "baseline navigation sent an unexpected Matrix message",
    )?;
    let metrics = json!({"schema":1,"binary":identity,"os":std::env::consts::OS,"arch":std::env::consts::ARCH,"viewport":{"columns":120,"rows":44},
        "workload":{"rooms":ROOMS,"members_per_room":MEMBERS,"initial_events_per_room":INITIAL_EVENTS,"history_events_available_per_room":HISTORY_EVENTS,
            "history_events_served":snapshot.history_events_served,"image_sources":ROOMS,"image_dimensions":[320,240],"visited_rooms":ROOMS,"room_visits":visits,
            "authenticated_image_sources_requested":image_count(&server),"warmup_unchanged_sync_responses":12,"steady_sync_response_delay_ms":SYNC_DELAY.as_millis(),"recovery_sync_response_delay_ms":recovery_delay.as_millis()},
        "scripted_first_signin_ms":cold_start_ms,"restored_startup_including_scripted_passphrase_ms":restored_start_ms,
        "idle_before":before_activity,"activity":{"elapsed_ms":activity_ms,"rss_before_bytes":before_memory.rss_bytes,"rss_after_bytes":after_memory.rss_bytes,
            "process_cpu_seconds":after_memory.cpu_seconds-before_memory.cpu_seconds},"idle_after":after_activity,
        "reconnect_after_outage_release_ms":reconnect_ms,"failed_sync_responses":failures,
        "limitations":["RSS includes live allocations, allocator retention and resident mappings; it is not a count of live application objects.",
            "The fixture supplies ten rooms with full initial timelines, then unchanged incremental sync responses; it is not a production homeserver or large-account scale workload.",
            "CPU accounting is for the owned ode process only; terminal output bytes are an activity proxy, not backend snapshot construction counts.",
            "Startup includes deterministic form/passphrase automation and KDF work; reconnect includes SDK retry/backoff plus controlled server response delay."]});
    terminal.quit_cleanly()?;
    let directory =
        std::env::var_os("ODE_TEST_ARTIFACTS")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/live-baseline")
            });
    fs::create_dir_all(&directory)?;
    fs::write(directory.join("live-process-baseline.json"), serde_json::to_vec_pretty(&metrics)?)?;
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn process_cpu_clock_parser_handles_minutes_hours_and_days() -> Result<()> {
    assert!((cpu_time("00:05.21")? - 5.21).abs() < 0.0001);
    assert!((cpu_time("02:03:04")? - 7384.0).abs() < 0.0001);
    assert!((cpu_time("1-02:03:04")? - 93784.0).abs() < 0.0001);
    assert!(cpu_time("invalid").is_err());
    Ok(())
}

#[test]
fn process_metric_reader_observes_only_the_requested_process() -> Result<()> {
    let metrics = process_metrics(std::process::id())?;
    ensure!(
        metrics.rss_bytes > 0 && metrics.cpu_seconds.is_finite() && metrics.cpu_seconds >= 0.0,
        "Process accounting returned invalid values"
    );
    Ok(())
}

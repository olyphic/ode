//! Opt-in measurements of a real signed-in ode process. No timing thresholds or personal accounts.
//! Run the terminal driver with `--cases tests/terminal-harness/baseline-cases.json` on a quiet host.
//! Longer steady cases use `--cases tests/terminal-harness/steady-idle-cases.json --timeout 600`.
//! The driver runs cases serially; prebuild before collecting and avoid concurrent workloads.
//! The safe JSON measurement file is under the scenario's ODE_TEST_ARTIFACTS directory.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, MatrixSnapshot, Media, Room};
use ode_terminal_harness::{Fixture, Terminal};
use serde_json::{Value, json};

#[path = "support/account_flow.rs"]
pub mod account_flow;

const ROOMS: usize = 10;
const INITIAL_EVENTS: usize = 200;
const HISTORY_EVENTS: usize = 80;
const MEMBERS: usize = 10;
// Longer steady samples reduce process-CPU tick rounding; four-second navigation
// checkpoints remain unchanged. The original scenario has a 300-second session budget.
const IDLE_WINDOW: Duration = Duration::from_secs(30);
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
    server_with_images(true)
}

fn server_with_images(images: bool) -> Result<MatrixFixture> {
    server_with_room_count(images, ROOMS)
}

fn server_with_room_count(images: bool, room_count: usize) -> Result<MatrixFixture> {
    let mut rooms = BTreeMap::new();
    let mut media = BTreeMap::new();
    for index in 0..room_count {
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
        if images {
            let bytes = png(index)?;
            let image_id = format!("live-image-{index}");
            timeline.push(message(index,INITIAL_EVENTS-2,false,json!({"msgtype":"m.image","body":format!("baseline-{index:02}.png"),
                "url":format!("mxc://example.invalid/{image_id}"),"info":{"mimetype":"image/png","w":320,"h":240,"size":bytes.len()}})));
            media.insert(image_id, Media { content_type: "image/png".into(), bytes });
        } else {
            timeline.push(message(
                index,
                INITIAL_EVENTS - 2,
                false,
                json!({"msgtype":"m.text","body":"Text-only control in place of image"}),
            ));
        }
        timeline.push(message(
            index,
            INITIAL_EVENTS - 1,
            false,
            json!({"msgtype":"m.text","body":marker(index)}),
        ));
        rooms.insert(id, Room { state, timeline, ..Default::default() });
    }
    let server = MatrixFixture::start(MatrixOptions { rooms, media, ..Default::default() })?;
    server.set_sync_delay(SYNC_DELAY)?;
    server.set_incremental_sync(true);
    for index in 0..room_count {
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

fn historical_count(server: &MatrixFixture, index: usize) -> usize {
    server
        .snapshot()
        .history_ids_served
        .get(&room_id(index))
        .map_or(0, BTreeSet::len)
}

fn hydrate_profile_history(
    terminal: &mut Terminal,
    server: &MatrixFixture,
    index: usize,
) -> Result<()> {
    for attempt in 0..4 {
        let previous = historical_count(server, index);
        if attempt > 0 && previous == HISTORY_EVENTS {
            break;
        }
        terminal.focus_composer()?; // Composer focus leaves PageUp on the conversation scroll path.
        scroll_until(terminal, b"\x1b[5~", "room history control becomes visible", |screen| {
            (attempt > 0 && historical_count(server, index) == HISTORY_EVENTS) ||
                screen.contents().contains("Load earlier messages")
        })?;
        if attempt > 0 && historical_count(server, index) == HISTORY_EVENTS {
            break;
        }
        terminal.click("Load earlier messages")?;
        terminal.focus_composer()?;
        if previous == HISTORY_EVENTS {
            break;
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        while historical_count(server, index) <= previous && Instant::now() < deadline {
            terminal.pump(Duration::from_millis(50))?;
            terminal.require(
                !terminal.text().contains("Could not load history"),
                "profile history request succeeds",
            )?;
        }
    }
    let expected: BTreeSet<_> = (0..HISTORY_EVENTS)
        .map(|event| format!("$live-{index}-true-{event}"))
        .collect();
    terminal.require(
        server.snapshot().history_ids_served.get(&room_id(index)) == Some(&expected),
        "all eighty distinct older events must be served for this room",
    )?;
    terminal.focus_composer()?;
    scroll_until(terminal, b"\x1b[5~", "the oldest fetched event is actually painted", |screen| {
        screen
            .contents()
            .contains(&format!("Historical room {index:02} event 000"))
    })?;
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.paste("Jump to latest messages")?;
    terminal.send(b"\r")?;
    terminal.wait("the live-return command closes the palette", |screen| {
        !screen.contents().contains("Command palette")
    })?;
    terminal.wait_text(&marker(index))
}
fn idle(terminal: &mut Terminal, server: &MatrixFixture, label: &str) -> Result<Value> {
    idle_for(terminal, server, label, IDLE_WINDOW)
}

fn crypto_key_requests(snapshot: &MatrixSnapshot) -> (usize, usize) {
    let queries = snapshot
        .requests
        .iter()
        .filter(|request| request.method == "POST" && request.path.ends_with("/keys/query"))
        .count();
    let uploads = snapshot
        .requests
        .iter()
        .filter(|request| request.method == "POST" && request.path.ends_with("/keys/upload"))
        .count();
    (queries, uploads)
}

fn idle_for(
    terminal: &mut Terminal,
    server: &MatrixFixture,
    label: &str,
    window: Duration,
) -> Result<Value> {
    let pid = terminal.process_id()?;
    let before = process_metrics(pid)?;
    let before_snapshot = server.snapshot();
    let before_sync = before_snapshot.sequence;
    let (before_key_queries, before_key_uploads) = crypto_key_requests(&before_snapshot);
    let before_output = terminal.output_bytes();
    let start = Instant::now();
    let mut samples = Vec::new();
    let mut previous_cpu = before.cpu_seconds;
    while start.elapsed() < window {
        terminal.pump(Duration::from_millis(250))?;
        ensure!(!terminal.process_exited()?, "Measured child exited during idle window");
        let current = process_metrics(pid)?;
        ensure!(
            current.cpu_seconds.is_finite() && current.cpu_seconds >= previous_cpu,
            "Owned process CPU accounting moved backwards or became invalid"
        );
        previous_cpu = current.cpu_seconds;
        samples.push(json!({"elapsed_ms":start.elapsed().as_millis(),"rss_bytes":current.rss_bytes,"process_cpu_seconds":current.cpu_seconds}));
    }
    let after = process_metrics(pid)?;
    let elapsed = start.elapsed().as_secs_f64();
    ensure!(
        after.cpu_seconds.is_finite() &&
            after.cpu_seconds >= previous_cpu &&
            before.cpu_seconds.is_finite() &&
            before.cpu_seconds >= 0.0 &&
            elapsed.is_finite() &&
            elapsed > 0.0,
        "Invalid owned process CPU sample boundaries"
    );
    let after_snapshot = server.snapshot();
    let after_sync = after_snapshot.sequence;
    let (after_key_queries, after_key_uploads) = crypto_key_requests(&after_snapshot);
    ensure!(
        after_key_queries >= before_key_queries && after_key_uploads >= before_key_uploads,
        "Fixture crypto request counters moved backwards"
    );
    terminal.require(
        after_sync > before_sync,
        "live idle window did not complete Matrix sync requests",
    )?;
    Ok(
        json!({"stage":label,"elapsed_seconds":elapsed,"process_cpu_seconds":after.cpu_seconds-before.cpu_seconds,
        "cpu_percent_one_core":100.0*(after.cpu_seconds-before.cpu_seconds)/elapsed,
        "rss_start_bytes":before.rss_bytes,"rss_end_bytes":after.rss_bytes,
        "successful_sync_responses":after_sync-before_sync,"terminal_output_bytes":terminal.output_bytes()-before_output,
        "crypto_key_requests":{"queries":after_key_queries-before_key_queries,"uploads":after_key_uploads-before_key_uploads,
            "scope":"all POST /keys/query and /keys/upload attempts completed at the fixture during this window, regardless of response status"},"samples":samples}),
    )
}

// Each case is a fresh synthetic process. Its three windows per phase are sequential
// observations of that same process, not independent process-level replications.
#[test]
#[ignore = "opt-in quiet-host steady idle: 10 rooms, text, six thirty-second windows"]
fn live_process_steady_idle_small_text() -> Result<()> {
    steady_idle_profile(ROOMS, false)
}

#[test]
#[ignore = "opt-in quiet-host steady idle: 10 rooms, PNGs, six thirty-second windows"]
fn live_process_steady_idle_small_images() -> Result<()> {
    steady_idle_profile(ROOMS, true)
}

#[test]
#[ignore = "opt-in quiet-host steady idle: 100 rooms, text, six thirty-second windows"]
fn live_process_steady_idle_large_text() -> Result<()> {
    steady_idle_profile(100, false)
}

#[test]
#[ignore = "opt-in quiet-host steady idle: 100 rooms, PNGs, six thirty-second windows"]
fn live_process_steady_idle_large_images() -> Result<()> {
    steady_idle_profile(100, true)
}

fn settle_steady_idle(
    terminal: &mut Terminal,
    server: &MatrixFixture,
    phase: &str,
    progress: &mut Vec<Value>,
) -> Result<Value> {
    let start = Instant::now();
    let before_sync = server.snapshot().sequence;
    let minimum_settle = idle_for(
        terminal,
        server,
        &format!("{phase}_settling_not_budgeted"),
        Duration::from_secs(30),
    )?;
    record_steady_progress(progress, &format!("{phase}_minimum_settle"), &minimum_settle)?;
    let settled_sync = server.snapshot().sequence;
    wait_observed(terminal, "twelve further unchanged sync replies complete settling", || {
        server.snapshot().sequence >= settled_sync + 12
    })?;
    let after_sync = server.snapshot().sequence;
    let settled = json!({
        "elapsed_seconds":start.elapsed().as_secs_f64(),
        "successful_sync_responses":after_sync-before_sync,
        "additional_successful_sync_responses":after_sync-settled_sync,
        "minimum_settle":minimum_settle,
        "scope":"fixed thirty-second settling plus twelve additional unchanged sync replies; not proof that every SDK cleanup task has quiesced"
    });
    record_steady_progress(progress, &format!("{phase}_settled"), &settled)?;
    Ok(settled)
}

fn record_steady_progress(progress: &mut Vec<Value>, stage: &str, value: &Value) -> Result<()> {
    // Called only after a timed interval finishes. This preserves completed measurements
    // through a later interruption without adding file I/O inside an owned CPU window.
    progress.push(json!({"stage":stage,"value":value}));
    let directory = PathBuf::from(
        std::env::var_os("ODE_TEST_ARTIFACTS")
            .context("Missing steady idle artifacts directory")?,
    );
    fs::create_dir_all(&directory)?;
    let pending = directory.join("steady-idle-progress.pending.json");
    fs::write(
        &pending,
        serde_json::to_vec_pretty(&json!({"schema":1,"complete":stage=="complete",
            "scope":"safe partial measurements; progress writes occur outside timed CPU intervals",
            "records":progress}))?,
    )?;
    fs::rename(pending, directory.join("steady-idle-progress.json"))?;
    Ok(())
}

fn steady_idle_windows(
    terminal: &mut Terminal,
    server: &MatrixFixture,
    phase: &str,
    progress: &mut Vec<Value>,
) -> Result<Vec<Value>> {
    (1..=3)
        .map(|index| {
            let stage = format!("steady_{phase}_{index}");
            let value = idle(terminal, server, &stage)?;
            record_steady_progress(progress, &stage, &value)?;
            Ok(value)
        })
        .collect()
}

fn steady_idle_profile(room_count: usize, images: bool) -> Result<()> {
    ensure!(matches!(room_count, ROOMS | 100), "Unexpected steady idle account shape");
    let identity = binary_identity()?;
    let fixture = Fixture::new()?;
    let server = server_with_room_count(images, room_count)?;
    server.set_coherent_device_keys(true);
    fs::write(
        fixture.config(),
        fs::read_to_string(fixture.config())? +
            &format!("\n[settings]\ndefault_room = '{}'\nrequest_timeout = 5\n", room_id(0)),
    )?;
    let credentials = account_flow::Credentials::new("@alice:example.invalid", "alice");
    let variant = if images { "with_images" } else { "text_only" };
    let mut progress = Vec::new();
    record_steady_progress(
        &mut progress,
        "profile",
        &json!({
            "binary":identity,"rooms":room_count,"variant":variant,
            "initial_events_per_room":INITIAL_EVENTS,"members_per_room":MEMBERS,
            "crypto_fixture_mode":"coherent_uploaded_public_device_keys",
            "steady_sync_response_delay_ms":SYNC_DELAY.as_millis()
        }),
    )?;
    let mut terminal = launch(&fixture, &format!("steady-{room_count}-{variant}"), true)?;
    terminal.set_session_timeout(Duration::from_secs(600));
    account_flow::sign_in(&mut terminal, &server, &credentials)?;
    terminal.wait_text("Connected")?;
    if images {
        terminal.wait_for(
            Duration::from_secs(20),
            "the initial PNG paints before settling",
            |screen| !screen.contents().contains("Loading image") && painted_image(screen),
        )?;
        wait_observed(&mut terminal, "the initial image download completes", || {
            image_count(&server) > 0
        })?;
    }
    let before_settling =
        settle_steady_idle(&mut terminal, &server, "before_activity", &mut progress)?;
    let before_activity =
        steady_idle_windows(&mut terminal, &server, "before_activity", &mut progress)?;
    let before_images = image_count(&server);
    let activity = Instant::now();
    // These ten room headings fit in the sidebar at the fixed viewport. Starting at
    // room one and returning to zero makes all ten actions actual room changes.
    let visited: Vec<_> = (1..ROOMS).chain(std::iter::once(0)).collect();
    for &index in &visited {
        terminal.click(&room_name(index))?;
        terminal.wait_text(&marker(index))?;
        if images {
            wait_observed(&mut terminal, "the selected image download completes", || {
                server
                    .snapshot()
                    .media_requests
                    .get(&format!("live-image-{index}"))
                    .is_some_and(|requests| requests.iter().any(|authorized| *authorized))
            })?;
            terminal.wait_for(
                Duration::from_secs(20),
                "the visited PNG actually paints",
                |screen| !screen.contents().contains("Loading image") && painted_image(screen),
            )?;
        }
    }
    let activity_ms = activity.elapsed().as_millis();
    let after_images = image_count(&server);
    terminal.require(
        after_images == if images { ROOMS } else { 0 },
        "steady profile must download exactly the ten visited PNGs, or no image media for text",
    )?;
    let after_settling =
        settle_steady_idle(&mut terminal, &server, "after_activity", &mut progress)?;
    let after_activity =
        steady_idle_windows(&mut terminal, &server, "after_activity", &mut progress)?;
    let snapshot = server.snapshot();
    terminal.require(
        snapshot.logins.get(&credentials.user) == Some(&1),
        "steady profile unexpectedly performed another password login",
    )?;
    terminal.require(snapshot.message_sends.is_empty(), "steady profile must not send messages")?;
    let metrics = json!({
        "schema":1,"binary":identity,"os":std::env::consts::OS,"arch":std::env::consts::ARCH,
        "viewport":{"columns":120,"rows":44},"variant":variant,
        "crypto_fixture":{"mode":"coherent_uploaded_public_device_keys","enabled":true,
            "expected_settled_key_queries_per_window":0,"expected_settled_key_uploads_per_window":0,
            "scope":"retain actual authenticated SDK public device-key uploads; query only requested users/devices, including explicit empty results for users with no known devices; crypto processing remains enabled"},
        "workload":{
            "rooms":room_count,"members_per_room":MEMBERS,"initial_events_per_room":INITIAL_EVENTS,
            "total_initial_events":room_count*INITIAL_EVENTS,"room_membership_state_entries":room_count*MEMBERS,
            "distinct_member_users":MEMBERS,"image_sources_available":if images {room_count} else {0},
            "image_dimensions":if images {json!([320,240])} else {Value::Null},
            "visited_rooms":ROOMS,"visited_room_indices":visited,"room_visits":ROOMS,
            "authenticated_image_sources_before_activity":before_images,
            "authenticated_image_sources_after_activity":after_images,
            "history_events_available_per_room":HISTORY_EVENTS,"history_events_served":snapshot.history_events_served,
            "unique_history_events_served":snapshot.history_ids_served.values().map(BTreeSet::len).sum::<usize>(),
            "history_hydration":"no explicit history navigation in this steady-idle scenario; actual endpoint deliveries recorded",
            "steady_sync_response_delay_ms":SYNC_DELAY.as_millis(),"request_timeout_seconds":5
        },
        "windows_per_phase":3,"window_seconds":IDLE_WINDOW.as_secs(),
        "window_relationship":"sequential windows in the same owned process, not independent process replications",
        "before_settling":before_settling,"idle_before":before_activity,
        "activity_elapsed_ms":activity_ms,
        "after_settling":after_settling,"idle_after":after_activity,
        "limitations":[
            "Owned-process CPU is normalized to one core; fixture server and terminal-driver CPU are excluded.",
            "No timing threshold is asserted here; budget interpretation and any fresh-process confirmation belong to the reviewed measurement record.",
            "Zero terminal output does not prove zero backend projection work.",
            "The 100-room live shape is distinct from the separate 500-room synthetic model/projection baseline.",
            "RSS includes resident mappings and allocator retention and does not establish retained live-object ownership.",
            "The fixed settling period and successful sync progress do not prove complete SDK cleanup quiescence."
        ]
    });
    terminal.quit_cleanly()?;
    let directory = PathBuf::from(
        std::env::var_os("ODE_TEST_ARTIFACTS")
            .context("Missing steady idle artifacts directory")?,
    );
    fs::create_dir_all(&directory)?;
    fs::write(directory.join("steady-idle.json"), serde_json::to_vec_pretty(&metrics)?)?;
    record_steady_progress(&mut progress, "complete", &json!({"report":"steady-idle.json"}))?;
    Ok(())
}
fn launch(fixture: &Fixture, name: &str, login: bool) -> Result<Terminal> {
    let mut terminal =
        Terminal::spawn(fixture, name, if login { &["--login"] } else { &[] }, 120, 44)?;
    terminal.set_session_timeout(Duration::from_secs(300));
    Ok(terminal)
}

#[cfg(target_os = "macos")]
fn diagnostic_output(
    terminal: &mut Terminal,
    tool: &str,
    arguments: &[&str],
) -> Result<Option<String>> {
    use std::process::{Command, Stdio};
    const LIMIT: u64 = 2 * 1024 * 1024;
    let mut child = Command::new(tool)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().context("Missing diagnostic stdout")?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(LIMIT + 1).read_to_end(&mut bytes).map(|_| bytes)
    });
    let outcome = (|| -> Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status.success());
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            terminal.pump(Duration::from_millis(50))?;
        }
    })();
    let _ = child.kill();
    let _ = child.wait();
    let bytes = reader
        .join()
        .map_err(|_| anyhow::anyhow!("Diagnostic reader panicked"))??;
    if !outcome? || bytes.len() as u64 > LIMIT {
        return Ok(None);
    }
    Ok(String::from_utf8(bytes).ok())
}

#[cfg(target_os = "macos")]
fn diagnostic_bytes(value: &str) -> Option<u64> {
    let (number, factor) = match value.as_bytes().last().copied()? {
        b'K' => (&value[..value.len() - 1], 1024.0),
        b'M' => (&value[..value.len() - 1], 1024.0_f64.powi(2)),
        b'G' => (&value[..value.len() - 1], 1024.0_f64.powi(3)),
        b'T' => (&value[..value.len() - 1], 1024.0_f64.powi(4)),
        _ => (value, 1.0),
    };
    let bytes = number.parse::<f64>().ok()? * factor;
    (bytes.is_finite() && bytes >= 0.0 && bytes < u64::MAX as f64).then_some(bytes.round() as u64)
}

#[cfg(target_os = "macos")]
fn vm_summary(output: &str) -> Value {
    // Retain only fixed region labels and numeric table cells. No addresses, paths,
    // process headers, guessed object contents, or arbitrary tool diagnostics survive.
    let labels = [
        "MALLOC metadata",
        "MALLOC_LARGE",
        "MALLOC_SMALL",
        "MALLOC_TINY",
        "MALLOC_NANO",
        "MALLOC_MEDIUM",
        "MALLOC",
        "VM_ALLOCATE",
        "STACK GUARD",
        "Stack",
        "TOTAL",
    ];
    let mut regions = Vec::new();
    let mut malloc_total = Value::Null;
    for line in output.lines().map(str::trim) {
        for label in labels {
            let Some(values) = line.strip_prefix(label).filter(|rest| rest.starts_with(' ')) else {
                continue;
            };
            let values = values.trim();
            if !values.is_empty() &&
                values.chars().all(|ch| {
                    ch.is_ascii_digit() || ch.is_ascii_whitespace() || ".-+KMGTPB%[]()".contains(ch)
                })
            {
                regions.push(json!({"region":label,"numeric_columns":values}));
                let columns: Vec<_> = values.split_whitespace().collect();
                if label == "TOTAL" && columns.len() == 9 && columns[7].ends_with('%') {
                    malloc_total = json!({"mapped_bytes":diagnostic_bytes(columns[0]),"resident_bytes":diagnostic_bytes(columns[1]),
                        "dirty_bytes":diagnostic_bytes(columns[2]),"swapped_bytes":diagnostic_bytes(columns[3]),
                        "allocation_count":columns[4].parse::<u64>().ok(),"allocated_bytes":diagnostic_bytes(columns[5]),
                        "unused_bytes":diagnostic_bytes(columns[6]),"fragmentation_percent":columns[7].trim_end_matches('%').parse::<f64>().ok(),
                        "regions":columns[8].parse::<u64>().ok(),"precision":"byte totals inherit the host tool's rounded suffix units"});
                }
                break;
            }
        }
    }
    json!({"available":!regions.is_empty(),"malloc_zone_totals":malloc_total,"regions":regions,"columns":"vmmap -summary numeric columns in host tool order; byte suffixes preserved"})
}

#[cfg(target_os = "macos")]
fn heap_summary(output: &str) -> Value {
    for line in output.lines() {
        if let Some((nodes, size)) = line.split_once("nodes malloced for") &&
            let (Ok(nodes), Some(kib)) = (
                nodes.trim().parse::<u64>(),
                size.split_whitespace().next().and_then(|size| size.parse::<u64>().ok()),
            )
        {
            return json!({"available":true,"malloc_nodes":nodes,"malloc_allocated_bytes":kib.saturating_mul(1024),"scope":"malloc enumerated allocations; not reachability or Rust/native ownership"});
        }
    }
    json!({"available":false,"reason":"numeric malloc total unavailable"})
}

fn native_memory(terminal: &mut Terminal) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        let pid = terminal.process_id()?.to_string();
        let vm = diagnostic_output(terminal, "/usr/bin/vmmap", &["-summary", &pid])?;
        let heap =
            diagnostic_output(terminal, "/usr/bin/heap", &["--noContent", "-s", "-q", &pid])?;
        Ok(
            json!({"vm":vm.as_deref().map(vm_summary),"heap":heap.as_deref().map(heap_summary),"diagnostic_scope":"owned synthetic child; subprocesses bounded20s/2MiB; raw output discarded"}),
        )
    }
    #[cfg(target_os = "linux")]
    {
        let mut output = String::new();
        fs::File::open(format!("/proc/{}/smaps_rollup", terminal.process_id()?))?
            .take(64 * 1024)
            .read_to_string(&mut output)?;
        let mut values = BTreeMap::new();
        for line in output.lines() {
            let Some((name, raw)) = line.split_once(':') else {
                continue;
            };
            if [
                "Rss",
                "Pss",
                "Private_Clean",
                "Private_Dirty",
                "Anonymous",
                "LazyFree",
                "Swap",
            ]
            .contains(&name) &&
                let Some(kib) =
                    raw.split_whitespace().next().and_then(|value| value.parse::<u64>().ok())
            {
                values.insert(name, kib * 1024);
            }
        }
        Ok(
            json!({"smaps_rollup_bytes":values,"scope":"VM accounting only; no malloc reachability or Rust/native ownership"}),
        )
    }
}

#[test]
#[ignore = "opt-in repeated navigation/media retention profile; run on a quiet host"]
fn live_process_repeated_navigation_retention_profile() -> Result<()> {
    repeated_navigation_retention_profile(true, false)
}

#[test]
#[ignore = "opt-in repeated navigation CPU profile without native diagnostics; run on a quiet host"]
fn live_process_repeated_navigation_without_native_diagnostics() -> Result<()> {
    repeated_navigation_retention_profile(false, false)
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "opt-in symbolic CPU investigation after navigation; probe samples are not normal timing data"]
fn live_process_repeated_navigation_cpu_investigation() -> Result<()> {
    repeated_navigation_retention_profile(false, true)
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "debug-only intrusive 100-room CPU investigation; not a release timing baseline"]
fn live_process_large_text_debug_cpu_probe() -> Result<()> {
    let identity = binary_identity()?;
    ensure!(identity["profile"] == "debug", "CPU probe requires the coordinator's debug binary");
    let fixture = Fixture::new()?;
    let server = server_with_room_count(false, 100)?;
    server.set_coherent_device_keys(true);
    fs::write(
        fixture.config(),
        fs::read_to_string(fixture.config())? +
            &format!("\n[settings]\ndefault_room = '{}'\nrequest_timeout = 5\n", room_id(0)),
    )?;
    let credentials = account_flow::Credentials::new("@alice:example.invalid", "alice");
    let mut terminal = launch(&fixture, "large-text-debug-cpu-probe", true)?;
    account_flow::sign_in(&mut terminal, &server, &credentials)?;
    terminal.wait_text("Connected")?;
    let mut progress = Vec::new();
    record_steady_progress(
        &mut progress,
        "profile",
        &json!({
            "mode":"debug_intervention","binary":identity,"rooms":100,"variant":"text_only",
            "initial_events_per_room":INITIAL_EVENTS,"members_per_room":MEMBERS,
            "crypto_fixture_mode":"coherent_uploaded_public_device_keys",
            "steady_sync_response_delay_ms":SYNC_DELAY.as_millis()
        }),
    )?;
    let settling = settle_steady_idle(&mut terminal, &server, "before_debug_probe", &mut progress)?;
    let pid = terminal.process_id()?;
    let before_snapshot = server.snapshot();
    let (before_queries, before_uploads) = crypto_key_requests(&before_snapshot);
    let before = process_metrics(pid)?;
    let started = Instant::now();
    let pid = pid.to_string();
    let output = diagnostic_output(&mut terminal, "/usr/bin/sample", &[
        &pid,
        "10",
        "1",
        "-mayDie",
        "-file",
        "/dev/stdout",
    ])?;
    let elapsed = started.elapsed().as_secs_f64();
    let after = process_metrics(terminal.process_id()?)?;
    let after_snapshot = server.snapshot();
    let (after_queries, after_uploads) = crypto_key_requests(&after_snapshot);
    ensure!(
        after.cpu_seconds.is_finite() &&
            before.cpu_seconds.is_finite() &&
            before.cpu_seconds >= 0.0 &&
            after.cpu_seconds >= before.cpu_seconds &&
            after_queries >= before_queries &&
            after_uploads >= before_uploads,
        "Invalid owned-process or fixture probe accounting"
    );
    terminal.require(
        after_snapshot.sequence > before_snapshot.sequence,
        "debug probe must observe live sync progress",
    )?;
    terminal
        .require(after_snapshot.message_sends.is_empty(), "debug probe must not send messages")?;
    let symbols = output.as_deref().map(|output| sample_symbols_bounded(output, 4096));
    let available = symbols.as_ref().is_some_and(|value| value["available"] == true);
    let metrics = json!({
        "schema":1,"mode":"debug_intervention","binary":identity,
        "os":std::env::consts::OS,"arch":std::env::consts::ARCH,
        "viewport":{"columns":120,"rows":44},
        "crypto_fixture":{"mode":"coherent_uploaded_public_device_keys","enabled":true},
        "workload":{"rooms":100,"members_per_room":MEMBERS,"initial_events_per_room":INITIAL_EVENTS,
            "total_initial_events":100*INITIAL_EVENTS,"room_membership_state_entries":100*MEMBERS,
            "distinct_member_users":MEMBERS,"active_room_index":0,"room_visits":0,
            "image_sources_available":0,"authenticated_image_sources_requested":image_count(&server),
            "history_events_available_per_room":HISTORY_EVENTS,
            "history_events_served":after_snapshot.history_events_served,
            "unique_history_events_served":after_snapshot.history_ids_served.values().map(BTreeSet::len).sum::<usize>(),
            "steady_sync_response_delay_ms":SYNC_DELAY.as_millis(),"request_timeout_seconds":5},
        "settling":settling,
        "intervention":{"requested_sample_seconds":10,"sample_interval_ms":1,
            "subprocess_timeout_seconds":20,"raw_capture_limit_bytes":2*1024*1024,
            "elapsed_seconds":elapsed,"process_cpu_seconds":after.cpu_seconds-before.cpu_seconds,
            "rss_start_bytes":before.rss_bytes,"rss_end_bytes":after.rss_bytes,
            "successful_sync_responses":after_snapshot.sequence-before_snapshot.sequence,
            "crypto_key_requests":{"queries":after_queries-before_queries,"uploads":after_uploads-before_uploads}},
        "raw_capture_available":output.is_some(),"symbols":symbols,
        "limitations":[
            "Intrusive debug sampler evidence only; CPU and elapsed time during this intervention are not release timing baselines or budget evidence.",
            "The coordinator must record the actual debug executable hash and build provenance; a path-based profile label alone is not proof of compiler settings.",
            "A missing raw capture means the sampler failed, timed out, or exceeded its bounded output; raw diagnostic text is discarded.",
            "The sanitized call graph is capped at 4096 rows and 320 characters per frame; reaching the row limit may truncate evidence and does not establish whole-process CPU shares.",
            "Ten seconds can cover two five-second timer periods but does not guarantee observation of a fifteen-second phase; an absent path is not proof of zero cost.",
            "Only the initial room is active; there is no image or explicit history navigation in this probe."
        ]
    });
    terminal.quit_cleanly()?;
    let directory = PathBuf::from(
        std::env::var_os("ODE_TEST_ARTIFACTS").context("Missing debug CPU probe artifacts")?,
    );
    fs::create_dir_all(&directory)?;
    fs::write(
        directory.join("large-text-debug-cpu-probe.json"),
        serde_json::to_vec_pretty(&metrics)?,
    )?;
    record_steady_progress(
        &mut progress,
        if available {
            "complete"
        } else {
            "sampler_unavailable"
        },
        &json!({
            "mode":"debug_intervention","report":"large-text-debug-cpu-probe.json","symbols_available":available
        }),
    )?;
    ensure!(
        available,
        "Bounded debug sampler did not supply a usable call graph; numeric context retained"
    );
    Ok(())
}

fn probe_screen(
    terminal: &Terminal,
    credentials: &account_flow::Credentials,
    server: &MatrixFixture,
) -> String {
    let mut text = terminal.text();
    for secret in [
        credentials.password.as_str(),
        credentials.passphrase.as_str(),
    ]
    .into_iter()
    .chain(server.tokens().iter().map(String::as_str))
    {
        text = text.replace(secret, "[REDACTED]");
    }
    text.chars().take(8192).collect()
}

#[cfg(target_os = "macos")]
fn sample_symbols(output: &str) -> Value {
    let mut value = sample_symbols_bounded(output, 1024);
    value["scope"] = "one-second sample of owned synthetic child; counts/symbols only; addresses and paths removed".into();
    value
}

#[cfg(target_os = "macos")]
fn sample_symbols_bounded(output: &str, row_limit: usize) -> Value {
    assert!((1..=4096).contains(&row_limit), "Invalid bounded sample row limit");
    let mut graph = false;
    let mut rows = Vec::new();
    for line in output.lines() {
        if line.trim() == "Call graph:" {
            graph = true;
            continue;
        }
        if !graph {
            continue;
        }
        if line.trim_start().starts_with("Total number in stack") || rows.len() == row_limit {
            break;
        }
        let Some(number) = line.find(|ch: char| ch.is_ascii_digit()) else {
            continue;
        };
        let prefix = &line[..number];
        if !prefix.chars().all(|ch| ch.is_ascii_whitespace() || "+|!:".contains(ch)) {
            continue;
        }
        let rest = &line[number..];
        let Some((count, frame)) = rest.split_once(' ') else {
            continue;
        };
        if count.parse::<u64>().is_err() {
            continue;
        }
        // Keep bounded call counts and symbols, never addresses, process headers,
        // source paths, binary image tables, or arbitrary diagnostic lines.
        let frame = frame
            .split_whitespace()
            .filter(|word| !word.contains('/') && !word.contains("0x"))
            .map(|word| {
                if word.starts_with("Thread_") {
                    "Thread"
                } else {
                    word
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        rows.push(format!("{prefix}{count} {}", frame.chars().take(320).collect::<String>()));
    }
    json!({"available":!rows.is_empty(),"row_limit_reached":rows.len()==row_limit,"row_limit":row_limit,"frame_character_limit":320,"call_graph":rows,"scope":"bounded sample of owned synthetic child; counts/symbols only; addresses and paths removed"})
}

fn profile_cpu_probe(
    terminal: &mut Terminal,
    credentials: &account_flow::Credentials,
    server: &MatrixFixture,
) -> Result<Value> {
    let screen_before = probe_screen(terminal, credentials, server);
    #[cfg(target_os = "macos")]
    let symbols = {
        let pid = terminal.process_id()?.to_string();
        let output = diagnostic_output(terminal, "/usr/bin/sample", &[
            &pid,
            "1",
            "1",
            "-mayDie",
            "-file",
            "/dev/stdout",
        ])?;
        output.as_deref().map(sample_symbols)
    };
    #[cfg(target_os = "linux")]
    let symbols = Value::Null;
    let continuation =
        idle_for(terminal, server, "investigation_after_stack_probe", Duration::from_secs(15))?;
    Ok(json!({"symbols":symbols,"continuation":continuation,"screen_before":screen_before,
        "screen_after":probe_screen(terminal,credentials,server),
        "limitations":"debug-only investigation after normal navigation; sampler intervention and this continuation are not normal performance baselines"}))
}

fn profile_native_memory(terminal: &mut Terminal, enabled: bool) -> Result<Value> {
    if enabled {
        native_memory(terminal)
    } else {
        Ok(
            json!({"disabled":true,"reason":"diagnostics-free control; no heap/vmmap/smaps subprocess or file access"}),
        )
    }
}

fn repeated_navigation_retention_profile(
    native_diagnostics: bool,
    investigation: bool,
) -> Result<()> {
    const CYCLES: usize = 6;
    let identity = binary_identity()?;
    let mut variants = Vec::new();
    for images in [false, true] {
        let name = if images { "with_images" } else { "text_only" };
        let fixture = Fixture::new()?;
        let server = server_with_images(images)?;
        fs::write(
            fixture.config(),
            fs::read_to_string(fixture.config())? +
                &format!("\n[settings]\ndefault_room = '{}'\nrequest_timeout = 5\n", room_id(0)),
        )?;
        let credentials = account_flow::Credentials::new("@alice:example.invalid", "alice");
        let mut terminal = launch(&fixture, &format!("retention-{name}"), true)?;
        terminal.set_session_timeout(Duration::from_secs(600));
        account_flow::sign_in(&mut terminal, &server, &credentials)?;
        terminal.wait_text("Connected")?;
        let warm = server.snapshot().sequence;
        wait_observed(&mut terminal, "initial sync warms the profile", || {
            server.snapshot().sequence >= warm + 12
        })?;
        let mut checkpoints = Vec::new();
        checkpoints.push(json!({"cycle":0,"idle":idle(&mut terminal,&server,"before_navigation")?,"native":profile_native_memory(&mut terminal,native_diagnostics)?}));
        for cycle in 1..=CYCLES {
            for index in 0..ROOMS {
                terminal.click(&room_name(index))?;
                terminal.wait_text(&marker(index))?;
                if images {
                    terminal.wait_for(
                        Duration::from_secs(20),
                        "room paints its decoded image",
                        |screen| {
                            !screen.contents().contains("Loading image") && painted_image(screen)
                        },
                    )?;
                    wait_observed(&mut terminal, "image request completes", || {
                        server.snapshot().media_requests[&format!("live-image-{index}")]
                            .iter()
                            .any(|authorized| *authorized)
                    })?;
                }
                if cycle == 1 {
                    hydrate_profile_history(&mut terminal, &server, index)?;
                }
            }
            let diagnostic = if [1, 3, CYCLES].contains(&cycle) {
                profile_native_memory(&mut terminal, native_diagnostics)?
            } else {
                Value::Null
            };
            let screen_before = (investigation && cycle >= 5)
                .then(|| probe_screen(&terminal, &credentials, &server));
            let idle =
                idle_for(&mut terminal, &server, "after_navigation_cycle", Duration::from_secs(4))?;
            let screen_after = screen_before
                .as_ref()
                .map(|_| probe_screen(&terminal, &credentials, &server));
            checkpoints.push(
                json!({"cycle":cycle,"room_visits":cycle*ROOMS,"idle":idle,"native":diagnostic,
                "screen_before":screen_before,"screen_after":screen_after}),
            );
        }
        let probe = if investigation {
            let probe = profile_cpu_probe(&mut terminal, &credentials, &server)?;
            let directory = PathBuf::from(
                std::env::var_os("ODE_TEST_ARTIFACTS")
                    .context("Missing private investigation artifacts")?,
            );
            fs::create_dir_all(&directory)?;
            fs::write(
                directory.join(format!("cpu-probe-{name}.json")),
                serde_json::to_vec_pretty(&probe)?,
            )?;
            Some(probe)
        } else {
            None
        };
        let snapshot = server.snapshot();
        terminal.require(snapshot.message_sends.is_empty(), "profiling must not send messages")?;
        terminal.require(
            !images || image_count(&server) == ROOMS,
            "every image must actually download",
        )?;
        let unique_history: BTreeMap<_, _> =
            (0..ROOMS).map(|index| (index, historical_count(&server, index))).collect();
        terminal.require(
            unique_history.values().all(|count| *count == HISTORY_EVENTS),
            "profile serves all 800 distinct historical events",
        )?;
        variants.push(json!({"variant":name,"cycles":CYCLES,"rooms":ROOMS,"initial_events_per_room":INITIAL_EVENTS,"members_per_room":MEMBERS,"image_sources_requested":image_count(&server),"history_events_served":snapshot.history_events_served,
            "unique_history_events_served":unique_history.values().sum::<usize>(),"unique_history_events_by_room":unique_history,
            "history_event_deliveries_by_endpoint":{"messages":snapshot.history_via_messages,"context":snapshot.history_via_context},
            "history_rpc_counts":{"messages":snapshot.requests.iter().filter(|request| request.path.ends_with("/messages")&&request.status==200).count(),"context":snapshot.context_requests_started},
            "history_hydration":"bounded explicit Older actions during each room's first-cycle visit; oldest event painted; Jump to latest resets card limit before leaving",
            "latest_card_limit":200,"decoded_fixture_image_pixel_bytes":if images {ROOMS*320*240*4} else {0},"checkpoints":checkpoints,"investigation_probe":probe}));
        terminal.quit_cleanly()?;
    }
    let directory =
        std::env::var_os("ODE_TEST_ARTIFACTS")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/retention-profile")
            });
    fs::create_dir_all(&directory)?;
    fs::write(
        directory.join("retention-profile.json"),
        serde_json::to_vec_pretty(
            &json!({"schema":2,"binary":identity,"native_diagnostics":native_diagnostics,"investigation":investigation,"variants":variants,"limitations":["VM and malloc totals do not identify reachable Rust or native object ownership.","Diagnostic tools can pause the child; CPU samples are collected outside their execution.","Schema2 explicitly hydrates historical content in cycle1; earlier profiles relied on background pagination and recorded deliveries, not a distinct-ID union. Compare warmed cycle3-to6 slopes separately from first-cycle allocation changes.","This fixture isolates repeated navigation with and without PNGs; it does not establish a leak from RSS alone.","No addresses, arbitrary tool diagnostics, process paths, or object contents are retained."]}),
        )?,
    )?;
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn native_memory_summary_discards_addresses_paths_and_contents() {
    let vm = vm_summary(
        "Process: private path\nMALLOC_SMALL 16.0M 12.0M 12.0M 0K 0K 0K 0K 4\nMALLOC private\nTOTAL 99.0M 24.0M 1.0M 0K 0K 0K 0K 12\nTOTAL 81.2M 38.7M 38.7M 0K 70099 33.8M 4982K 13% 26",
    );
    assert_eq!(vm["regions"].as_array().unwrap().len(), 3);
    assert!(!vm.to_string().contains("private"));
    assert_eq!(vm["malloc_zone_totals"]["allocation_count"], 70099);
    assert_eq!(
        vm["malloc_zone_totals"]["allocated_bytes"],
        (33.8_f64 * 1024.0 * 1024.0).round() as u64
    );
    assert_eq!(diagnostic_bytes("1.5M"), Some(1572864));
    assert_eq!(diagnostic_bytes("invalid"), None);
    let heap = heap_summary("private object payload\n1234 nodes malloced for 2048 KB\n");
    assert_eq!(heap["malloc_nodes"], 1234);
    assert_eq!(heap["malloc_allocated_bytes"], 2 * 1024 * 1024);
    assert!(!heap.to_string().contains("private"));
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
    terminal.focus_messages()?;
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
        historical_count(&server, 0) > 0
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
            "history_events_served":snapshot.history_events_served,
            "unique_history_events_served":snapshot.history_ids_served.values().map(BTreeSet::len).sum::<usize>(),
            "history_event_deliveries_by_endpoint":{"messages":snapshot.history_via_messages,"context":snapshot.history_via_context},
            "image_sources":ROOMS,"image_dimensions":[320,240],"visited_rooms":ROOMS,"room_visits":visits,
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

#[cfg(target_os = "macos")]
#[test]
fn symbolic_probe_retains_call_tree_without_addresses_paths_or_headers() {
    let parsed = sample_symbols(
        "Process: private-name [123]\nPath: /private/app\nCall graph:\n    900 Thread_123 tokio-runtime-worker\n    + 890 ode::worker::run (in ode) + 12 [0xabcdef] /private/source.rs:8\nTotal number in stack (recursive counted multiple):\n    890 private-tail\n",
    );
    assert_eq!(parsed["call_graph"][0], "    900 Thread tokio-runtime-worker");
    assert_eq!(parsed["call_graph"][1], "    + 890 ode::worker::run (in ode) + 12");
    let text = parsed.to_string();
    assert!(!text.contains("private"));
    assert!(!text.contains("abcdef"));
    assert!(!text.contains("Thread_123"));
}

#[cfg(target_os = "macos")]
#[test]
fn expanded_symbolic_probe_keeps_explicit_bounds_and_legacy_limit() {
    let mut output = String::from("Process: private-header\nPath: /private/app\nCall graph:\n");
    for index in 0..4200 {
        output.push_str(&format!(
            "    + 1 ode::metadata_refresh_{index} (in ode) + 12 [0xabcdef] /private/source.rs:8\n"
        ));
    }
    output.push_str("Total number in stack (recursive counted multiple):\n    1 private-tail\n");
    let expanded = sample_symbols_bounded(&output, 4096);
    assert_eq!(expanded["call_graph"].as_array().unwrap().len(), 4096);
    assert_eq!(expanded["row_limit"], 4096);
    assert_eq!(expanded["row_limit_reached"], true);
    let legacy = sample_symbols(&output);
    assert_eq!(legacy["call_graph"].as_array().unwrap().len(), 1024);
    assert_eq!(legacy["row_limit"], 1024);
    assert_eq!(legacy["row_limit_reached"], true);
    for value in [&expanded, &legacy] {
        let text = value.to_string();
        assert!(!text.contains("private"));
        assert!(!text.contains("abcdef"));
        assert!(!text.contains("0x"));
    }
    let long = sample_symbols_bounded(&format!("Call graph:\n    1 {}\n", "x".repeat(400)), 4096);
    let frame = long["call_graph"][0].as_str().unwrap().strip_prefix("    1 ").unwrap();
    assert_eq!(frame.chars().count(), 320);
    assert_eq!(long["row_limit_reached"], false);
}

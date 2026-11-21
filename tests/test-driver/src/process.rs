//! Reusable subprocess runner. Unix children own a process group; observed descendants are
//! identity-checked before cleanup, including detached PTY children. No command lines are logged.
use std::collections::BTreeMap;
use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::Serialize;

static SIGNALLED: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
pub struct Limits {
    pub timeout: Duration,
    pub interrupt_grace: Duration,
    pub kill_grace: Duration,
    pub output_bytes: usize,
    pub cancel: Arc<AtomicBool>,
    /// Bounded fixture teardown must still run after the CLI receives an interrupt.
    pub cleanup: bool,
    /// Retain bounded stderr in memory only for callers that explicitly sanitize fixture logs.
    pub capture_stderr: bool,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(240),
            interrupt_grace: Duration::from_secs(2),
            kill_grace: Duration::from_secs(2),
            output_bytes: 4 * 1024 * 1024,
            cancel: Arc::new(AtomicBool::new(false)),
            cleanup: false,
            capture_stderr: false,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    Timeout,
    Interrupted,
    OutputLimit,
    PipeHeld,
    ProcessError,
    CleanupError,
}
#[derive(Clone, Debug, Serialize)]
pub struct Outcome {
    pub exit_code: Option<i32>,
    pub stop: Option<Stop>,
    pub elapsed_ms: u64,
    pub owned_descendants_cleaned: usize,
}
pub struct Capture {
    pub outcome: Outcome,
    bytes: Vec<u8>,
}
impl Capture {
    pub fn output(&self) -> &[u8] {
        &self.bytes
    }
    pub fn successful(&self) -> bool {
        self.outcome.stop.is_none() && self.outcome.exit_code == Some(0)
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.bytes.fill(0);
    }
}

#[cfg(unix)]
extern "C" fn signal_handler(_: libc::c_int) {
    SIGNALLED.store(true, Ordering::Relaxed);
}
/// Install only in the single-process CLI, never in concurrent library tests.
#[cfg(unix)]
pub fn install_interrupt_handlers() {
    // SAFETY: the handler only writes a lock-free atomic; no allocation or I/O occurs there.
    unsafe {
        libc::signal(libc::SIGINT, signal_handler as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, signal_handler as *const () as libc::sighandler_t);
    }
}
#[cfg(not(unix))]
pub fn install_interrupt_handlers() {}

#[derive(Clone)]
struct Node {
    parent: u32,
    identity: String,
    state: char,
}
type Snapshot = BTreeMap<u32, Node>;

#[cfg(target_os = "linux")]
fn snapshot() -> Result<Snapshot> {
    let mut result = BTreeMap::new();
    for entry in std::fs::read_dir("/proc")? {
        let Ok(entry) = entry else {
            continue;
        };
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(raw) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some((_, fields)) = raw.rsplit_once(')') else {
            continue;
        };
        let values: Vec<_> = fields.split_whitespace().collect();
        if let (Some(parent), Some(identity), Some(state)) = (
            values.get(1).and_then(|value| value.parse().ok()),
            values.get(19),
            values.first().and_then(|value| value.chars().next()),
        ) {
            result.insert(pid, Node { parent, identity: identity.to_string(), state });
        }
    }
    Ok(result)
}
#[cfg(target_os = "macos")]
fn snapshot() -> Result<Snapshot> {
    use std::os::fd::AsRawFd;
    let mut child = Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,stat=,lstart="])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut output = child.stdout.take().context("No process snapshot pipe")?;
    // SAFETY: output owns this valid descriptor, and only this local reader changes its flags.
    unsafe {
        let flags = libc::fcntl(output.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(output.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
    let until = Instant::now() + Duration::from_secs(2);
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        match output.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) if bytes.len() + count <= 4 * 1024 * 1024 => {
                bytes.extend_from_slice(&buffer[..count])
            },
            Ok(_) => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("Process snapshot limit");
            },
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {},
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("Process snapshot unavailable");
            },
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Process snapshot timeout");
        }
        thread::sleep(Duration::from_millis(5));
    }
    let status = child.wait()?;
    if !status.success() {
        bail!("Process snapshot unavailable");
    }
    let mut result = BTreeMap::new();
    for line in String::from_utf8_lossy(&bytes).lines() {
        let mut fields = line.split_whitespace();
        let (Some(pid), Some(parent), Some(state)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let (Ok(pid), Ok(parent)) = (pid.parse(), parent.parse()) else {
            continue;
        };
        result.insert(pid, Node {
            parent,
            identity: fields.collect::<Vec<_>>().join(" "),
            state: state.chars().next().unwrap_or('?'),
        });
    }
    Ok(result)
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn snapshot() -> Result<Snapshot> {
    bail!("Process ownership is implemented for Linux and macOS only")
}

fn observe(parent: Option<u32>, known: &mut BTreeMap<u32, String>, current: &Snapshot) {
    let mut parents: Vec<_> = parent.into_iter().collect();
    parents.extend(known.iter().filter_map(|(pid, identity)| {
        current.get(pid).filter(|node| &node.identity == identity).map(|_| *pid)
    }));
    loop {
        let children: Vec<_> = current
            .iter()
            .filter(|(pid, node)| {
                parents.contains(&node.parent) && !known.contains_key(pid) && Some(**pid) != parent
            })
            .map(|(pid, node)| (*pid, node.identity.clone()))
            .collect();
        if children.is_empty() {
            break;
        }
        for (pid, identity) in children {
            known.insert(pid, identity);
            parents.push(pid);
        }
    }
}
fn cleanup(known: &BTreeMap<u32, String>) -> Result<usize> {
    let current = snapshot()?;
    let mut cleaned = 0;
    for (pid, identity) in known {
        if current
            .get(pid)
            .is_some_and(|node| &node.identity == identity && node.state != 'Z')
        {
            #[cfg(unix)]
            // SAFETY: signal only a descendant whose current creation identity still matches.
            unsafe {
                libc::kill(*pid as libc::pid_t, libc::SIGKILL);
            }
            cleaned += 1;
        }
    }
    Ok(cleaned)
}
/// Numeric fixture checks only; never reads a process command line or environment.
pub fn process_running(pid: u32) -> bool {
    snapshot()
        .ok()
        .and_then(|items| items.get(&pid).map(|node| node.state != 'Z'))
        .unwrap_or(false)
}

struct ChildGuard {
    child: Option<Child>,
    live: bool,
}
impl ChildGuard {
    fn id(&self) -> u32 {
        self.child.as_ref().expect("owned child").id()
    }
    fn child(&mut self) -> &mut Child {
        self.child.as_mut().expect("owned child")
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.live {
            return;
        }
        let Some(mut child) = self.child.take() else {
            return;
        };
        #[cfg(unix)]
        // SAFETY: this still-unreaped child owns the group established before exec.
        unsafe {
            libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
        }
        let _ = child.kill();
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until {
            if child.try_wait().is_ok_and(|status| status.is_some()) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        // An OS task stuck in uninterruptible I/O must not hold the driver deadline hostage.
        // Keep a reaper off the orchestration thread; no reader or supervisor waits on it.
        thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

/// Run without exposing raw subprocess diagnostics. Both streams share a cumulative byte cap.
/// Windows compiles this API but fails closed until native descendant ownership is implemented.
pub fn run(command: &mut Command, limits: &Limits) -> Result<Capture> {
    if limits.timeout.is_zero() ||
        limits.timeout > Duration::from_secs(900) ||
        limits.output_bytes == 0 ||
        limits.output_bytes > 16 * 1024 * 1024
    {
        bail!("Invalid subprocess limits");
    }
    let _ = snapshot()?; // Fail before spawning if ownership cannot be inspected.
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setpgid is async-signal-safe and accesses no parent allocations.
        unsafe {
            command.pre_exec(|| {
                if libc::setpgid(0, 0) == 0 {
                    Ok(())
                } else {
                    Err(std::io::Error::last_os_error())
                }
            });
        }
    }
    let started = Instant::now();
    let mut guard = ChildGuard {
        child: Some(command.spawn().context("Subprocess could not start")?),
        live: true,
    };
    let (sender, receiver) = mpsc::sync_channel::<(bool, Option<Vec<u8>>)>(16);
    let mut readers = Vec::new();
    for (index, mut pipe) in [
        Box::new(guard.child().stdout.take().context("No stdout")?) as Box<dyn Read + Send>,
        Box::new(guard.child().stderr.take().context("No stderr")?),
    ]
    .into_iter()
    .enumerate()
    {
        let sender = sender.clone();
        readers.push(thread::spawn(move || {
            let mut buffer = [0; 8192];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => {
                        if sender.send((index == 0, Some(buffer[..count].to_vec()))).is_err() {
                            return;
                        }
                    },
                }
            }
            let _ = sender.send((index == 0, None));
        }));
    }
    drop(sender);
    let mut known = BTreeMap::new();
    let mut output = Vec::new();
    let mut finished_streams = 0;
    let mut received_bytes = 0usize;
    let mut status: Option<ExitStatus> = None;
    let mut stop = None;
    let mut grace = None;
    let mut pipe_deadline = None;
    let mut snapshot_due = Instant::now();
    let mut cleaned = 0;
    loop {
        for _ in 0..32 {
            let Ok(event) = receiver.try_recv() else {
                break;
            };
            match event {
                (stdout, Some(bytes)) => {
                    received_bytes = received_bytes.saturating_add(bytes.len());
                    if received_bytes <= limits.output_bytes {
                        if stdout || limits.capture_stderr {
                            output.extend_from_slice(&bytes);
                        }
                    } else if stop.is_none() {
                        stop = Some(Stop::OutputLimit);
                    }
                },
                (_, None) => finished_streams += 1,
            }
        }
        if Instant::now() >= snapshot_due {
            match snapshot() {
                Ok(current) => observe(guard.live.then(|| guard.id()), &mut known, &current),
                Err(_) if stop.is_none() => stop = Some(Stop::ProcessError),
                Err(_) => {},
            }
            snapshot_due = Instant::now() + Duration::from_millis(100);
        }
        if status.is_none() {
            match guard.child().try_wait() {
                Ok(Some(value)) => {
                    status = Some(value);
                    guard.live = false;
                    match cleanup(&known) {
                        Ok(count) => cleaned += count,
                        Err(_) => stop = Some(Stop::CleanupError),
                    }
                    pipe_deadline = Some(Instant::now() + limits.kill_grace);
                },
                Ok(None) => {},
                Err(_) => {
                    stop = Some(Stop::ProcessError);
                },
            }
        }
        if stop.is_none() &&
            !limits.cleanup &&
            (limits.cancel.load(Ordering::Relaxed) || SIGNALLED.load(Ordering::Relaxed))
        {
            stop = Some(Stop::Interrupted);
        }
        if stop.is_none() && started.elapsed() >= limits.timeout {
            stop = Some(Stop::Timeout);
        }
        if stop.is_some() && grace.is_none() {
            #[cfg(unix)]
            // SAFETY: signal our own live child, allowing its cleanup/drop paths to finish first.
            unsafe {
                if guard.live {
                    libc::kill(guard.id() as libc::pid_t, libc::SIGINT);
                }
            }
            grace = Some(Instant::now() + limits.interrupt_grace);
        }
        if status.is_some() && finished_streams >= 2 {
            break;
        }
        if grace.is_some_and(|until| Instant::now() >= until) {
            if guard.live {
                #[cfg(unix)]
                // SAFETY: the unreaped child still owns this process group.
                unsafe {
                    libc::kill(-(guard.id() as libc::pid_t), libc::SIGKILL);
                }
                let _ = guard.child().kill();
                if let Ok(Some(value)) = guard.child().try_wait() {
                    status = Some(value);
                    guard.live = false;
                }
            }
            match cleanup(&known) {
                Ok(count) => cleaned += count,
                Err(_) => stop = Some(Stop::CleanupError),
            }
            grace = None;
            if pipe_deadline.is_none() {
                pipe_deadline = Some(Instant::now() + limits.kill_grace);
            }
        }
        if pipe_deadline.is_some_and(|until| Instant::now() >= until) {
            if finished_streams < 2 && stop.is_none() {
                stop = Some(Stop::PipeHeld);
            }
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    if guard.live {
        stop = Some(Stop::CleanupError);
    }
    match cleanup(&known) {
        Ok(count) => cleaned += count,
        Err(_) => stop = Some(Stop::CleanupError),
    }
    drop(receiver); // Unblocks bounded senders; never join a reader still held by an unknown pipe owner.
    for reader in readers {
        if reader.is_finished() {
            let _ = reader.join();
        }
    }
    Ok(Capture {
        outcome: Outcome {
            exit_code: status.and_then(|value| value.code()),
            stop,
            elapsed_ms: started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
            owned_descendants_cleaned: cleaned,
        },
        bytes: output,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node(parent: u32, identity: &str) -> Node {
        Node { parent, identity: identity.into(), state: 'R' }
    }
    #[test]
    fn reaped_root_pid_is_never_seeded_after_reuse_but_known_descendants_still_are() {
        let mut known = BTreeMap::from([(200, "owned".into())]);
        let current = BTreeMap::from([
            (100, node(1, "unrelated-reused-root")),
            (101, node(100, "unrelated-child")),
            (200, node(1, "owned")),
            (201, node(200, "owned-detached-grandchild")),
        ]);
        observe(None, &mut known, &current);
        assert!(!known.contains_key(&100));
        assert!(!known.contains_key(&101));
        assert!(known.contains_key(&201));
    }
}

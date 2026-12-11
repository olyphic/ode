//! Synthetic production-shaped delivery probe. It deliberately installs no click handler.
use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use notify_rust::{Hint, Notification, NotificationHandle, Urgency};

struct ThreadWake(thread::Thread);
impl Wake for ThreadWake {
    fn wake(self: Arc<Self>) { self.0.unpark(); }
    fn wake_by_ref(self: &Arc<Self>) { self.0.unpark(); }
}

fn until<F: Future>(future: F, timeout: Duration) -> Result<F::Output, &'static str> {
    let waker = Waker::from(Arc::new(ThreadWake(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    let deadline = Instant::now() + timeout;
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) { return Ok(value); }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() { return Err("native operation deadline reached"); }
        thread::park_timeout(remaining.min(Duration::from_millis(100)));
    }
}

struct Log(File);
impl Log {
    fn event(&mut self, event: &str, fields: &str) -> io::Result<()> {
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        let line = format!("{{\"event\":\"{event}\",\"guest_unix_ms\":{timestamp}{fields}}}\n");
        self.0.write_all(line.as_bytes())?;
        self.0.flush()?;
        print!("{line}");
        io::stdout().flush()
    }
}

struct CloseOnDrop(Option<NotificationHandle>);
impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            let _ = until(handle.close_async(), Duration::from_secs(3));
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    if !cfg!(target_os = "linux") { return Err("This probe is Linux-only".into()); }
    let mut seconds = 120_u64;
    let mut delay = 2_u64;
    let mut directory = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(argument) = args.next() {
        match argument.to_str() {
            Some("--seconds") => seconds = args.next().ok_or("Missing seconds")?.to_str().ok_or("Invalid seconds")?.parse()?,
            Some("--delay-seconds") => delay = args.next().ok_or("Missing delay")?.to_str().ok_or("Invalid delay")?.parse()?,
            Some("--output-directory") => directory = Some(PathBuf::from(args.next().ok_or("Missing directory")?)),
            Some("--help") => {
                println!("ode-linux-notification-probe [--seconds 1..240] [--delay-seconds 0..30] [--output-directory NEW_DIRECTORY]");
                return Ok(());
            }
            _ => return Err("Unknown argument".into()),
        }
    }
    if !(1..=240).contains(&seconds) || delay > 30 { return Err("Out-of-range time bound".into()); }
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let directory = directory.unwrap_or_else(|| std::env::temp_dir().join(format!("ode-notification-rust-probe-{}-{nonce}", std::process::id())));
    fs::create_dir(&directory)?;
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    }
    let output = OpenOptions::new().write(true).create_new(true).open(directory.join("events.jsonl"))?;
    let mut log = Log(output);
    eprintln!("Probe directory: {}", directory.display());
    log.event("ready", ",\"production_feature\":false,\"library\":\"notify-rust-4.18.2\",\"mode\":\"show-only-no-action-handler\",\"synthetic\":true,\"silent_probe_hint\":true")?;
    thread::sleep(Duration::from_secs(delay));

    // Exact production builder fields; only synthetic text and the explicit silent
    // probe hint differ. Keep the real library's sending connection alive, as Ode does.
    let mut notification = Notification::new();
    notification
        .summary("Ode Linux notification probe")
        .appname("ode")
        .icon("ode")
        .action("default", "default")
        .urgency(Urgency::Normal)
        .body("Synthetic test only. Current delivery has no click navigation handler.")
        .hint(Hint::SuppressSound(true));
    let handle = until(notification.show_async(), Duration::from_secs(10))??;
    let native_id = handle.id();
    let mut owned = CloseOnDrop(Some(handle));
    log.event("submitted", &format!(",\"native_id\":{native_id},\"action_handler_installed\":false,\"navigation_handler_installed\":false,\"resident_seconds\":{seconds}"))?;
    thread::sleep(Duration::from_secs(seconds));
    if let Some(handle) = owned.0.take() {
        let completed = until(handle.close_async(), Duration::from_secs(3)).is_ok();
        log.event("close_requested", &format!(",\"native_id\":{native_id},\"close_future_completed\":{completed},\"close_acknowledgement_exposed_by_library\":false"))?;
    }
    log.event("finished", ",\"navigation_dispatched\":false")?;
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Synthetic notification probe failed: {error}");
        std::process::exit(1);
    }
}

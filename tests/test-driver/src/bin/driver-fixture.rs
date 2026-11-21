//! Synthetic subprocess behaviors for the driver's safety tests; no credentials or GUI.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
#[cfg(unix)]
extern "C" fn interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}
fn pass() {
    println!(
        "test fixture_case ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"
    );
}
struct Cleanup(Option<PathBuf>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::write(path, "closed");
        }
    }
}
fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let marker = std::env::args_os().nth(2).map(PathBuf::from);
    match mode.as_str() {
        "pass" => pass(),
        "secret-failure" => {
            pass();
            println!("synthetic-access-token-private");
            eprintln!("Synthetic-local-vault-private-password");
            std::process::exit(1);
        },
        "empty" => {},
        "zero" => {
            println!(
                "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.00s"
            )
        },
        "wrong-name" => {
            println!(
                "test another_case ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"
            )
        },
        "list-wrong" => println!("another_case: test"),
        "oversized" => {
            use std::io::Write;
            pass();
            let mut output = std::io::stdout().lock();
            let bytes = [b'x'; 8192];
            for _ in 0..2048 {
                if output.write_all(&bytes).is_err() {
                    break;
                }
            }
        },
        "graceful" | "--ignored" => {
            #[cfg(unix)]
            unsafe {
                libc::signal(libc::SIGINT, interrupt as *const () as libc::sighandler_t);
            }
            let _cleanup = Cleanup(marker);
            pass();
            while !INTERRUPTED.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
        },
        "daemon" => {
            std::thread::sleep(Duration::from_secs(60));
        },
        "detached" | "early-parent" => {
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                let mut command = std::process::Command::new(std::env::current_exe().unwrap());
                command.arg("daemon");
                unsafe {
                    command.pre_exec(|| {
                        if libc::setsid() < 0 {
                            Err(std::io::Error::last_os_error())
                        } else {
                            Ok(())
                        }
                    });
                    libc::signal(libc::SIGINT, libc::SIG_IGN);
                }
                #[expect(
                    clippy::zombie_processes,
                    reason = "The early-exit fixture intentionally leaves an orphan for the driver to clean"
                )]
                let mut child = command.spawn().unwrap();
                std::fs::write(marker.unwrap(), child.id().to_string()).unwrap();
                pass();
                if mode == "early-parent" {
                    std::thread::sleep(Duration::from_millis(450));
                    return;
                }
                // Keep the handle alive without reaping; the driver must terminate this process
                // and the independently-sessioned pipe owner, then bound its reader cleanup.
                let _ = child.wait();
            }
        },
        _ => std::process::exit(2),
    }
}

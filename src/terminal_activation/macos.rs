//! Capture terminal identity without Apple Events; request activation only after a click.
use std::ffi::CStr;
use std::process::Stdio;
use std::time::Duration;

use super::Outcome;

#[derive(Clone)]
pub(super) struct Target {
    program: Option<String>,
    tty: Option<String>,
    remote: bool,
}

const TERMINAL: &str = include_str!("macos_terminal.applescript");

const ITERM: &str = r#"
on run argv
    set targetTTY to item 1 of argv
    try
        tell application id "com.googlecode.iterm2"
            repeat with w in windows
                repeat with t in tabs of w
                    repeat with s in sessions of t
                        if tty of s is targetTTY then
                            set miniaturized of w to false
                            select s
                            select t
                            select w
                            activate
                            return "exact"
                        end if
                    end repeat
                end repeat
            end repeat
        end tell
        return "missing"
    on error message number code
        if code is -1743 then return "denied"
        return "failed"
    end try
end run
"#;

impl Target {
    pub(super) fn capture() -> Self {
        let mut buffer = [0i8; 256];
        let status =
            unsafe { libc::ttyname_r(libc::STDIN_FILENO, buffer.as_mut_ptr(), buffer.len()) };
        let tty = if status == 0 {
            unsafe { CStr::from_ptr(buffer.as_ptr()) }
                .to_str()
                .ok()
                .filter(|tty| tty.starts_with("/dev/tty") && tty.len() <= 128)
                .map(str::to_owned)
        } else {
            None
        };
        Self {
            program: std::env::var("TERM_PROGRAM").ok(),
            tty,
            remote: [
                "SSH_CONNECTION",
                "SSH_CLIENT",
                "SSH_TTY",
                "TMUX",
                "STY",
                "ZELLIJ",
                "ZELLIJ_SESSION_NAME",
            ]
            .iter()
            .any(|name| std::env::var_os(name).is_some()),
        }
    }

    pub(super) async fn request(&self, _token: Option<&str>) -> Outcome {
        if self.remote {
            return Outcome::Unsupported(
                "Terminal foreground activation is unavailable for remote or multiplexed sessions."
                    .into(),
            );
        }
        let Some(tty) = &self.tty else {
            return Outcome::Unsupported("No local terminal session identity was captured.".into());
        };
        let script = match self.program.as_deref() {
            Some("Apple_Terminal") => TERMINAL,
            Some("iTerm.app") => ITERM,
            _ => {
                return Outcome::Unsupported(
                    "This macOS terminal has no verified session activation integration.".into(),
                );
            },
        };
        let mut command = tokio::process::Command::new("/usr/bin/osascript");
        command
            .args(["-e", script, "--", tty])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // The first user click may open macOS Automation consent. Navigation
        // continues independently; a newer click drops and kills this request.
        match tokio::time::timeout(Duration::from_secs(60), command.output()).await {
            Ok(Ok(output)) if output.status.success() => match std::str::from_utf8(&output.stdout).unwrap_or("").trim() {
                "exact" => Outcome::ExactSessionRequested,
                "denied" => Outcome::Denied("Allow Ode's terminal automation in System Settings > Privacy & Security > Automation.".into()),
                "missing" => Outcome::Failed("The captured terminal session is no longer available.".into()),
                "ambiguous" => Outcome::Failed("Multiple live terminal tabs claim the captured TTY; activation was skipped.".into()),
                "not-restored" => Outcome::Failed("Terminal did not restore and select the captured session.".into()),
                _ => Outcome::Failed("The terminal did not accept session activation.".into()),
            },
            Ok(_) => Outcome::Failed("Could not request terminal session activation.".into()),
            Err(_) => Outcome::Denied("Terminal activation timed out; check macOS Automation permission.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn unsupported_hosts_and_remote_sessions_do_not_launch_automation() {
        let target = Target {
            program: Some("Unknown".into()),
            tty: Some("/dev/ttys123".into()),
            remote: false,
        };
        assert!(matches!(target.request(None).await, Outcome::Unsupported(_)));
        let target = Target {
            program: Some("Apple_Terminal".into()),
            tty: Some("/dev/ttys123".into()),
            remote: true,
        };
        assert!(matches!(target.request(None).await, Outcome::Unsupported(_)));
    }
}

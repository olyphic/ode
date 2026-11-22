//! Test-only PTY launcher. Retain the same open descriptions inherited by ode so
//! F_GETFL after exit observes the flags it actually restored, not a newly opened tty.
#[cfg(unix)]
fn run() -> anyhow::Result<std::process::ExitCode> {
    use std::fs::OpenOptions;
    use std::os::fd::AsRawFd;
    use std::process::{Command, Stdio};

    use anyhow::Context;

    let mut arguments = std::env::args_os().skip(1);
    let report = arguments.next().context("Missing probe report path")?;
    let executable = arguments.next().context("Missing prebuilt ode path")?;
    let input = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
    let output = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
    let flags = || -> anyhow::Result<[i32; 2]> {
        let mut values = [0; 2];
        for (value, file) in values.iter_mut().zip([&input, &output]) {
            // SAFETY: each file remains owned and open for the duration of this call.
            *value = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
            anyhow::ensure!(*value >= 0, "Could not inspect PTY file flags");
        }
        Ok(values)
    };
    let attributes = || -> anyhow::Result<[serde_json::Value; 2]> {
        let inspect = |file: &std::fs::File| -> anyhow::Result<serde_json::Value> {
            let mut value = std::mem::MaybeUninit::<libc::termios>::uninit();
            // SAFETY: the descriptor stays open, and tcgetattr initializes the value on success.
            anyhow::ensure!(
                unsafe { libc::tcgetattr(file.as_raw_fd(), value.as_mut_ptr()) } == 0,
                "Could not inspect PTY terminal attributes"
            );
            // SAFETY: tcgetattr succeeded above. Compare portable fields, never struct padding.
            let value = unsafe { value.assume_init() };
            Ok(serde_json::json!({
                "input_flags": value.c_iflag,
                "output_flags": value.c_oflag,
                "control_flags": value.c_cflag,
                "local_flags": value.c_lflag,
                "control_characters": value.c_cc.to_vec(),
                // SAFETY: both accessors read the initialized termios value only.
                "input_speed": unsafe { libc::cfgetispeed(&value) },
                "output_speed": unsafe { libc::cfgetospeed(&value) },
            }))
        };
        Ok([inspect(&input)?, inspect(&output)?])
    };
    let before = flags()?;
    let termios_before = attributes()?;
    let status = Command::new(executable)
        .args(arguments)
        .stdin(Stdio::from(input.try_clone()?))
        .stdout(Stdio::from(output.try_clone()?))
        .stderr(Stdio::from(output.try_clone()?))
        .status()?;
    let after = flags()?;
    let termios_after = attributes()?;
    std::fs::write(
        report,
        serde_json::to_vec(&serde_json::json!({
            "before": before,
            "after": after,
            "termios_before": termios_before,
            "termios_after": termios_after,
        }))?,
    )?;
    Ok(std::process::ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8))
}

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    match run() {
        Ok(status) => status,
        Err(error) => {
            eprintln!("PTY stdio probe failed: {error:#}");
            std::process::ExitCode::FAILURE
        },
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("The PTY file-flag probe requires Unix.");
    std::process::exit(1);
}

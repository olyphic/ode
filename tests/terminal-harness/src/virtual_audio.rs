//! An owned, clocked silent sink; never connects tests to the user's audio session.
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

pub(crate) struct VirtualAudio {
    child: Child,
    server: String,
}

impl VirtualAudio {
    pub(crate) fn start(root: &Path) -> Result<Self> {
        let directory = root.join("audio");
        fs::create_dir_all(&directory)?;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        let socket = directory.join("pulse.sock");
        let config = directory.join("fixture.pa");
        fs::write(
            &config,
            format!(
                "load-module module-null-sink sink_name=ode_fixture rate=48000 channels=2\n\
                 load-module module-native-protocol-unix socket={} auth-anonymous=1\n\
                 set-default-sink ode_fixture\n",
                socket.display()
            ),
        )?;
        let log = File::create(directory.join("daemon.log"))?;
        let mut command = Command::new("pulseaudio");
        command
            .args([
                "--daemonize=no",
                "--use-pid-file=no",
                "--exit-idle-time=-1",
                "--disallow-exit",
                "-n",
                "--file",
            ])
            .arg(config)
            .env_clear()
            .env("HOME", root.join("home"))
            .env("XDG_RUNTIME_DIR", &directory)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log));
        if let Some(path) = std::env::var_os("PATH") {
            command.env("PATH", path);
        }
        let child = command
            .spawn()
            .context("Start private PulseAudio fixture (install pulseaudio)")?;
        let mut audio = Self {
            child,
            server: format!("unix:{}", socket.display()),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if audio.child.try_wait()?.is_some() {
                bail!("Private PulseAudio fixture exited before creating its socket");
            }
            if socket.exists() {
                return Ok(audio);
            }
            if Instant::now() >= deadline {
                bail!("Private PulseAudio fixture did not create its socket before its deadline");
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub(crate) fn server(&self) -> &str {
        &self.server
    }
}

impl Drop for VirtualAudio {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

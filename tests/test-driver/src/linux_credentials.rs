//! Real Secret Service checks inside a disposable HOME and a private, attested D-Bus session.
//! No graphical prompt, desktop bus, host keyring, shell or Python is used.
use std::ffi::OsString;
use std::path::Path;

pub fn entry(session: bool, arguments: Vec<OsString>, workspace: &Path) -> anyhow::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        linux::entry(session, arguments, workspace)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (session, arguments, workspace);
        anyhow::bail!("Native Secret Service fixture requires Linux")
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::{self, File};
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result, bail, ensure};
    use serde::Serialize;

    use super::OsString;
    use crate::process::Limits;
    use crate::{infra, process};

    const PASSWORD: &[u8] = b"ode-disposable-fixture-only";
    const NAMES: [&str; 9] = [
        "native_disposable_roundtrip",
        "native_duplicate_store_preserves_original",
        "native_owner_and_key_id_isolation",
        "native_malformed_values_rejected",
        "native_persists_across_process",
        "native_linux_unavailable_bus_rejects_access",
        "native_linux_prepare_locked_item",
        "native_linux_locked_collection_rejects_access",
        "native_linux_cleanup_locked_item",
    ];
    #[derive(Default)]
    struct Arguments {
        binary: Option<PathBuf>,
        artifacts: Option<PathBuf>,
        root: Option<PathBuf>,
        nonce: Option<OsString>,
    }
    fn parse(arguments: Vec<OsString>, session: bool) -> Result<Arguments> {
        let mut result = Arguments::default();
        let mut args = arguments.into_iter();
        while let Some(argument) = args.next() {
            let value = args.next().context("Missing native fixture option value")?;
            match argument.to_str() {
                Some("--test-binary") if result.binary.is_none() => {
                    result.binary = Some(value.into())
                },
                Some("--artifacts") if result.artifacts.is_none() => {
                    result.artifacts = Some(value.into())
                },
                Some("--private-root") if session && result.root.is_none() => {
                    result.root = Some(value.into())
                },
                Some("--private-nonce") if session && result.nonce.is_none() => {
                    result.nonce = Some(value)
                },
                _ => bail!("Invalid native fixture option"),
            }
        }
        Ok(result)
    }
    fn limits(cleanup: bool, seconds: u64) -> Limits {
        Limits {
            timeout: Duration::from_secs(seconds),
            interrupt_grace: Duration::from_secs(2),
            kill_grace: Duration::from_secs(2),
            cleanup,
            ..Default::default()
        }
    }
    fn absolute_file(path: &Path) -> Result<()> {
        ensure!(path.is_absolute() && path.is_file(), "Native test executable must be absolute");
        Ok(())
    }
    fn private_directory(path: &Path) -> Result<()> {
        let meta = fs::symlink_metadata(path)?;
        ensure!(
            meta.is_dir() &&
                meta.uid() == unsafe { libc::geteuid() } &&
                meta.permissions().mode() & 0o077 == 0,
            "Fixture directory is not private"
        );
        ensure!(path.canonicalize()? == path, "Fixture path is not canonical");
        Ok(())
    }
    fn mkdir(path: &Path) -> Result<()> {
        fs::create_dir_all(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        Ok(())
    }
    fn xml(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }
    fn prepare(root: &Path, nonce: &str) -> Result<()> {
        for name in [
            "home",
            "config",
            "data",
            "cache",
            "state",
            "runtime",
            "runtime/keyring",
            "data/dbus-1/services",
        ] {
            mkdir(&root.join(name))?;
        }
        fs::write(root.join("private-session"), nonce)?;
        fs::set_permissions(root.join("private-session"), fs::Permissions::from_mode(0o600))?;
        fs::write(
            root.join("data/dbus-1/services/org.gnome.keyring.SystemPrompter.service"),
            "[D-BUS Service]\nName=org.gnome.keyring.SystemPrompter\nExec=/bin/false\n",
        )?;
        let socket = xml(root.join("runtime/bus").to_str().context("Non-UTF8 fixture path")?);
        let services = xml(root
            .join("data/dbus-1/services")
            .to_str()
            .context("Non-UTF8 fixture path")?);
        fs::write(
            root.join("bus.conf"),
            format!(
                "<busconfig><type>session</type><listen>unix:path={socket}</listen><auth>EXTERNAL</auth><servicedir>{services}</servicedir><policy context=\"default\"><allow own=\"*\"/><allow send_destination=\"*\"/><allow receive_sender=\"*\"/></policy></busconfig>"
            ),
        )?;
        Ok(())
    }
    fn environment(command: &mut Command, root: &Path) {
        for (key, name) in [
            ("HOME", "home"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_RUNTIME_DIR", "runtime"),
        ] {
            command.env(key, root.join(name));
        }
        command
            .env("XDG_DATA_DIRS", "/usr/local/share:/usr/share")
            .env("XDG_CONFIG_DIRS", "/etc/xdg")
            .env("ODE_NATIVE_TEST_PRIVATE_SESSION", "1")
            .env("ODE_NATIVE_TEST_LOCKED_ITEM", root.join("locked-item.json"));
    }
    fn session_command(program: impl AsRef<std::ffi::OsStr>, root: &Path) -> Result<Command> {
        let mut command = infra::base_command(program);
        environment(&mut command, root);
        command.env(
            "DBUS_SESSION_BUS_ADDRESS",
            std::env::var_os("DBUS_SESSION_BUS_ADDRESS").context("Private bus is absent")?,
        );
        Ok(command)
    }
    fn parent(pid: u32) -> Result<u32> {
        let raw = fs::read_to_string(format!("/proc/{pid}/stat"))?;
        raw.rsplit_once(')')
            .and_then(|(_, tail)| tail.split_whitespace().nth(1))
            .context("Missing process owner")?
            .parse()
            .map_err(Into::into)
    }
    fn attest(root: &Path, nonce: &OsString) -> Result<()> {
        private_directory(root)?;
        for name in ["home", "config", "data", "cache", "state", "runtime"] {
            private_directory(&root.join(name))?;
        }
        let marker = fs::symlink_metadata(root.join("private-session"))?;
        ensure!(
            marker.is_file() &&
                marker.uid() == unsafe { libc::geteuid() } &&
                marker.permissions().mode() & 0o077 == 0,
            "Private session marker is invalid"
        );
        let mut bytes = Vec::new();
        File::open(root.join("private-session"))?
            .take(129)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() == 64 && nonce.to_str().is_some_and(|value| value.as_bytes() == bytes),
            "Private session identity mismatch"
        );
        let socket = root.join("runtime/bus");
        let meta = fs::symlink_metadata(&socket)?;
        ensure!(
            meta.file_type().is_socket() && meta.uid() == unsafe { libc::geteuid() },
            "Private bus socket is invalid"
        );
        let expected = format!("unix:path={}", socket.to_str().context("Invalid bus path")?);
        let address = std::env::var("DBUS_SESSION_BUS_ADDRESS")?;
        ensure!(
            address.split(',').next() == Some(expected.as_str()),
            "Private bus address mismatch"
        );
        // Verify kernel peer ownership before sending any D-Bus message. A host socket alias
        // or manually invoked private entry point cannot be mistaken for this fixture bus.
        let stream = UnixStream::connect(socket)?;
        let mut credentials = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let result = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut credentials as *mut libc::ucred).cast(),
                &mut size,
            )
        };
        ensure!(
            result == 0 && credentials.uid == unsafe { libc::geteuid() },
            "Private bus peer is invalid"
        );
        let supervisor = unsafe { libc::getppid() };
        ensure!(
            supervisor > 1 &&
                credentials.pid > 1 &&
                parent(credentials.pid as u32)? == supervisor as u32,
            "Private bus peer is not owned by this session supervisor"
        );
        Ok(())
    }
    struct Daemon {
        child: Option<Child>,
    }
    impl Daemon {
        fn start(root: &Path) -> Result<Self> {
            let mut command = session_command("gnome-keyring-daemon", root)?;
            command
                .args(["--foreground", "--unlock", "--components=secrets"])
                .arg(format!("--control-directory={}", root.join("runtime/keyring").display()))
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let child = command.spawn()?;
            let mut daemon = Self { child: Some(child) };
            let mut input = daemon
                .child
                .as_mut()
                .and_then(|child| child.stdin.take())
                .context("Keyring password pipe is absent")?;
            input.write_all(PASSWORD)?;
            drop(input);
            Ok(daemon)
        }
        fn alive(&mut self) -> Result<bool> {
            let Some(child) = self.child.as_mut() else {
                return Ok(false);
            };
            if child.try_wait()?.is_some() {
                self.child = None;
                return Ok(false);
            }
            Ok(true)
        }
        fn stop(&mut self) -> Result<()> {
            let Some(child) = self.child.as_mut() else {
                return Ok(());
            };
            // try_wait may already have reaped an early exit; never signal a cached PID.
            if child.try_wait()?.is_some() {
                self.child = None;
                return Ok(());
            }
            unsafe {
                libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
            }
            let until = Instant::now() + Duration::from_secs(3);
            while Instant::now() < until {
                if child.try_wait()?.is_some() {
                    self.child = None;
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(10));
            }
            let _ = child.kill();
            let until = Instant::now() + Duration::from_secs(1);
            while Instant::now() < until {
                if child.try_wait()?.is_some() {
                    self.child = None;
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(10));
            }
            bail!("Private keyring daemon did not stop")
        }
    }
    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.stop();
        }
    }
    fn dbus(
        root: &Path,
        destination: &str,
        path: &str,
        method: &str,
        args: &[&str],
        cleanup: bool,
    ) -> Result<Vec<u8>> {
        let mut command = session_command("gdbus", root)?;
        command
            .args([
                "call",
                "--session",
                "--dest",
                destination,
                "--object-path",
                path,
                "--method",
                method,
            ])
            .args(args);
        let capture = process::run(&mut command, &limits(cleanup, 3))?;
        ensure!(capture.successful(), "Private D-Bus operation failed");
        Ok(capture.output().to_vec())
    }
    fn collection(root: &Path, daemon: &mut Daemon, cleanup: bool) -> Result<String> {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            ensure!(daemon.alive()?, "Private keyring exited before readiness");
            if let Ok(owner) = dbus(
                root,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus.NameHasOwner",
                &["org.freedesktop.secrets"],
                cleanup,
            ) && String::from_utf8_lossy(&owner).contains("true") &&
                let Ok(alias) = dbus(
                    root,
                    "org.freedesktop.secrets",
                    "/org/freedesktop/secrets",
                    "org.freedesktop.Secret.Service.ReadAlias",
                    &["default"],
                    cleanup,
                ) &&
                let Some(path) = parse_collection(&alias)
            {
                return Ok(path);
            }
            thread::sleep(Duration::from_millis(100));
        }
        bail!("Private Secret Service readiness timed out")
    }
    fn parse_collection(bytes: &[u8]) -> Option<String> {
        let text = std::str::from_utf8(bytes).ok()?;
        let path = text.split("objectpath '").nth(1)?.split('\'').next()?;
        let suffix = path.strip_prefix("/org/freedesktop/secrets/collection/")?;
        (!suffix.is_empty() &&
            suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'/'))
        .then(|| path.to_owned())
    }
    fn locked(root: &Path, collection: &str, expected: bool, cleanup: bool) -> Result<()> {
        let bytes = dbus(
            root,
            "org.freedesktop.secrets",
            collection,
            "org.freedesktop.DBus.Properties.Get",
            &["org.freedesktop.Secret.Collection", "Locked"],
            cleanup,
        )?;
        let text = std::str::from_utf8(&bytes)?;
        ensure!(
            if expected {
                text.trim() == "(<true>,)"
            } else {
                text.trim() == "(<false>,)"
            },
            "Private collection lock state is incorrect"
        );
        Ok(())
    }
    fn native(
        root: &Path,
        binary: &Path,
        artifacts: &Path,
        name: &str,
        locked: bool,
    ) -> Result<()> {
        let mut command = session_command(binary, root)?;
        if locked {
            command.env("ODE_NATIVE_TEST_LOCKED_COLLECTION", "1");
        }
        let full = format!("provider::tests::{name}");
        let record = infra::run_exact(
            &mut command,
            "native_secret_service",
            &full,
            &limits(name == NAMES[8], 40),
        )?;
        fs::write(artifacts.join(format!("{name}.json")), serde_json::to_vec_pretty(&record)?)?;
        ensure!(record.passed, "Native Secret Service check failed");
        println!("PASS: native Secret Service/{name}");
        Ok(())
    }
    fn inner(arguments: Arguments) -> Result<bool> {
        let root = arguments.root.context("Private root is absent")?;
        let nonce = arguments.nonce.context("Private identity is absent")?;
        attest(&root, &nonce)?;
        let binary = arguments.binary.context("Native binary is absent")?;
        absolute_file(&binary)?;
        let artifacts = arguments.artifacts.context("Artifacts are absent")?;
        ensure!(artifacts.is_absolute(), "Artifacts must be absolute");
        fs::create_dir_all(&artifacts)?;
        let names: Vec<_> = NAMES.iter().map(|name| format!("provider::tests::{name}")).collect();
        let mut listing = session_command(&binary, &root)?;
        infra::require_tests(
            &mut listing,
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
            &limits(false, 40),
        )?;
        let mut daemon = Daemon::start(&root)?;
        let mut default = collection(&root, &mut daemon, false)?;
        locked(&root, &default, false, false)?;
        for name in &NAMES[..7] {
            native(&root, &binary, &artifacts, name, false)?;
        }
        dbus(
            &root,
            "org.freedesktop.secrets",
            "/org/freedesktop/secrets",
            "org.freedesktop.Secret.Service.Lock",
            &[&format!("[objectpath '{default}']")],
            false,
        )?;
        locked(&root, &default, true, false)?;
        native(&root, &binary, &artifacts, NAMES[7], true)?;
        daemon.stop()?;
        daemon = Daemon::start(&root)?;
        default = collection(&root, &mut daemon, true)?;
        locked(&root, &default, false, true)?;
        native(&root, &binary, &artifacts, NAMES[8], false)?;
        ensure!(
            !root.join("locked-item.json").exists(),
            "Persisted private item cleanup did not finish"
        );
        daemon.stop()?;
        fs::write(artifacts.join("private-session.json"),b"{\"passed\":true,\"native_checks\":9,\"locked_existing_key_checked\":true,\"persisted_item_removed\":true}\n")?;
        Ok(true)
    }
    #[derive(Serialize)]
    struct Summary {
        passed: bool,
        fixture_removed: bool,
        process: process::Outcome,
    }
    fn outer(arguments: Arguments, workspace: &Path) -> Result<bool> {
        let binary = match arguments.binary {
            Some(path) => path,
            None => {
                let binaries = infra::build(workspace, "ode-native-credentials", None, false)?;
                ensure!(binaries.len() == 1, "Expected one native credential executable");
                binaries.into_values().next().context("No native credential executable")?
            },
        };
        absolute_file(&binary)?;
        let artifacts = arguments
            .artifacts
            .unwrap_or_else(|| workspace.join("target/native-credential-results"));
        ensure!(artifacts.is_absolute(), "Artifacts must be absolute");
        fs::create_dir_all(&artifacts)?;
        for name in NAMES.iter().map(|name| format!("{name}.json")).chain([
            "private-session.json".into(),
            "linux-credentials.json".into(),
        ]) {
            match fs::remove_file(artifacts.join(name)) {
                Ok(()) => {},
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
                Err(error) => return Err(error.into()),
            }
        }
        let fixture = tempfile::Builder::new().prefix("ode-native-credentials-").tempdir()?;
        let root = fixture.path().canonicalize()?;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        let mut random = [0u8; 32];
        getrandom::fill(&mut random)?;
        let nonce: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        prepare(&root, &nonce)?;
        let mut command = infra::base_command("dbus-run-session");
        environment(&mut command, &root);
        command
            .arg(format!("--config-file={}", root.join("bus.conf").display()))
            .arg("--")
            .arg(std::env::current_exe()?)
            .arg("__linux-credentials-session")
            .arg("--private-root")
            .arg(&root)
            .arg("--private-nonce")
            .arg(nonce)
            .arg("--test-binary")
            .arg(binary)
            .arg("--artifacts")
            .arg(&artifacts);
        let result = process::run(&mut command, &limits(false, 480));
        fixture.close()?;
        let removed = !root.exists();
        let capture = result?;
        let passed =
            capture.successful() && removed && artifacts.join("private-session.json").is_file();
        let summary = Summary {
            passed,
            fixture_removed: removed,
            process: capture.outcome.clone(),
        };
        fs::write(artifacts.join("linux-credentials.json"), serde_json::to_vec_pretty(&summary)?)?;
        println!("{}: private Linux Secret Service fixture", if passed { "PASS" } else { "FAIL" });
        Ok(passed)
    }
    pub(super) fn entry(session: bool, arguments: Vec<OsString>, workspace: &Path) -> Result<bool> {
        ensure!(
            unsafe { libc::geteuid() } != 0,
            "Run native Secret Service fixture as an unprivileged user"
        );
        let arguments = parse(arguments, session)?;
        if session {
            inner(arguments)
        } else {
            outer(arguments, workspace)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn collection_paths_are_bounded_to_real_secret_service_collections() {
            assert_eq!(
                parse_collection(b"(objectpath '/org/freedesktop/secrets/collection/login',)"),
                Some("/org/freedesktop/secrets/collection/login".into())
            );
            for invalid in [
                b"(objectpath '/',)".as_slice(),
                b"(objectpath '/org/freedesktop/secrets/collection/',)",
                b"(objectpath '/org/freedesktop/secrets/collection/bad-name',)",
            ] {
                assert!(parse_collection(invalid).is_none());
            }
        }
        #[test]
        fn private_arguments_cannot_be_supplied_to_outer_entry_or_duplicated() {
            assert!(parse(vec!["--private-root".into(), "/tmp".into()], false).is_err());
            assert!(
                parse(
                    vec![
                        "--test-binary".into(),
                        "/a".into(),
                        "--test-binary".into(),
                        "/b".into()
                    ],
                    false
                )
                .is_err()
            );
        }
    }
}

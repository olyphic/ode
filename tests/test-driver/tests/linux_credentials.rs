//! Private-bus failure and interruption checks. Native Linux tests require the disposable image.
#[cfg(not(target_os = "linux"))]
#[test]
fn linux_credential_entry_refuses_other_platforms_without_native_calls() {
    assert!(
        ode_test_driver::linux_credentials::entry(false, vec![], std::path::Path::new("/"))
            .is_err()
    );
}

#[cfg(target_os = "linux")]
mod native {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use ode_test_driver::process;

    fn finish(child: &mut Child) -> std::process::ExitStatus {
        let until = Instant::now() + Duration::from_secs(25);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                return status;
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("private fixture cleanup exceeded its test deadline");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn run(mode: &str, signal: Option<i32>) {
        let root = tempfile::Builder::new().prefix("ode-linux-safety-").tempdir().unwrap();
        let temporary = root.path().join("temporary");
        fs::create_dir(&temporary).unwrap();
        let payload = root.path().join("native-fixture");
        fs::copy(env!("CARGO_BIN_EXE_linux-credentials-fixture"), &payload).unwrap();
        fs::set_permissions(&payload, fs::Permissions::from_mode(0o700)).unwrap();
        let observation = root.path().join("observed.json");
        fs::write(
            payload.with_extension("json"),
            serde_json::to_vec(&serde_json::json!({"mode":mode,"observation":observation}))
                .unwrap(),
        )
        .unwrap();
        let artifacts = root.path().join("results");
        let shim = root.path().join("shims");
        if mode.starts_with("daemon-") {
            fs::create_dir(&shim).unwrap();
            let daemon = shim.join("gnome-keyring-daemon");
            fs::copy(env!("CARGO_BIN_EXE_linux-credentials-fixture"), &daemon).unwrap();
            fs::set_permissions(&daemon, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(
                daemon.with_extension("json"),
                serde_json::to_vec(&serde_json::json!({"mode":mode,"observation":observation}))
                    .unwrap(),
            )
            .unwrap();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_ode-test-driver"));
        if mode.starts_with("daemon-") {
            let mut paths = vec![shim];
            paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
            command.env("PATH", std::env::join_paths(paths).unwrap());
        }
        let mut child = command
            .args(["linux-credentials", "--test-binary"])
            .arg(payload)
            .arg("--artifacts")
            .arg(&artifacts)
            .env("TMPDIR", &temporary)
            .env("DISPLAY", "host-display-must-not-survive")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/invalid-parent-bus")
            .env("GNOME_KEYRING_CONTROL", "parent-control-must-not-survive")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(12);
        while !observation.is_file() {
            assert!(child.try_wait().unwrap().is_none(), "private native payload did not begin");
            assert!(Instant::now() < until, "private native payload did not become ready");
            std::thread::sleep(Duration::from_millis(10));
        }
        if let Some(signal) = signal {
            // Let the outer supervisor observe the now-live private bus/keyring descendants.
            std::thread::sleep(Duration::from_millis(250));
            unsafe {
                libc::kill(child.id() as libc::pid_t, signal);
            }
        }
        assert!(!finish(&mut child).success());
        let outcome: serde_json::Value =
            serde_json::from_slice(&fs::read(artifacts.join("linux-credentials.json")).unwrap())
                .unwrap();
        assert_eq!(outcome["passed"], false);
        assert_eq!(outcome["fixture_removed"], true);
        assert!(
            fs::read_dir(&temporary).unwrap().next().is_none(),
            "private HOME/runtime survived teardown"
        );
        let observed: serde_json::Value =
            serde_json::from_slice(&fs::read(observation).unwrap()).unwrap();
        let pids = observed["pids"].as_array().unwrap();
        assert!(pids.len() >= 3);
        for pid in pids {
            assert!(
                !process::process_running(pid.as_u64().unwrap() as u32),
                "owned private bus/keyring process survived"
            );
        }
        for entry in fs::read_dir(artifacts).unwrap() {
            let bytes = fs::read(entry.unwrap().path()).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("secret-canary") && !text.contains("unknown-error-canary"));
        }
    }
    #[test]
    #[ignore = "requires unprivileged disposable Linux image with GNOME Keyring and private D-Bus"]
    fn failed_native_check_removes_private_home_bus_and_keyring_without_raw_diagnostics() {
        run("failure", None);
    }
    #[test]
    #[ignore = "requires unprivileged disposable Linux image with GNOME Keyring and private D-Bus"]
    fn sigint_during_native_check_cleans_private_bus_keyring_and_files() {
        run("interrupt", Some(libc::SIGINT));
    }
    #[test]
    #[ignore = "requires unprivileged disposable Linux image with GNOME Keyring and private D-Bus"]
    fn sigterm_during_native_check_cleans_private_bus_keyring_and_files() {
        run("interrupt", Some(libc::SIGTERM));
    }

    #[test]
    #[ignore = "requires unprivileged disposable Linux image with private D-Bus"]
    fn an_early_daemon_exit_is_reaped_without_signalling_a_cached_pid() {
        run("daemon-exit", None);
    }
    #[test]
    #[ignore = "requires unprivileged disposable Linux image with private D-Bus"]
    fn a_daemon_ignoring_sigterm_is_hard_killed_and_reaped_within_deadline() {
        run("daemon-ignore", None);
    }
    #[test]
    fn direct_private_entry_rejects_unattested_roots_before_native_execution() {
        let root = tempfile::tempdir().unwrap();
        let result = ode_test_driver::linux_credentials::entry(
            true,
            vec![
                "--private-root".into(),
                root.path().as_os_str().to_owned(),
                "--private-nonce".into(),
                "invalid".into(),
                "--test-binary".into(),
                env!("CARGO_BIN_EXE_linux-credentials-fixture").into(),
                "--artifacts".into(),
                root.path().join("results").into_os_string(),
            ],
            Path::new("/"),
        );
        assert!(result.is_err());
        assert!(!root.path().join("results").exists());
    }
}

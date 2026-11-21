//! Bounded disposable real-server lifecycle; raw credentials and databases never become artifacts.
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use tempfile::TempDir;

use crate::infra;
use crate::process::{self, Limits};

pub const IMAGE: &str = "ghcr.io/matrix-construct/tuwunel:v2.0.0@sha256:3dde1e9b3503c68218f95415ec3ebff522bd945065ba76019d408543540d1730";
pub const TEST: &str = "real_accounts_sync_messages_media_spaces_and_encrypted_store_restart";
const PASSWORD: &str = "disposable-local-test-password-never-a-real-account";
const SERVER_NAME: &str = "tuwunel.test";

struct Options {
    artifacts: Option<PathBuf>,
    binary: Option<PathBuf>,
    command: Vec<OsString>,
}

fn parse(arguments: Vec<OsString>) -> Result<Options> {
    let mut options = Options { artifacts: None, binary: None, command: vec![] };
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--artifacts") => {
                ensure!(options.artifacts.is_none(), "Duplicate artifacts argument");
                let path = PathBuf::from(arguments.next().context("Missing artifacts directory")?);
                ensure!(path.is_absolute(), "Artifacts directory must be absolute");
                options.artifacts = Some(path);
            },
            Some("--test-binary") => {
                ensure!(options.binary.is_none(), "Duplicate test-binary argument");
                let path = PathBuf::from(arguments.next().context("Missing test executable")?);
                ensure!(
                    path.is_absolute() && path.is_file(),
                    "Test executable must be an absolute file"
                );
                options.binary = Some(path);
            },
            Some("--") => {
                options.command = arguments.collect();
                ensure!(
                    !options.command.is_empty() && !options.command[0].is_empty(),
                    "Expected a command after --"
                );
                break;
            },
            _ => bail!("Unknown Tuwunel argument"),
        }
    }
    ensure!(
        options.command.is_empty() || options.binary.is_none(),
        "Custom command cannot select an SDK test executable"
    );
    Ok(options)
}

fn random_hex<const N: usize>() -> Result<String> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("Fixture randomness unavailable"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn configuration(token: &str) -> String {
    format!(
        r#"[global]
server_name = "{SERVER_NAME}"
database_path = "/var/lib/tuwunel"
log = "warn"
[global.http.listen]
address = ["0.0.0.0"]
port = 8008
[global.federation]
enable = false
[global.media]
upload_min_free_space = "32 MiB"
[global.registration]
enable = true
token = "{token}"
grant_admin_to_first_user = false
displayname_suffix = ""
"#
    )
}

fn docker() -> Command {
    let mut command = infra::base_command("docker");
    // Docker alone may read its normal context. Test commands get only disposable ODE_* paths.
    for key in [
        "HOME",
        "USERPROFILE",
        "DOCKER_HOST",
        "DOCKER_CONTEXT",
        "DOCKER_CONFIG",
        "DOCKER_TLS_VERIFY",
        "DOCKER_CERT_PATH",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
}

fn limits(seconds: u64, cleanup: bool) -> Limits {
    Limits {
        timeout: Duration::from_secs(seconds),
        cleanup,
        ..Default::default()
    }
}

struct Server {
    work: TempDir,
    artifacts: PathBuf,
    name: String,
    token: String,
    attempted: bool,
    finished: bool,
}

impl Server {
    fn new(workspace: &Path, artifacts: Option<PathBuf>) -> Result<Self> {
        let name = format!("ode-tuwunel-{}-{}", std::process::id(), random_hex::<8>()?);
        let artifacts =
            artifacts.unwrap_or_else(|| workspace.join("target/test-artifacts").join(&name));
        ensure!(artifacts.is_absolute(), "Workspace/artifacts must be absolute");
        fs::create_dir_all(&artifacts)?;
        ensure!(fs::read_dir(&artifacts)?.next().is_none(), "Artifacts directory must be empty");
        let work = tempfile::Builder::new().prefix("ode-tuwunel-").tempdir()?;
        let directory = fs::DirBuilder::new();
        #[cfg(unix)]
        let mut directory = directory;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        directory.create(work.path().join("profiles"))?;
        let token = random_hex::<24>()?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(work.path().join("tuwunel.toml"))?
            .write_all(configuration(&token).as_bytes())?;
        fs::write(artifacts.join("image.txt"), format!("{IMAGE}\n"))?;
        fs::write(artifacts.join("container-name.txt"), format!("{name}\n"))?;
        Ok(Self {
            work,
            artifacts,
            name,
            token,
            attempted: false,
            finished: false,
        })
    }

    fn start(&mut self) -> Result<u16> {
        self.attempted = true; // Failed docker run may already have created our container.
        let mount = format!(
            "type=bind,source={},target=/etc/tuwunel-test.toml,readonly",
            self.work.path().join("tuwunel.toml").display()
        );
        let result = process::run(
            docker().args([
                "run",
                "--detach",
                "--name",
                &self.name,
                "--cpus",
                "2",
                "--memory",
                "2g",
                "--publish",
                "127.0.0.1::8008",
                "--tmpfs",
                "/var/lib/tuwunel:rw,nosuid,noexec,size=512m,mode=1777",
                "--mount",
                &mount,
                IMAGE,
                "--config",
                "/etc/tuwunel-test.toml",
            ]),
            &limits(180, false),
        )?;
        ensure!(result.successful(), "Disposable container could not start");
        let id = String::from_utf8_lossy(result.output()).trim().to_owned();
        ensure!(
            id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Invalid container identity"
        );
        fs::write(self.artifacts.join("container-id"), format!("{id}\n"))?;
        let port =
            process::run(docker().args(["port", &self.name, "8008/tcp"]), &limits(10, false))?;
        ensure!(port.successful(), "Disposable loopback port unavailable");
        let port = loopback_port(port.output())?;
        fs::write(self.artifacts.join("server-url.txt"), format!("http://127.0.0.1:{port}\n"))?;
        self.ready(port)?;
        Ok(port)
    }

    fn ready(&self, port: u16) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(90);
        while Instant::now() < until {
            let running = process::run(
                docker().args(["inspect", "--format", "{{.State.Running}}", &self.name]),
                &Limits {
                    timeout: until
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_secs(2)),
                    ..Default::default()
                },
            )?;
            ensure!(
                running.successful() && running.output().trim_ascii() == b"true",
                "Tuwunel exited before readiness"
            );
            if versions(
                port,
                until.saturating_duration_since(Instant::now()).min(Duration::from_secs(2)),
            )
            .is_ok()
            {
                return Ok(());
            }
            thread::sleep(
                until
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(250)),
            );
        }
        bail!("Tuwunel readiness exceeded 90 seconds")
    }

    fn command(
        &self,
        executable: impl AsRef<std::ffi::OsStr>,
        workspace: &Path,
        port: u16,
    ) -> Command {
        let mut command = infra::base_command(executable);
        command
            .current_dir(workspace)
            .env("ODE_TUWUNEL_URL", format!("http://127.0.0.1:{port}"))
            .env("ODE_TUWUNEL_SERVER_NAME", SERVER_NAME)
            .env("ODE_TUWUNEL_REGISTRATION_TOKEN", &self.token)
            .env("ODE_TUWUNEL_PROFILE_ROOT", self.work.path().join("profiles"))
            .env("ODE_TUWUNEL_ARTIFACTS", &self.artifacts);
        command
    }

    fn log(&self, name: &str, bytes: &[u8]) -> Result<()> {
        fs::write(
            self.artifacts.join(name),
            infra::sanitized_log(bytes, &[&self.token, PASSWORD])?,
        )?;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        if self.attempted {
            let mut log_limits = limits(15, true);
            log_limits.capture_stderr = true;
            if let Ok(log) =
                process::run(docker().args(["logs", "--tail", "4000", &self.name]), &log_limits)
            {
                let _ = self.log("server.log", log.output());
            }
            let removed =
                process::run(docker().args(["rm", "--force", &self.name]), &limits(20, true))?;
            if !removed.successful() {
                let exists = process::run(
                    docker().args([
                        "container",
                        "ls",
                        "--all",
                        "--filter",
                        &format!("name=^/{}$", self.name),
                        "--format",
                        "{{.Names}}",
                    ]),
                    &limits(5, true),
                )?;
                ensure!(
                    exists.successful() && exists.output().trim_ascii().is_empty(),
                    "Owned Tuwunel container could not be removed"
                );
            }
        }
        // Keep TempDir ownership until verification succeeds, so early errors retain its
        // best-effort Drop fallback. A successful child is not a successful fixture if its
        // private profiles/configuration could not be removed.
        match fs::remove_dir_all(self.work.path()) {
            Ok(()) => {},
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(_) => bail!("Private Tuwunel profiles could not be removed"),
        }
        ensure!(
            fs::symlink_metadata(self.work.path())
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
            "Private Tuwunel profiles still exist after cleanup"
        );
        self.finished = true;
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

fn loopback_port(bytes: &[u8]) -> Result<u16> {
    let text = std::str::from_utf8(bytes)?.trim();
    ensure!(!text.contains(['\n', '\r']), "Ambiguous published port");
    let port: u16 = text
        .strip_prefix("127.0.0.1:")
        .context("Non-loopback published port")?
        .parse()?;
    ensure!(port > 0, "Invalid published port");
    Ok(port)
}

fn versions(port: u16, timeout: Duration) -> Result<()> {
    ensure!(!timeout.is_zero(), "Readiness request deadline elapsed");
    let until = Instant::now() + timeout;
    let mut stream =
        TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), timeout)?;
    let remaining = until.saturating_duration_since(Instant::now());
    ensure!(!remaining.is_zero(), "Readiness request deadline elapsed");
    stream.set_write_timeout(Some(remaining))?;
    stream.write_all(
        b"GET /_matrix/client/versions HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )?;
    let mut bytes = vec![];
    let mut chunk = [0; 4096];
    loop {
        let remaining = until.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "Readiness request deadline elapsed");
        stream.set_read_timeout(Some(remaining))?;
        let count = stream.read(&mut chunk)?;
        if count == 0 {
            break;
        }
        ensure!(bytes.len() + count <= 64 * 1024, "Readiness response exceeds bound");
        bytes.extend_from_slice(&chunk[..count]);
    }
    validate_versions(&bytes)
}

fn validate_versions(bytes: &[u8]) -> Result<()> {
    let split = bytes
        .windows(4)
        .position(|part| part == b"\r\n\r\n")
        .context("Invalid readiness response")?;
    let header = std::str::from_utf8(&bytes[..split])?;
    ensure!(
        header.lines().next().and_then(|line| line.split_whitespace().nth(1)) == Some("200"),
        "Readiness HTTP failure"
    );
    let mut body = &bytes[split + 4..];
    let mut decoded = vec![];
    if header
        .lines()
        .any(|line| line.eq_ignore_ascii_case("transfer-encoding: chunked"))
    {
        loop {
            let line = body
                .windows(2)
                .position(|part| part == b"\r\n")
                .context("Invalid readiness chunk")?;
            let size = usize::from_str_radix(
                std::str::from_utf8(&body[..line])?.split(';').next().unwrap_or_default(),
                16,
            )?;
            body = &body[line + 2..];
            if size == 0 {
                break;
            }
            ensure!(
                size <= body.len().saturating_sub(2) && &body[size..size + 2] == b"\r\n",
                "Truncated readiness chunk"
            );
            decoded.extend_from_slice(&body[..size]);
            body = &body[size + 2..];
        }
        body = &decoded;
    }
    let value: serde_json::Value = serde_json::from_slice(body)?;
    ensure!(
        value["versions"].as_array().is_some_and(|versions| {
            versions
                .iter()
                .any(|version| version.as_str().is_some_and(|version| version.starts_with("v1.")))
        }),
        "No supported Matrix version"
    );
    Ok(())
}

fn execute(server: &mut Server, options: &Options, workspace: &Path) -> Result<bool> {
    let binary = if options.command.is_empty() {
        let binary = if let Some(binary) = &options.binary {
            binary.clone()
        } else {
            let result = infra::build(workspace, "ode-tuwunel-tests", Some("real_server"), false);
            fs::write(
                server.artifacts.join("build.log"),
                if result.is_ok() {
                    "Fixture compilation completed.\n"
                } else {
                    "Fixture compilation failed; raw compiler diagnostics remain private.\n"
                },
            )?;
            result?.remove("real_server").context("Missing real-server executable")?
        };
        infra::require_tests(&mut infra::base_command(&binary), &[TEST], &limits(30, false))?;
        fs::write(server.artifacts.join("test-list.txt"), format!("{TEST}: test\n"))?;
        Some(binary)
    } else {
        None
    };
    let port = server.start()?;
    println!("Disposable Tuwunel ready: http://127.0.0.1:{port}");
    if let Some(binary) = binary {
        let record = infra::run_exact(
            &mut server.command(binary, workspace, port),
            "real_server",
            TEST,
            &limits(300, false),
        )?;
        fs::write(server.artifacts.join("tests.json"), serde_json::to_vec_pretty(&record)?)?;
        fs::write(
            server.artifacts.join("tests.log"),
            format!("{}: {TEST}\n", if record.passed { "PASS" } else { "FAIL" }),
        )?;
        Ok(record.passed)
    } else {
        let mut command = server.command(&options.command[0], workspace, port);
        command.args(&options.command[1..]);
        let mut command_limits = limits(300, false);
        command_limits.capture_stderr = true;
        let capture = process::run(&mut command, &command_limits)?;
        server.log("tests.log", capture.output())?;
        fs::write(
            server.artifacts.join("custom-result.json"),
            serde_json::to_vec_pretty(&capture.outcome)?,
        )?;
        Ok(capture.successful())
    }
}

pub fn entry(arguments: Vec<OsString>, workspace: &Path) -> Result<bool> {
    let options = parse(arguments)?;
    ensure!(workspace.is_absolute(), "Workspace must be absolute");
    ensure!(
        process::run(docker().arg("info"), &limits(20, false))?.successful(),
        "Docker daemon unavailable"
    );
    let mut server = Server::new(workspace, options.artifacts.clone())?;
    let result = execute(&mut server, &options, workspace);
    let cleanup = server.finish();
    if cleanup.is_ok() &&
        let Ok(passed) = &result
    {
        let scenario = if options.command.is_empty() {
            "real Tuwunel SDK scenario"
        } else {
            "custom Tuwunel command (SDK scenario not claimed)"
        };
        println!("{}: {scenario}", if *passed { "PASS" } else { "FAIL" });
    }
    println!("Tuwunel test artifacts: {}", server.artifacts.display());
    cleanup?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_profiles_and_configuration_are_removed_and_artifacts_cannot_be_reused() {
        let root = tempfile::tempdir().unwrap();
        let artifacts = root.path().join("artifacts");
        let server = Server::new(root.path(), Some(artifacts.clone())).unwrap();
        let work = server.work.path().to_owned();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(work.join("profiles")).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(work.join("tuwunel.toml")).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        drop(server);
        assert!(!work.exists());
        assert!(Server::new(root.path(), Some(artifacts)).is_err());
    }

    #[test]
    fn explicit_cleanup_failure_cannot_mark_the_fixture_finished_and_can_be_retried() {
        let root = tempfile::tempdir().unwrap();
        let mut server = Server::new(root.path(), Some(root.path().join("artifacts"))).unwrap();
        let original = server.work.path().to_owned();
        let moved = root.path().join("moved-private-work");
        fs::rename(&original, &moved).unwrap();
        fs::write(&original, b"synthetic cleanup blocker").unwrap();
        let failed = server.finish().is_err();
        let finished = server.finished;
        // Restore ownership before assertions so even a regression/panic leaves no fixture data.
        let _ = fs::remove_file(&original);
        fs::rename(&moved, &original).unwrap();
        assert!(failed, "A removal error must fail explicit fixture cleanup");
        assert!(!finished, "Cleanup failure must retain retry/Drop ownership");
        server.finish().unwrap();
        assert!(server.finished && !original.exists());
    }

    #[test]
    fn slow_byte_drips_cannot_extend_the_absolute_readiness_deadline() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let peer = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            let _ = stream.read(&mut [0u8; 1024]);
            if stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").is_err() {
                return;
            }
            let payload = format!(r#"{{"versions":["v1.11"]}}{}"#, " ".repeat(80));
            for byte in payload.bytes() {
                if stream.write_all(&[byte]).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(40));
            }
        });
        let start = Instant::now();
        assert!(versions(port, Duration::from_millis(120)).is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
        peer.join().unwrap();
    }

    #[test]
    fn cli_rejects_relative_empty_unknown_and_duplicate_arguments() {
        for arguments in [
            vec!["--"],
            vec!["--artifacts", "relative"],
            vec!["--other"],
            vec!["--artifacts", "/tmp/a", "--artifacts", "/tmp/b"],
        ] {
            assert!(parse(arguments.into_iter().map(OsString::from).collect()).is_err());
        }
        assert_eq!(
            parse(vec!["--".into(), "custom".into(), "--unaltered".into()])
                .unwrap()
                .command
                .len(),
            2
        );
    }
    #[test]
    fn configuration_and_port_contract_stay_private_and_loopback_only() {
        let token = random_hex::<24>().unwrap();
        assert_eq!(token.len(), 48);
        assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let config = configuration(&token);
        assert!(config.contains("[global.federation]\nenable = false") && config.contains(&token));
        assert!(config.contains("upload_min_free_space = \"32 MiB\""));
        assert_eq!(loopback_port(b"127.0.0.1:31415\n").unwrap(), 31415);
        for port in [
            b"0.0.0.0:1234".as_slice(),
            b"127.0.0.1:0",
            b"127.0.0.1:1\n127.0.0.1:2",
            b"127.0.0.1:65536",
        ] {
            assert!(loopback_port(port).is_err());
        }
    }
    #[test]
    fn readiness_requires_json_versions_and_handles_chunked_responses() {
        let body = br#"{"versions":["v1.11"]}"#;
        validate_versions(&[b"HTTP/1.1 200 OK\r\n\r\n".as_slice(), body].concat()).unwrap();
        let chunked = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            body.len(),
            std::str::from_utf8(body).unwrap()
        );
        validate_versions(chunked.as_bytes()).unwrap();
        for invalid in [
            b"HTTP/1.1 503 Error\r\n\r\n{}".as_slice(),
            b"HTTP/1.1 200 OK\r\n\r\n{}",
            b"HTTP/1.1 200 OK\r\n\r\n{bad-json",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffff\r\nshort",
        ] {
            assert!(validate_versions(invalid).is_err());
        }
    }
}

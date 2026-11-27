//! Reusable, isolated terminal tests for a prebuilt ode. Rendering is parsed by vt100,
//! never by a custom terminal emulator. All artifacts are sanitized before writing.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize};
use tempfile::TempDir;
use zeroize::Zeroizing;

#[cfg(target_os = "linux")]
mod virtual_audio;

pub mod kitty;
pub mod matrix;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageProtocol {
    #[default]
    Blocks,
    Kitty,
}

#[derive(Default)]
pub struct SpawnOptions {
    /// Explicitly emulate a terminal with native OSC 8 hyperlink support.
    pub hyperlinks: bool,
    /// Exercise platform config discovery instead of passing the fixture's explicit -C.
    pub discover_config: bool,
    pub image_protocol: ImageProtocol,
    /// Explicitly exercise graphics-capable avatar rendering or text-only fallbacks.
    pub graphics: Option<bool>,
    /// Emulate terminals that report cell counts but no physical pixel resolution.
    pub unknown_pixel_size: bool,
    /// Replace only the child's command lookup path with an owned fixture directory.
    pub command_path: Option<PathBuf>,
    /// A test-only launcher that retains independent stdin/stdout file descriptions.
    pub stdio_probe: Option<PathBuf>,
    /// Isolate native Linux video audio in a clocked, silent fixture sink.
    pub virtual_audio: bool,
}

const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
const RAW_OUTPUT_LIMIT: usize = 256 * 1024 * 1024;
const WAIT: Duration = Duration::from_secs(8);

/// Discard APC payloads incrementally: native images may contain megabytes of base64,
/// but neither masking assertions nor sanitized failure artifacts need to retain them.
/// Ordinary text and escape sequences (including clipboard output) remain inspectable.
#[derive(Default)]
struct Capture {
    escape: bool,
    apc: bool,
}

impl Capture {
    fn append(&mut self, bytes: &[u8], output: &mut Vec<u8>) {
        for &byte in bytes {
            if self.apc {
                if self.escape && byte == b'\\' {
                    self.apc = false;
                    self.escape = false;
                } else {
                    self.escape = byte == 0x1b;
                }
            } else if self.escape {
                self.escape = false;
                if byte == b'_' {
                    self.apc = true;
                } else {
                    output.push(0x1b);
                    if byte == 0x1b {
                        self.escape = true;
                    } else {
                        output.push(byte);
                    }
                }
            } else if byte == 0x1b {
                self.escape = true;
            } else {
                output.push(byte);
            }
        }
    }
}

/// No real account metadata, keychain or profile is used by a fixture.
pub struct Fixture {
    directory: TempDir,
    config: PathBuf,
    generated: RefCell<Option<GeneratedConfiguration>>,
}

struct GeneratedConfiguration {
    path: PathBuf,
    source: Vec<u8>,
    legacy: BTreeMap<PathBuf, Vec<u8>>,
}

impl Fixture {
    pub fn new() -> Result<Self> {
        let directory = tempfile::Builder::new().prefix("ode-rust-terminal-").tempdir()?;
        let config = directory.path().join("config/ode/config.toml");
        fs::create_dir_all(config.parent().context("Missing fixture config parent")?)?;
        fs::create_dir_all(directory.path().join("home"))?;
        fs::create_dir_all(directory.path().join("tmp"))?;
        let mut source = "[settings.security]\nprovider = \"passphrase\"\n\n[dirs]\n".to_owned();
        for name in ["data", "cache", "downloads"] {
            source.push_str(&format!(
                "{name} = {}\n",
                serde_json::to_string(&directory.path().join(name).to_string_lossy())?
            ));
        }
        source.push_str(&format!(
            "\n[logging]\ndirectory = {}\n",
            serde_json::to_string(&directory.path().join("logs").to_string_lossy())?
        ));
        fs::write(&config, source)?;
        Ok(Self { directory, config, generated: RefCell::new(None) })
    }

    pub fn root(&self) -> &Path {
        self.directory.path()
    }
    pub fn config(&self) -> &Path {
        &self.config
    }

    pub fn lua_config(&self) -> PathBuf {
        self.config.with_extension("lua")
    }

    pub fn registry(&self) -> PathBuf {
        self.root().join("data/application.sqlite3")
    }

    /// Public metadata only, read without creating or mutating the registry.
    pub fn account_users(&self) -> Result<Vec<String>> {
        if !self.registry().exists() {
            return Ok(vec![]);
        }
        let connection = rusqlite::Connection::open_with_flags(
            self.registry(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let mut query = connection
            .prepare("SELECT user_id FROM accounts WHERE removed=0 ORDER BY position,name")?;
        Ok(query
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn app_state(&self, key: &str) -> Result<Option<String>> {
        use rusqlite::OptionalExtension;
        if !self.registry().exists() {
            return Ok(None);
        }
        let connection = rusqlite::Connection::open_with_flags(
            self.registry(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        Ok(connection
            .query_row("SELECT value FROM app_state WHERE key=?1", [key], |row| row.get(0))
            .optional()?)
    }

    fn cli_environment(&self, command: &mut Command) {
        command.env_clear().current_dir(self.root());
        for name in ["PATH", "SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        for (name, value) in [
            ("HOME", self.root().join("home")),
            ("USERPROFILE", self.root().join("home")),
            ("APPDATA", self.root().join("appdata")),
            ("LOCALAPPDATA", self.root().join("localappdata")),
            ("XDG_CONFIG_HOME", self.root().join("config")),
            ("XDG_DATA_HOME", self.root().join("xdg-data")),
            ("XDG_CACHE_HOME", self.root().join("xdg-cache")),
            ("XDG_STATE_HOME", self.root().join("state")),
            ("TMPDIR", self.root().join("tmp")),
            ("TEMP", self.root().join("tmp")),
            ("TMP", self.root().join("tmp")),
        ] {
            command.env(name, value);
        }
        command.env("LANG", "C.UTF-8");
    }

    /// Explicit fixture-only import. Never applies to a handwritten Lua entry.
    /// The originals stay available as migration evidence and test inputs.
    fn prepare_configuration(&self, binary: &Path, discover: bool) -> Result<()> {
        fn legacy_files(
            path: &Path,
            result: &mut BTreeMap<PathBuf, Vec<u8>>,
            depth: usize,
        ) -> Result<()> {
            anyhow::ensure!(depth <= 16, "Fixture configuration nesting exceeded its bound");
            if !path.is_dir() {
                return Ok(());
            }
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    legacy_files(&entry.path(), result, depth + 1)?;
                } else if entry.file_type()?.is_file() &&
                    entry.file_name() != "account-state.json" &&
                    entry
                        .path()
                        .extension()
                        .is_some_and(|extension| extension == "toml" || extension == "json")
                {
                    result.insert(entry.path(), fs::read(entry.path())?);
                }
            }
            Ok(())
        }
        let mut legacy = BTreeMap::new();
        let xdg = self.config.parent().context("Missing fixture config parent")?;
        legacy_files(xdg, &mut legacy, 0)?;
        if discover {
            legacy_files(
                &self.root().join("home/Library/Application Support/ode"),
                &mut legacy,
                0,
            )?;
            legacy_files(&self.root().join("appdata/ode"), &mut legacy, 0)?;
        }
        if let Some(generated) = self.generated.borrow().as_ref() {
            if generated.legacy == legacy {
                return Ok(());
            }
            anyhow::ensure!(
                fs::read(&generated.path)? == generated.source,
                "Fixture attempted to replace a handwritten Lua configuration"
            );
            fs::remove_file(&generated.path)?;
        } else {
            let handwritten = self.lua_config().exists() ||
                discover &&
                    [
                        self.root().join("home/Library/Application Support/ode/config.lua"),
                        self.root().join("appdata/ode/config.lua"),
                    ]
                    .iter()
                    .any(|path| path.exists());
            if handwritten {
                return Ok(());
            }
        }
        if legacy.is_empty() {
            return Ok(());
        }
        let mut command = Command::new(binary);
        command.args(["config", "migrate", "--apply"]);
        if !discover {
            command.arg("-C").arg(xdg);
        }
        self.cli_environment(&mut command);
        // The known CLI is bounded independently of PTY session timeouts. No raw
        // output or credential material enters parent diagnostics.
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                bail!("Fixture configuration migration exceeded its deadline");
            }
            thread::sleep(Duration::from_millis(10));
        };
        anyhow::ensure!(status.success(), "Fixture configuration migration failed");
        let target = [
            self.root().join("home/Library/Application Support/ode/config.lua"),
            self.root().join("appdata/ode/config.lua"),
            self.lua_config(),
        ]
        .into_iter()
        .find(|path| path.is_file())
        .context("Fixture migration produced no Lua entry")?;
        let source = fs::read(&target)?;
        *self.generated.borrow_mut() =
            Some(GeneratedConfiguration { path: target, source, legacy });
        Ok(())
    }

    pub fn profile(&self, name: &str) -> PathBuf {
        self.root().join("data/profiles").join(name)
    }
}

#[derive(Default)]
struct Redactor {
    secrets: Vec<Zeroizing<String>>,
}

impl Redactor {
    fn register(&mut self, value: &str) {
        if !value.is_empty() && !self.secrets.iter().any(|secret| secret.as_str() == value) {
            self.secrets.push(Zeroizing::new(value.to_owned()));
        }
    }

    fn sanitize(&self, bytes: &[u8]) -> String {
        // Strip escape sequences before replacement so SGR-interrupted credentials cannot
        // bypass redaction. Call only on a complete accumulated transcript, not each chunk.
        let plain = strip_ansi_escapes::strip(bytes);
        let mut text = String::from_utf8_lossy(&plain).into_owned();
        for value in &self.secrets {
            text = text.replace(value.as_str(), "[REDACTED]");
            if let Ok(encoded) = serde_json::to_string(value.as_str()) &&
                let Some(encoded) =
                    encoded.strip_prefix('"').and_then(|body| body.strip_suffix('"'))
            {
                text = text.replace(encoded, "[REDACTED]");
            }
        }
        text.chars()
            .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
            .collect()
    }

    fn leaked(&self, output: &[u8], screen: &str) -> bool {
        let plain = strip_ansi_escapes::strip(output);
        self.secrets.iter().any(|value| {
            screen.contains(value.as_str()) ||
                plain.windows(value.len()).any(|part| part == value.as_bytes())
        })
    }
}

/// Exact terminal capability requests only; vt100 handles the display itself.
#[derive(Default)]
struct Queries {
    tail: Vec<u8>,
    unknown_pixel_size: bool,
    hyperlinks: bool,
}

impl Queries {
    fn responses(
        &mut self,
        bytes: &[u8],
        rows: u16,
        columns: u16,
        cursor: (u16, u16),
    ) -> Vec<Vec<u8>> {
        let previous = self.tail.len();
        self.tail.extend_from_slice(bytes);
        let mut requests: Vec<(&[u8], Vec<u8>)> = vec![
            (b"\x1b[6n", format!("\x1b[{};{}R", cursor.0 + 1, cursor.1 + 1).into_bytes()),
            (b"\x1b[c", b"\x1b[?1;2c".to_vec()),
            (b"\x1b[>c", b"\x1b[>0;0;0c".to_vec()),
            (b"\x1b[>0c", b"\x1b[>0;0;0c".to_vec()),
            (b"\x1b[?u", b"\x1b[?0u".to_vec()),
            (b"\x1b[18t", format!("\x1b[8;{rows};{columns}t").into_bytes()),
            (b"\x1b[14t", format!("\x1b[4;{};{}t", rows * 16, columns * 8).into_bytes()),
            (b"\x1b]10;?\x1b\\", b"\x1b]10;rgb:dddd/dddd/dddd\x1b\\".to_vec()),
            (b"\x1b]11;?\x1b\\", b"\x1b]11;rgb:1111/1111/1111\x1b\\".to_vec()),
        ];
        if self.hyperlinks {
            // Emulate the remote client, preserving SSH isolation. OpenTUI
            // discovers remote hyperlink support through XTVERSION.
            requests.push((b"\x1b[>0q", b"\x1bP>|ghostty 1.1.3\x1b\\".to_vec()));
            requests.push((b"\x1b[>q", b"\x1bP>|ghostty 1.1.3\x1b\\".to_vec()));
        }
        let mut found = Vec::new();
        for (request, reply) in &requests {
            if self.unknown_pixel_size && *request == b"\x1b[14t" {
                continue;
            }
            for (offset, part) in self.tail.windows(request.len()).enumerate() {
                if part == *request && offset + request.len() > previous {
                    found.push((offset, reply.clone()));
                }
            }
        }
        found.sort_by_key(|(offset, _)| *offset);
        let keep = self.tail.len().saturating_sub(32);
        self.tail.drain(..keep);
        found.into_iter().map(|(_, reply)| reply).collect()
    }
}

/// The output reader is bounded and owns no user credentials. Drop kills/reaps an
/// unfinished child and releases the PTY; every wait also has a session deadline.
pub struct Terminal {
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    writer: Option<Box<dyn Write + Send>>,
    output: Receiver<Vec<u8>>,
    reader: Option<JoinHandle<()>>,
    parser: vt100::Parser,
    transcript: Zeroizing<Vec<u8>>,
    capture: Capture,
    output_bytes: usize,
    unknown_pixel_size: bool,
    redactor: Redactor,
    queries: Queries,
    kitty: Option<kitty::Kitty>,
    name: String,
    deadline: Instant,
    artifact: Option<PathBuf>,
    finished: bool,
    #[cfg(unix)]
    original_termios: String,
    #[cfg(target_os = "linux")]
    _virtual_audio: Option<virtual_audio::VirtualAudio>,
}

impl Terminal {
    pub fn spawn(
        fixture: &Fixture,
        name: &str,
        arguments: &[&str],
        columns: u16,
        rows: u16,
    ) -> Result<Self> {
        Self::spawn_with_options(fixture, name, arguments, columns, rows, SpawnOptions::default())
    }

    pub fn spawn_with_options(
        fixture: &Fixture,
        name: &str,
        arguments: &[&str],
        columns: u16,
        rows: u16,
        options: SpawnOptions,
    ) -> Result<Self> {
        let binary = std::env::var_os("ODE_TEST_BINARY")
            .map(PathBuf::from)
            .context("Set ODE_TEST_BINARY to the absolute path of a prebuilt ode binary")?;
        if !binary.is_absolute() || !binary.is_file() {
            bail!("ODE_TEST_BINARY must name an existing absolute file");
        }
        fixture.prepare_configuration(&binary, options.discover_config)?;
        let rows_nonzero = NonZeroU16::new(rows).context("PTY rows must be positive")?;
        let columns_nonzero = NonZeroU16::new(columns).context("PTY columns must be positive")?;
        let pair = portable_pty::native_pty_system().openpty(PtySize {
            rows,
            cols: columns,
            pixel_width: if options.unknown_pixel_size {
                0
            } else {
                columns * 8
            },
            pixel_height: if options.unknown_pixel_size {
                0
            } else {
                rows * 16
            },
        })?;
        #[cfg(unix)]
        let original_termios =
            format!("{:?}", pair.master.get_termios().context("PTY has no termios snapshot")?);
        let mut command = if let Some(launcher) = &options.stdio_probe {
            if !launcher.is_absolute() || !launcher.is_file() {
                bail!("The stdio probe must name an existing absolute file");
            }
            let mut command = CommandBuilder::new(launcher);
            command.arg(fixture.root().join("stdio-flags.json"));
            command.arg(&binary);
            command
        } else {
            CommandBuilder::new(&binary)
        };
        command.args(arguments);
        if !options.discover_config {
            command.arg("-C");
            command.arg(fixture.config().parent().context("Missing fixture config parent")?);
        }
        command.cwd(fixture.root());
        command.env_clear();
        for name in ["PATH", "SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        if let Some(path) = &options.command_path {
            anyhow::ensure!(
                path.is_absolute() && path.is_dir(),
                "Command path must be an absolute fixture directory"
            );
            command.env("PATH", path);
        }
        for (name, value) in [
            ("HOME", fixture.root().join("home")),
            ("USERPROFILE", fixture.root().join("home")),
            ("APPDATA", fixture.root().join("appdata")),
            ("LOCALAPPDATA", fixture.root().join("localappdata")),
            ("XDG_CONFIG_HOME", fixture.root().join("config")),
            ("XDG_DATA_HOME", fixture.root().join("xdg-data")),
            ("XDG_CACHE_HOME", fixture.root().join("xdg-cache")),
            ("XDG_STATE_HOME", fixture.root().join("state")),
            ("TMPDIR", fixture.root().join("tmp")),
            ("TEMP", fixture.root().join("tmp")),
            ("TMP", fixture.root().join("tmp")),
        ] {
            command.env(name, value);
        }
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.env("LANG", "C.UTF-8");
        #[cfg(target_os = "linux")]
        let virtual_audio = options
            .virtual_audio
            .then(|| virtual_audio::VirtualAudio::start(fixture.root()))
            .transpose()?;
        #[cfg(target_os = "linux")]
        if let Some(audio) = &virtual_audio {
            command.env("PULSE_SERVER", audio.server());
        }
        command.env("OPENTUI_IMAGE_PROTOCOL", match options.image_protocol {
            ImageProtocol::Blocks => "blocks",
            ImageProtocol::Kitty => "kitty",
        });
        if let Some(graphics) = options.graphics {
            command.env("OPENTUI_GRAPHICS", if graphics { "true" } else { "false" });
        }
        command.env("SSH_CONNECTION", "192.0.2.1 54231 192.0.2.2 22");
        // Acquire fallible PTY handles before spawning a process that would need cleanup.
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|_| anyhow!("Could not spawn the isolated ode process"))?;
        drop(pair.slave);
        let (sender, output) = mpsc::sync_channel(64);
        let reader = thread::spawn(move || {
            let mut bytes = [0u8; 8192];
            loop {
                let count = match reader.read(&mut bytes) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => count,
                };
                if sender.send(bytes[..count].to_vec()).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            master: pair.master,
            child,
            writer: Some(writer),
            output,
            reader: Some(reader),
            parser: vt100::Parser::new(rows_nonzero, columns_nonzero, 0),
            transcript: Zeroizing::new(Vec::new()),
            capture: Capture::default(),
            output_bytes: 0,
            unknown_pixel_size: options.unknown_pixel_size,
            redactor: Redactor::default(),
            queries: Queries {
                unknown_pixel_size: options.unknown_pixel_size,
                hyperlinks: options.hyperlinks,
                ..Default::default()
            },
            kitty: (options.image_protocol == ImageProtocol::Kitty)
                .then(|| kitty::Kitty::new(rows, columns)),
            name: name.into(),
            deadline: Instant::now() + Duration::from_secs(45),
            artifact: None,
            finished: false,
            #[cfg(unix)]
            original_termios,
            #[cfg(target_os = "linux")]
            _virtual_audio: virtual_audio,
        })
    }

    /// Register passwords, passphrases and tokens before sending them or starting authentication.
    pub fn register_secret(&mut self, value: &str) {
        self.redactor.register(value);
    }

    /// Longer integration scenarios still have a hard session-wide deadline.
    pub fn set_session_timeout(&mut self, duration: Duration) {
        self.deadline = Instant::now() + duration.min(Duration::from_secs(300));
    }

    /// The owned child only, for opt-in process measurements (never the test runner).
    pub fn process_id(&self) -> Result<u32> {
        self.child.process_id().context("Owned terminal child has no process ID")
    }

    /// Native output activity including graphics; no terminal content or secrets are exposed.
    pub fn output_bytes(&self) -> usize {
        self.output_bytes
    }

    pub fn process_exited(&mut self) -> Result<bool> {
        Ok(self.child.try_wait()?.is_some())
    }
    pub fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }

    pub fn kitty(&self) -> Option<&kitty::Kitty> {
        self.kitty.as_ref()
    }
    pub fn text(&self) -> String {
        self.screen().contents()
    }

    /// Inspect only the expected synthetic clipboard value, never expose a raw capture.
    pub fn clipboard_matches(&self, expected: &str) -> bool {
        self.clipboard_matches_since(expected, 0)
    }

    /// A checkpoint in the bounded, append-only capture, without exposing its content.
    pub fn output_checkpoint(&self) -> usize {
        self.transcript.len()
    }

    /// Require a new complete clipboard command after an observed UI transition.
    pub fn clipboard_matches_since(&self, expected: &str, checkpoint: usize) -> bool {
        let output = self.transcript.get(checkpoint..).unwrap_or_default();
        let value = base64::engine::general_purpose::STANDARD.encode(expected);
        [
            format!("\x1b]52;c;{value}\x07"),
            format!("\x1b]52;c;{value}\x1b\\"),
        ]
        .iter()
        .any(|command| output.windows(command.len()).any(|part| part == command.as_bytes()))
    }

    /// Inspect an exact synthetic native hyperlink destination, never raw output.
    pub fn osc8_matches(&self, expected: &str) -> bool {
        self.osc8_matches_since(expected, 0)
    }

    /// Bounded diagnostic counts for an expected synthetic URL, without raw capture access.
    pub fn hyperlink_observation(&self, expected: &str) -> (usize, bool) {
        (
            self.transcript.windows(4).filter(|bytes| *bytes == b"\x1b]8;").count(),
            !expected.is_empty() &&
                self.transcript
                    .windows(expected.len())
                    .any(|bytes| bytes == expected.as_bytes()),
        )
    }

    /// This proves a new emission, not the current hyperlink state of previously painted cells.
    pub fn osc8_matches_since(&self, expected: &str, checkpoint: usize) -> bool {
        Self::osc8_in_output(self.transcript.get(checkpoint..).unwrap_or_default(), expected)
    }

    fn osc8_in_output(output: &[u8], expected: &str) -> bool {
        if expected.is_empty() {
            return false;
        }
        output.windows(4).enumerate().any(|(index, prefix)| {
            if prefix != b"\x1b]8;" {
                return false;
            }
            let tail = &output[index + 4..];
            let Some(separator) = tail.iter().position(|byte| matches!(byte, b';' | 7 | 27)) else {
                return false;
            };
            if tail[separator] != b';' {
                return false;
            }
            let destination = &tail[separator + 1..];
            destination
                .strip_prefix(expected.as_bytes())
                .is_some_and(|suffix| suffix.starts_with(b"\x07") || suffix.starts_with(b"\x1b\\"))
        })
    }

    pub fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.writer.as_mut().context("PTY input is closed")?.write_all(bytes)?;
        self.writer.as_mut().context("PTY input is closed")?.flush()?;
        Ok(())
    }

    /// Invoke an action by name without depending on the current pane's direction.
    pub fn invoke_command(&mut self, name: &str) -> Result<()> {
        // A preceding legacy Escape needs its 20 ms parser deadline before a new
        // escape-prefixed chord. These destination helpers do not test Alt-prefix ambiguity.
        self.pump(Duration::from_millis(100))?;
        self.send(b"\x1b[112;6u")?;
        self.wait_text("Command palette")?;
        self.paste(name)?;
        // Observe query publication before Enter can activate the previous default command.
        let (_, header_row) =
            self.locate_last("Command palette").context("Command picker header")?;
        self.wait("the filtered command row is published before activation", |screen| {
            screen
                .contents()
                .lines()
                .enumerate()
                .any(|(row, line)| row > usize::from(header_row) && line.contains(name))
        })?;
        self.send(b"\r")?;
        self.wait("named action closes the command picker", |screen| {
            !screen.contents().contains("Command palette")
        })
    }

    /// Explicit destination focus, independent of directional pane keys and legacy LF editing.
    pub fn focus_composer(&mut self) -> Result<()> {
        self.invoke_command("Write a message")
    }

    pub fn focus_messages(&mut self) -> Result<()> {
        self.invoke_command("Focus messages")
    }

    pub fn paste(&mut self, text: &str) -> Result<()> {
        let mut bytes = Zeroizing::new(b"\x1b[200~".to_vec());
        bytes.extend_from_slice(text.as_bytes());
        bytes.extend_from_slice(b"\x1b[201~");
        self.send(&bytes)
    }

    pub fn pump(&mut self, duration: Duration) -> Result<()> {
        let until = (Instant::now() + duration).min(self.deadline);
        loop {
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match self.output.recv_timeout(remaining.min(Duration::from_millis(30))) {
                Ok(bytes) => {
                    if bytes.len() > RAW_OUTPUT_LIMIT - self.output_bytes {
                        return Err(
                            self.failure("Terminal raw output exceeded its bounded stream limit")
                        );
                    }
                    self.output_bytes += bytes.len();
                    self.capture.append(&bytes, &mut self.transcript);
                    if self.transcript.len() > OUTPUT_LIMIT {
                        return Err(
                            self.failure("Terminal output exceeded the bounded transcript limit")
                        );
                    }
                    self.parser.process(&bytes);
                    let mut graphics_replies = Vec::new();
                    if let Some(kitty) = &mut self.kitty {
                        if let Err(error) = kitty.feed(&bytes) {
                            return Err(self.failure(&format!("Invalid Kitty graphics: {error}")));
                        }
                        graphics_replies = kitty.take_replies();
                    }
                    for reply in graphics_replies {
                        self.send(&reply)?;
                    }
                    let (rows, columns) = self.screen().size();
                    let cursor = self.screen().cursor_position();
                    for reply in self.queries.responses(&bytes, rows.get(), columns.get(), cursor) {
                        self.send(&reply)?;
                    }
                },
                Err(mpsc::RecvTimeoutError::Timeout) => {},
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(())
    }

    pub fn wait(
        &mut self,
        description: &str,
        predicate: impl Fn(&vt100::Screen) -> bool,
    ) -> Result<()> {
        self.wait_for(WAIT, description, predicate)
    }

    pub fn wait_for(
        &mut self,
        duration: Duration,
        description: &str,
        predicate: impl Fn(&vt100::Screen) -> bool,
    ) -> Result<()> {
        self.wait_state_for(duration, description, |terminal| predicate(terminal.screen()))
    }

    pub fn wait_state(
        &mut self,
        description: &str,
        predicate: impl Fn(&Self) -> bool,
    ) -> Result<()> {
        self.wait_state_for(WAIT, description, predicate)
    }

    pub fn wait_state_for(
        &mut self,
        duration: Duration,
        description: &str,
        predicate: impl Fn(&Self) -> bool,
    ) -> Result<()> {
        let until = (Instant::now() + duration).min(self.deadline);
        while Instant::now() < until {
            self.pump(Duration::from_millis(30))?;
            if predicate(self) {
                return Ok(());
            }
            if self.child.try_wait()?.is_some() {
                break;
            }
        }
        Err(self.failure(&format!("Timed out: {description}")))
    }

    pub fn wait_text(&mut self, text: &str) -> Result<()> {
        self.wait(&format!("waiting for {text}"), |screen| screen.contents().contains(text))
    }

    pub fn wait_text_for(&mut self, duration: Duration, text: &str) -> Result<()> {
        self.wait_for(duration, &format!("waiting for {text}"), |screen| {
            screen.contents().contains(text)
        })
    }

    pub fn require(&mut self, condition: bool, message: &str) -> Result<()> {
        if condition {
            Ok(())
        } else {
            Err(self.failure(message))
        }
    }

    pub fn assert_masked(&mut self) -> Result<()> {
        let leaked = self.redactor.leaked(&self.transcript, &self.text());
        self.require(!leaked, "A registered credential appeared in terminal output")
    }

    pub fn locate_last(&self, label: &str) -> Option<(u16, u16)> {
        self.locate_last_matching(label, |_| true)
    }

    fn locate_last_matching(
        &self,
        label: &str,
        include: impl Fn(&str) -> bool,
    ) -> Option<(u16, u16)> {
        let (rows, columns) = self.screen().size();
        let mut found = None;
        for row in 0..rows.get() {
            let mut line = String::new();
            let mut offsets = Vec::new();
            for column in 0..columns.get() {
                if let Some(cell) = self.screen().cell(row, column) {
                    let value = cell.contents();
                    if !value.is_empty() {
                        offsets.push((line.len(), column));
                        line.push_str(value);
                    }
                }
            }
            if !include(&line) {
                continue;
            }
            if let Some(index) = line.find(label) &&
                let Some((_, column)) = offsets.iter().find(|(offset, _)| *offset == index)
            {
                found = Some((*column, row));
            }
        }
        found
    }

    pub fn click_at(&mut self, column: u16, row: u16) -> Result<()> {
        self.send(
            format!("\x1b[<0;{};{}M\x1b[<0;{};{}m", column + 1, row + 1, column + 1, row + 1)
                .as_bytes(),
        )?;
        self.pump(Duration::from_millis(100))
    }

    pub fn click(&mut self, label: &str) -> Result<()> {
        // Prefer a complete control label to explanatory text or a browser-sign-in link.
        let exact = self.locate_last_matching(label, |line| {
            line.trim_matches(|character: char| {
                character.is_whitespace() || matches!(character, '│' | '┃' | '║')
            }) == label
        });
        let Some((column, row)) = exact.or_else(|| self.locate_last(label)) else {
            return Err(self.failure(&format!("Control is not visible: {label}")));
        };
        self.click_at(column, row)
    }

    pub fn focus_field(&mut self, label: &str) -> Result<()> {
        let Some((column, row)) = self.locate_last_matching(label, |line| {
            line.contains('╭') || line.contains('┌') || line.contains('┏') || line.trim() == label
        }) else {
            return Err(self.failure(&format!("Field is not visible: {label}")));
        };
        self.click_at(column + 2, row + 1)
    }

    pub fn set_input(&mut self, label: &str, value: &str) -> Result<()> {
        self.focus_field(label)?;
        self.send(b"\x01\x0b")?; // Native Input: Home, then kill-to-end.
        self.paste(value)
    }

    pub fn resize(&mut self, columns: u16, rows: u16) -> Result<()> {
        self.master.resize(PtySize {
            rows,
            cols: columns,
            pixel_width: if self.unknown_pixel_size {
                0
            } else {
                columns * 8
            },
            pixel_height: if self.unknown_pixel_size {
                0
            } else {
                rows * 16
            },
        })?;
        self.parser.screen_mut().set_size(
            NonZeroU16::new(rows).context("Positive rows required")?,
            NonZeroU16::new(columns).context("Positive columns required")?,
        );
        if let Some(kitty) = &mut self.kitty {
            kitty.resize(rows, columns);
        }
        self.pump(Duration::from_millis(150))
    }

    pub fn quit_cleanly(&mut self) -> Result<()> {
        self.send(b"\x11")?;
        self.wait_clean_exit()
    }

    /// Finish a quit already requested by a scenario, retaining exit/terminal/secret checks.
    pub fn wait_clean_exit(&mut self) -> Result<()> {
        let until = (Instant::now() + WAIT).min(self.deadline);
        let status = loop {
            self.pump(Duration::from_millis(30))?;
            if let Some(status) = self.child.try_wait()? {
                break status;
            }
            if Instant::now() >= until {
                return Err(self.failure("Ctrl+Q did not exit before its deadline"));
            }
        };
        self.pump(Duration::from_millis(100))?;
        self.require(status.success(), "ode exited unsuccessfully")?;
        self.assert_masked()?;
        let enter = self
            .transcript
            .windows(b"\x1b[?1049h".len())
            .rposition(|part| part == b"\x1b[?1049h");
        let leave = self
            .transcript
            .windows(b"\x1b[?1049l".len())
            .rposition(|part| part == b"\x1b[?1049l");
        self.require(
            matches!((enter, leave), (Some(enter), Some(leave)) if leave > enter),
            "ode did not restore the alternate screen",
        )?;
        #[cfg(unix)]
        {
            let restored = format!(
                "{:?}",
                self.master.get_termios().context("Missing final termios snapshot")?
            );
            self.require(
                restored == self.original_termios,
                "ode did not restore terminal termios",
            )?;
        }
        self.finished = true;
        Ok(())
    }

    fn failure(&mut self, message: &str) -> anyhow::Error {
        let message = self.redactor.sanitize(message.as_bytes());
        let artifact = self.save_artifacts().ok();
        anyhow!(
            "{message}; sanitized artifacts: {}",
            artifact
                .as_ref()
                .map_or_else(|| "unavailable".into(), |path| path.display().to_string())
        )
    }

    fn save_artifacts(&mut self) -> Result<PathBuf> {
        if let Some(path) = &self.artifact {
            return Ok(path.clone());
        }
        let base = std::env::var_os("ODE_TEST_ARTIFACTS")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/terminal-artifacts")
            });
        let name: String = self
            .name
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || character == '-' {
                    character
                } else {
                    '_'
                }
            })
            .collect();
        let unique = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = base.join(format!("{name}-{}-{unique}", std::process::id()));
        fs::create_dir_all(&path)?;
        fs::write(path.join("screen.txt"), self.redactor.sanitize(self.text().as_bytes()))?;
        fs::write(path.join("transcript.txt"), self.redactor.sanitize(&self.transcript))?;
        self.artifact = Some(path.clone());
        Ok(path)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.save_artifacts();
        }
        if self.child.try_wait().ok().flatten().is_none() {
            #[cfg(unix)]
            if let Some(pid) = self.child.process_id() {
                // portable-pty establishes an owned session; also reap probe-launched children.
                unsafe {
                    libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
                }
            }
            let _ = self.child.kill();
            let until = Instant::now() + Duration::from_secs(2);
            while Instant::now() < until && self.child.try_wait().ok().flatten().is_none() {
                thread::sleep(Duration::from_millis(10));
            }
        }
        self.writer.take();
        if self.reader.as_ref().is_some_and(|reader| reader.is_finished()) &&
            let Some(reader) = self.reader.take()
        {
            let _ = reader.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_link_queries_require_an_exact_complete_osc8_destination() {
        let expected = "https://example.invalid/actual";
        for output in [
            b"\x1b]8;;https://example.invalid/actual\x07label\x1b]8;;\x07".as_slice(),
            b"\x1b]8;id=17;https://example.invalid/actual\x1b\\label\x1b]8;;\x1b\\",
        ] {
            assert!(Terminal::osc8_in_output(output, expected));
            assert!(!Terminal::osc8_in_output(output, "https://example.invalid"));
            assert!(!Terminal::osc8_in_output(output, "label"));
            assert!(!Terminal::osc8_in_output(output, ""));
            let after = output.iter().position(|byte| *byte == b'l').unwrap();
            assert!(!Terminal::osc8_in_output(&output[after..], expected));
        }
        for incomplete in [
            b"\x1b]8;;https://example.invalid/actual".as_slice(),
            b"\x1b]8;;https://example.invalid/actual\x1b",
            b"\x1b]8;id=17\x1b\\https://example.invalid/actual\x07",
        ] {
            assert!(!Terminal::osc8_in_output(incomplete, expected));
        }
    }

    #[test]
    fn split_and_ansi_interrupted_credentials_are_redacted_before_artifacts_or_errors() {
        let secret = "synthetic-password-canary";
        let mut redactor = Redactor::default();
        redactor.register(secret);
        let mut output = Vec::new();
        for chunk in [
            b"prefix synthetic-pass".as_slice(),
            b"\x1b[31mword-",
            b"canary\x1b[0m suffix",
        ] {
            output.extend_from_slice(chunk);
        }
        let diagnostic = redactor.sanitize(&output);
        assert_eq!(diagnostic, "prefix [REDACTED] suffix");
        let error = anyhow!("{}", redactor.sanitize(format!("error: {secret}").as_bytes()));
        assert!(!format!("{error:?}").contains(secret));
        assert!(redactor.leaked(&output, ""));
    }

    #[test]
    fn terminal_queries_split_between_reads_are_answered_only_once() {
        let mut queries = Queries::default();
        assert!(queries.responses(b"\x1b[", 24, 80, (0, 0)).is_empty());
        assert_eq!(queries.responses(b"6n", 24, 80, (0, 0)), vec![b"\x1b[1;1R".to_vec()]);
        assert!(queries.responses(b"text", 24, 80, (0, 0)).is_empty());
    }

    #[test]
    fn remote_hyperlink_capability_requires_an_enabled_complete_version_query() {
        assert!(Queries::default().responses(b"\x1b[>0q", 24, 80, (0, 0)).is_empty());
        let mut queries = Queries { hyperlinks: true, ..Default::default() };
        assert!(queries.responses(b"\x1b[>0", 24, 80, (0, 0)).is_empty());
        assert_eq!(queries.responses(b"q", 24, 80, (0, 0)), vec![
            b"\x1bP>|ghostty 1.1.3\x1b\\".to_vec()
        ]);
        assert!(queries.responses(b"text", 24, 80, (0, 0)).is_empty());
    }

    #[test]
    fn unknown_pixel_geometry_answers_cell_queries_without_fabricating_pixel_resolution() {
        let mut queries = Queries { unknown_pixel_size: true, ..Default::default() };
        assert_eq!(queries.responses(b"\x1b[14t\x1b[18t\x1b[6n", 24, 80, (0, 0)), vec![
            b"\x1b[8;24;80t".to_vec(),
            b"\x1b[1;1R".to_vec()
        ]);
        let mut known = Queries::default();
        assert_eq!(known.responses(b"\x1b[14t", 24, 80, (0, 0)), vec![b"\x1b[4;384;640t".to_vec()]);
    }

    #[test]
    fn graphics_and_clipboard_payloads_are_omitted_from_failure_artifacts() {
        let output = b"before\x1b_Ga=t,f=100,i=9;synthetic-image-payload\x1b\\between\x1b]52;c;c3ludGhldGljLWNsaXBib2FyZA==\x07after";
        assert_eq!(Redactor::default().sanitize(output), "beforebetweenafter");
    }

    #[test]
    fn capture_omits_graphics_at_every_chunk_boundary_but_preserves_text_and_clipboard() {
        let stream = b"before\x1b[31mred\x1b[0m\x1b_Ga=t,i=9;image-payload\x1b\\after\x1b]52;c;c3ludGhldGlj\x1b\\";
        let expected = b"before\x1b[31mred\x1b[0mafter\x1b]52;c;c3ludGhldGlj\x1b\\";
        for split in 0..=stream.len() {
            let mut capture = Capture::default();
            let mut transcript = Vec::new();
            capture.append(&stream[..split], &mut transcript);
            capture.append(&stream[split..], &mut transcript);
            assert_eq!(transcript, expected);
        }
    }

    #[test]
    fn large_chunked_graphics_do_not_consume_retained_transcript_space() {
        let mut capture = Capture::default();
        let mut transcript = Vec::new();
        capture.append(b"before\x1b_Ga=t,i=9;", &mut transcript);
        let payload = [b'A'; 8192];
        for _ in 0..1024 {
            capture.append(&payload, &mut transcript);
            assert_eq!(transcript, b"before");
        }
        capture.append(b"\x1b\\after", &mut transcript);
        assert_eq!(transcript, b"beforeafter");
    }
}

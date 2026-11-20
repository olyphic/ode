//! Reusable, isolated terminal tests for a prebuilt ode. Rendering is parsed by vt100,
//! never by a custom terminal emulator. All artifacts are sanitized before writing.
use std::fs;
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize};
use tempfile::TempDir;
use zeroize::Zeroizing;

pub mod matrix;

const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
const WAIT: Duration = Duration::from_secs(8);

/// No real account metadata, keychain or profile is used by a fixture.
pub struct Fixture {
    directory: TempDir,
    config: PathBuf,
}

impl Fixture {
    pub fn new() -> Result<Self> {
        let directory = tempfile::Builder::new().prefix("ode-rust-terminal-").tempdir()?;
        let config = directory.path().join("config/ode/config.toml");
        fs::create_dir_all(config.parent().context("Missing fixture config parent")?)?;
        fs::create_dir_all(directory.path().join("home"))?;
        let mut source = "[settings.security]\nprovider = \"passphrase\"\n\n[dirs]\n".to_owned();
        for name in ["data", "cache", "logs", "downloads"] {
            source.push_str(&format!(
                "{name} = {}\n",
                serde_json::to_string(&directory.path().join(name).to_string_lossy())?
            ));
        }
        fs::write(&config, source)?;
        Ok(Self { directory, config })
    }

    pub fn root(&self) -> &Path {
        self.directory.path()
    }
    pub fn config(&self) -> &Path {
        &self.config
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
        let requests: &[(&[u8], Vec<u8>)] = &[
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
        let mut found = Vec::new();
        for (request, reply) in requests {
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
    redactor: Redactor,
    queries: Queries,
    name: String,
    deadline: Instant,
    artifact: Option<PathBuf>,
    finished: bool,
    #[cfg(unix)]
    original_termios: String,
}

impl Terminal {
    pub fn spawn(
        fixture: &Fixture,
        name: &str,
        arguments: &[&str],
        columns: u16,
        rows: u16,
    ) -> Result<Self> {
        let binary = std::env::var_os("ODE_TEST_BINARY")
            .map(PathBuf::from)
            .context("Set ODE_TEST_BINARY to the absolute path of a prebuilt ode binary")?;
        if !binary.is_absolute() || !binary.is_file() {
            bail!("ODE_TEST_BINARY must name an existing absolute file");
        }
        let rows_nonzero = NonZeroU16::new(rows).context("PTY rows must be positive")?;
        let columns_nonzero = NonZeroU16::new(columns).context("PTY columns must be positive")?;
        let pair = portable_pty::native_pty_system().openpty(PtySize {
            rows,
            cols: columns,
            pixel_width: columns * 8,
            pixel_height: rows * 16,
        })?;
        #[cfg(unix)]
        let original_termios =
            format!("{:?}", pair.master.get_termios().context("PTY has no termios snapshot")?);
        let mut command = CommandBuilder::new(&binary);
        command.args(arguments);
        command.arg("-C");
        command.arg(fixture.root().join("config"));
        command.cwd(fixture.root());
        command.env_clear();
        for name in ["PATH", "SystemRoot", "WINDIR", "TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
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
        ] {
            command.env(name, value);
        }
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.env("LANG", "C.UTF-8");
        command.env("OPENTUI_IMAGE_PROTOCOL", "blocks");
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
            redactor: Redactor::default(),
            queries: Queries::default(),
            name: name.into(),
            deadline: Instant::now() + Duration::from_secs(45),
            artifact: None,
            finished: false,
            #[cfg(unix)]
            original_termios,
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

    pub fn process_exited(&mut self) -> Result<bool> {
        Ok(self.child.try_wait()?.is_some())
    }
    pub fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }
    pub fn text(&self) -> String {
        self.screen().contents()
    }

    pub fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.writer.as_mut().context("PTY input is closed")?.write_all(bytes)?;
        self.writer.as_mut().context("PTY input is closed")?.flush()?;
        Ok(())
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
                    if self.transcript.len() + bytes.len() > OUTPUT_LIMIT {
                        return Err(
                            self.failure("Terminal output exceeded the bounded transcript limit")
                        );
                    }
                    self.transcript.extend_from_slice(&bytes);
                    self.parser.process(&bytes);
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
        let until = (Instant::now() + duration).min(self.deadline);
        while Instant::now() < until {
            self.pump(Duration::from_millis(30))?;
            if predicate(self.screen()) {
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
            pixel_width: columns * 8,
            pixel_height: rows * 16,
        })?;
        self.parser.screen_mut().set_size(
            NonZeroU16::new(rows).context("Positive rows required")?,
            NonZeroU16::new(columns).context("Positive columns required")?,
        );
        self.pump(Duration::from_millis(150))
    }

    pub fn quit_cleanly(&mut self) -> Result<()> {
        self.send(b"\x11")?;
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
}

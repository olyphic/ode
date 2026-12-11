//! Bounded source-archive inspection shared by vendored dependency verifiers.
//! Archives are treated as data; no contents are built or executed.
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};

pub const MAX_TREE: u64 = 128 * 1024 * 1024;
pub const MAX_FILE: u64 = 8 * 1024 * 1024;
pub const MAX_FILES: usize = 4096;
pub type Files = BTreeMap<PathBuf, Vec<u8>>;

pub fn relative(path: &Path) -> Result<()> {
    ensure!(
        !path.as_os_str().is_empty() &&
            path.components().all(|part| matches!(part, Component::Normal(_))) &&
            !path.as_os_str().to_string_lossy().contains('\\'),
        "Unsafe relative path"
    );
    Ok(())
}

pub fn read_bounded(path: &Path) -> Result<Vec<u8>> {
    ensure!(std::fs::symlink_metadata(path)?.file_type().is_file(), "Expected regular file");
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_FILE, "File exceeds bound");
    Ok(bytes)
}

pub fn archive_files(bytes: &[u8], prefix: &str) -> Result<Files> {
    let gzip = flate2::read::GzDecoder::new(bytes);
    read_tar(gzip, Some(prefix))
}

pub fn tar_files(bytes: &[u8]) -> Result<Files> {
    read_tar(Cursor::new(bytes), None)
}

fn read_tar(reader: impl Read, prefix: Option<&str>) -> Result<Files> {
    let mut archive = tar::Archive::new(reader.take(MAX_TREE + 1));
    let mut files = BTreeMap::new();
    let mut total = 0u64;
    for (index, entry) in archive.entries()?.enumerate() {
        ensure!(index < MAX_FILES, "Too many archive entries");
        let mut entry = entry?;
        let full = entry.path()?.into_owned();
        relative(&full)?;
        let path = match prefix {
            Some(prefix) => full.strip_prefix(prefix).context("Unexpected crate archive root")?,
            None => full.as_path(),
        };
        if entry.header().entry_type().is_dir() {
            continue;
        }
        ensure!(entry.header().entry_type().is_file(), "Unsupported crate archive entry");
        relative(path)?;
        ensure!(entry.size() <= MAX_FILE, "Archive member exceeds bound");
        total = total.checked_add(entry.size()).context("Archive size overflow")?;
        ensure!(total <= MAX_TREE, "Expanded archive exceeds bound");
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        ensure!(files.insert(path.to_path_buf(), data).is_none(), "Duplicate archive member");
    }
    ensure!(!files.is_empty(), "Empty crate archive");
    Ok(files)
}

pub fn tree(root: &Path, exclusions: &BTreeMap<PathBuf, String>) -> Result<Files> {
    fn visit(
        root: &Path,
        path: &Path,
        files: &mut Files,
        total: &mut u64,
        entries: &mut usize,
        depth: usize,
    ) -> Result<()> {
        ensure!(depth <= 64, "Vendored tree exceeds depth bound");
        for entry in std::fs::read_dir(path)? {
            *entries += 1;
            ensure!(*entries <= MAX_FILES, "Too many vendored entries");
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                visit(root, &entry.path(), files, total, entries, depth + 1)?;
            } else {
                ensure!(kind.is_file(), "Unsupported vendored tree entry");
                let path = entry.path();
                let data = read_bounded(&path)?;
                *total += data.len() as u64;
                ensure!(
                    files.len() < MAX_FILES && *total <= MAX_TREE,
                    "Vendored tree exceeds bound"
                );
                files.insert(path.strip_prefix(root)?.to_path_buf(), data);
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    ensure!(
        std::fs::symlink_metadata(root)?.file_type().is_dir(),
        "Expected regular source directory"
    );
    visit(root, root, &mut files, &mut 0, &mut 0, 0)?;
    for path in exclusions.keys() {
        files.remove(path);
    }
    Ok(files)
}

pub fn apply_patch(root: &Path, patch: &Path, check: bool) -> Result<()> {
    // `git apply` is a builtin and never executes archive code. Empty environment/config and
    // a fresh non-repository directory avoid user Git settings and repository discovery.
    let config = tempfile::NamedTempFile::new()?;
    let mut command = git_command(root, config.path());
    command.args(["apply", "--whitespace=nowarn"]);
    if check {
        command.arg("--check");
    }
    command.arg(patch);
    let _ = git_output(&mut command, 1024)?;
    Ok(())
}

/// Build commands only from fixed Git builtins and separate path arguments. Do not
/// use this helper for external subcommands, hooks, filters, or downloaded scripts.
pub fn git_command(root: &Path, config: &Path) -> Command {
    // Git ignores relative ceiling paths. Candidate directories commonly use
    // `target/...`; without an absolute ceiling, apply discovers the enclosing
    // Ode repository and can silently skip patches outside its current prefix.
    let directory = root
        .canonicalize()
        .unwrap_or_else(|_| std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf()));
    let mut command = Command::new("git");
    command.env_clear();
    for key in ["PATH", "SystemRoot", "WINDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", config)
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_CEILING_DIRECTORIES", directory.parent().unwrap_or(&directory))
        .current_dir(&directory)
        .args([
            "--no-pager",
            "--no-replace-objects",
            "-c",
            "core.autocrlf=false",
            "-c",
        ])
        .arg(format!("core.attributesFile={}", config.display()))
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// Bounded capture for Git builtins. Raw diagnostics are discarded. Git archive
/// stdout is data and never displayed or executed.
pub fn git_output(command: &mut Command, limit: usize) -> Result<Vec<u8>> {
    ensure!(limit > 0 && limit <= 32 * 1024 * 1024, "Invalid Git output bound");
    let mut child = command
        .stdout(Stdio::piped())
        .spawn()
        .context("Could not launch Git builtin")?;
    let stdout = child.stdout.take().context("Missing Git output")?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(limit as u64 + 1).read_to_end(&mut bytes).map(|_| bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    let result = (|| -> Result<bool> {
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status.success());
            }
            ensure!(Instant::now() < deadline, "Git builtin exceeded deadline");
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    let _ = child.kill();
    let _ = child.wait();
    let bytes = reader
        .join()
        .map_err(|_| anyhow::anyhow!("Git output reader panicked"))??;
    ensure!(bytes.len() <= limit, "Git output exceeds bound");
    ensure!(result?, "Git builtin failed");
    Ok(bytes)
}

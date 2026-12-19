//! Verified, separately prepared audio process and its matching relink sources.
//!
//! Playback uses the private verified helper. The offline CLI export deliberately
//! references matching source bytes so optimized installed binaries retain them.

use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

pub(crate) const BINARY: &[u8] = include_bytes!(env!("ODE_AUDIO_BINARY"));
pub(crate) const RELINK_SOURCE: &[u8] = include_bytes!(env!("ODE_AUDIO_SOURCE"));
pub(crate) const SHA256: &str = env!("ODE_AUDIO_SHA256");
const SOURCE_SHA256: &str = env!("ODE_AUDIO_SOURCE_SHA256");

struct PendingExport {
    file: Option<std::fs::File>,
    path: PathBuf,
    committed: bool,
}
impl Drop for PendingExport {
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.committed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Export public matching build inputs; never reads account configuration or launches a helper.
pub(crate) fn export_relink_source(path: &Path) -> std::io::Result<()> {
    if format!("{:x}", Sha256::digest(RELINK_SOURCE)) != SOURCE_SHA256 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "embedded audio source checksum mismatch",
        ));
    }
    write_source(path, |file| file.write_all(RELINK_SOURCE))
}

fn write_source(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    let mut pending = PendingExport {
        file: Some(file),
        path: path.to_owned(),
        committed: false,
    };
    let file = pending.file.as_mut().expect("new export file");
    write(file)?;
    file.flush()?;
    pending.committed = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_export_matches_verified_archive_and_never_overwrites_existing_paths() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("matching-audio-source.tar.gz");
        export_relink_source(&path).unwrap();
        assert_eq!(format!("{:x}", Sha256::digest(std::fs::read(&path).unwrap())), SOURCE_SHA256);
        assert_eq!(&std::fs::read(&path).unwrap()[..2], &[0x1f, 0x8b]);
        std::fs::write(&path, b"existing user file").unwrap();
        assert_eq!(
            export_relink_source(&path).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"existing user file");
        assert!(export_relink_source(directory.path()).is_err());
    }

    #[test]
    fn source_export_removes_a_partial_file_when_writing_fails() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("failed.tar.gz");
        assert!(
            write_source(&path, |file| {
                file.write_all(b"partial source")?;
                Err(std::io::Error::other("injected write failure"))
            })
            .is_err()
        );
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn source_export_does_not_follow_an_existing_symbolic_link() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("user-file");
        std::fs::write(&target, b"retained").unwrap();
        let link = directory.path().join("source.tar.gz");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(
            export_relink_source(&link).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(target).unwrap(), b"retained");
    }

    #[test]
    fn app_can_start_its_prepared_native_helper_without_an_audio_device() {
        assert_eq!(format!("{:x}", Sha256::digest(BINARY)), SHA256);
        assert_eq!(&RELINK_SOURCE[..2], &[0x1f, 0x8b]);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(if cfg!(windows) {
            "ode-audio.exe"
        } else {
            "ode-audio"
        });
        std::fs::write(&path, BINARY).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut command = std::process::Command::new(path);
        command
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let cleanup = std::time::Instant::now() + std::time::Duration::from_secs(2);
                while child.try_wait().unwrap().is_none() && std::time::Instant::now() < cleanup {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                panic!(
                    "Prepared audio helper did not report its version within two seconds; pid {}",
                    child.id()
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let version = String::from_utf8(output.stdout).unwrap();
        assert!(version.starts_with("ode-audio "));
        assert!(version.contains("protocol 1"));
    }
}

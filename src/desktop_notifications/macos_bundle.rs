//! Build-time signed helper resources and atomic, exact-byte runtime materialization.
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
const EXECUTABLE: &[u8] = include_bytes!(concat!(
    env!("OUT_DIR"),
    "/OdeNotifications.app/Contents/MacOS/ode-notifications"
));
const INFO: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/OdeNotifications.app/Contents/Info.plist"));
const SIGNATURE: &[u8] = include_bytes!(concat!(
    env!("OUT_DIR"),
    "/OdeNotifications.app/Contents/_CodeSignature/CodeResources"
));
const FILES: &[(&str, &[u8], u32)] = &[
    ("Contents/Info.plist", INFO, 0o600),
    ("Contents/MacOS/ode-notifications", EXECUTABLE, 0o700),
    ("Contents/_CodeSignature/CodeResources", SIGNATURE, 0o600),
];
fn inspect_directory(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| "Could not inspect macOS notification helper directory.".to_owned())?;
    if !metadata.is_dir() ||
        metadata.file_type().is_symlink() ||
        metadata.uid() != unsafe { libc::geteuid() } ||
        metadata.mode() & 0o022 != 0
    {
        return Err("Unsafe macOS notification helper directory; refusing to execute it.".into());
    }
    Ok(())
}

fn make_directory(path: &Path) -> Result<(), String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|_| "Could not create macOS notification helper directory.".to_owned())?;
    inspect_directory(path)
}

fn validate_bundle(version: &Path) -> Result<PathBuf, String> {
    inspect_directory(version)?;
    let bundle = version.join("OdeNotifications.app");
    for directory in ["", "Contents", "Contents/MacOS", "Contents/_CodeSignature"] {
        inspect_directory(&bundle.join(directory))?;
    }
    for &(relative, expected, mode) in FILES {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(bundle.join(relative))
            .map_err(|_| {
                "Could not open embedded macOS notification helper resources.".to_owned()
            })?;
        let metadata = file
            .metadata()
            .map_err(|_| "Could not inspect macOS notification helper resources.".to_owned())?;
        if !metadata.is_file() ||
            metadata.uid() != unsafe { libc::geteuid() } ||
            metadata.len() != expected.len() as u64 ||
            metadata.mode() & 0o022 != 0 ||
            (mode & 0o100 != 0 && metadata.mode() & 0o100 == 0)
        {
            return Err("macOS notification helper resource ownership or size changed.".into());
        }
        let mut bytes = Vec::with_capacity(expected.len());
        file.take(expected.len() as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Could not validate macOS notification helper bytes.".to_owned())?;
        if bytes != expected {
            return Err(
                "macOS notification helper resources changed; refusing to execute them.".into()
            );
        }
    }
    Ok(bundle.join("Contents/MacOS/ode-notifications"))
}

/// Install exact signed resources atomically. No compiler, downloader or signer
/// is invoked at runtime. A changed existing installation is never executed.
fn materialize(root: &Path) -> Result<PathBuf, String> {
    make_directory(root)?;
    let mut hash = Sha256::new();
    for &(name, bytes, _) in FILES {
        hash.update(name.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    let version = root.join(format!("{:x}", hash.finalize()));
    match fs::symlink_metadata(&version) {
        Ok(_) => return validate_bundle(&version),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
        Err(_) => return Err("Could not inspect macOS notification helper installation.".into()),
    }
    let staged = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(root)
        .map_err(|_| "Could not stage macOS notification helper.".to_owned())?;
    let bundle = staged.path().join("OdeNotifications.app");
    for &(relative, bytes, mode) in FILES {
        let path = bundle.join(relative);
        make_directory(path.parent().ok_or("Invalid notification helper resource path.")?)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|_| "Could not create macOS notification helper resources.".to_owned())?;
        file.write_all(bytes)
            .map_err(|_| "Could not write macOS notification helper resources.".to_owned())?;
        file.set_permissions(fs::Permissions::from_mode(mode))
            .map_err(|_| "Could not set macOS notification helper permissions.".to_owned())?;
    }
    validate_bundle(staged.path())?;
    if let Err(error) = fs::rename(staged.path(), &version) {
        // Another Ode process may have atomically installed the identical bundle.
        if fs::symlink_metadata(&version).is_err() {
            return Err(format!("Could not publish macOS notification helper: {error}"));
        }
    }
    validate_bundle(&version)
}

#[cfg(test)]
pub(super) fn test_install(root: &Path) -> Result<PathBuf, String> {
    materialize(root)
}

pub(super) async fn install() -> Result<PathBuf, String> {
    let root = dirs::cache_dir()
        .ok_or("Could not locate macOS notification helper cache.")?
        .join("ode/notifications");
    tokio::task::spawn_blocking(move || materialize(&root))
        .await
        .map_err(|_| "macOS notification helper installation stopped.".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_bundle_is_reusable_and_rejects_changes_and_symlinks() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("private");
        let executable = materialize(&root).unwrap();
        assert_eq!(materialize(&root).unwrap(), executable);
        fs::write(&executable, b"changed").unwrap();
        assert!(materialize(&root).is_err());
        let other = temporary.path().join("other");
        std::os::unix::fs::symlink(&root, &other).unwrap();
        assert!(materialize(&other).is_err());
    }
}

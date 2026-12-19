//! Owned plaintext decoder inputs. Only abandoned, strictly identified workspaces are reclaimed.
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::Arc;

use matrix_sdk::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const FORMAT: &str = "ode-media-temp-v1";
const OWNER: &str = "owner.json";
const LEASE: &str = ".lease";
const CLEANUP_LOCK: &str = ".cleanup.lock";
const MAX_CANDIDATES: usize = 64;
const MAX_REMOVALS: usize = 8;
const MAX_ENTRIES: usize = 4;
const MAX_MARKER_BYTES: u64 = 1024;
const SUFFIXES: &[&str] = &[
    ".mp4",
    ".mov",
    ".m4v",
    ".webm",
    ".mkv",
    ".avi",
    ".ogv",
    ".mpeg",
    ".video",
    ".ogg",
    ".opus",
    ".wav",
    ".mp3",
    ".audio",
    ".audio-helper",
    ".audio-helper.exe",
];

fn failure() -> String {
    "Could not prepare a private media workspace. Check temporary storage and try again.".into()
}

/// No raw account identity or original attachment name is included in a temporary pathname.
#[derive(Clone)]
pub(in crate::backend) struct Scope {
    root: PathBuf,
    account: String,
    // Unit helpers retain their isolated root for every outstanding decoder/file lease.
    #[cfg(test)]
    _test_root: Option<Arc<tempfile::TempDir>>,
}
impl Scope {
    pub(in crate::backend) fn for_client(client: &Client) -> Result<Self, String> {
        let user = client.user_id().ok_or_else(failure)?;
        Ok(Self::new(default_root(), user.as_str(), client.homeserver().as_str()))
    }

    fn new(root: PathBuf, user: &str, server: &str) -> Self {
        let binding = serde_json::to_vec(&(FORMAT, user, server)).expect("strings serialize");
        let digest = Sha256::digest(binding);
        Self {
            root,
            account: format!("{digest:x}"),
            #[cfg(test)]
            _test_root: None,
        }
    }

    #[cfg(test)]
    pub(in crate::backend) fn isolated() -> Result<Self, String> {
        let root = Arc::new(tempfile::tempdir().map_err(|_| failure())?);
        let mut scope = Self::new(root.path().join("media"), "test", "test.invalid");
        scope._test_root = Some(root);
        Ok(scope)
    }

    fn account_directory(&self) -> PathBuf {
        self.root.join(&self.account)
    }

    fn account_lock(&self) -> Result<File, String> {
        private_directory(&self.root)?;
        private_directory(&self.account_directory())?;
        let lock = private_file(&self.account_directory().join(CLEANUP_LOCK), false)?;
        lock.try_lock().map_err(|_| failure())?;
        Ok(lock)
    }

    pub(in crate::backend) fn prepare(&self) -> Result<Workspace, String> {
        // Media preparation already runs off the UI thread. Brief contention between parallel
        // downloads should not fail playback; an unrelated stuck owner still has a fixed bound.
        let until = std::time::Instant::now() + std::time::Duration::from_millis(250);
        let _cleanup = loop {
            match self.account_lock() {
                Ok(lock) => break lock,
                Err(error) if std::time::Instant::now() >= until => return Err(error),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        };
        self.prune_locked();
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| failure())?;
        let name = format!("run-{}", hex(&random));
        let path = self.account_directory().join(&name);
        create_new_private_directory(&path)?;
        let result = (|| {
            let lease = private_file(&path.join(LEASE), true)?;
            lease.try_lock_shared().map_err(|_| failure())?;
            let owner = Owner {
                format: FORMAT.into(),
                account: self.account.clone(),
                workspace: name,
                process: std::process::id(),
            };
            let mut marker = private_file(&path.join(OWNER), true)?;
            marker
                .write_all(&serde_json::to_vec(&owner).map_err(|_| failure())?)
                .and_then(|_| marker.flush())
                .map_err(|_| failure())?;
            // Keep the scope (and an isolated test root) alive for the final player Arc.
            Ok(Workspace {
                scope: self.clone(),
                path: path.clone(),
                lease: Some(lease),
            })
        })();
        if result.is_err() {
            // No decoder payload exists before ownership is established. Never recursively sweep.
            let _ = fs::remove_file(path.join(OWNER));
            let _ = fs::remove_file(path.join(LEASE));
            let _ = fs::remove_dir(&path);
        }
        result
    }

    fn prune_locked(&self) {
        let Ok(entries) = fs::read_dir(self.account_directory()) else {
            return;
        };
        let mut removed = 0;
        for entry in entries.take(MAX_CANDIDATES).flatten() {
            if removed == MAX_REMOVALS {
                break;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if valid_workspace_name(&name) && self.remove_abandoned(&entry.path(), &name) {
                removed += 1;
            }
        }
    }

    fn remove_abandoned(&self, path: &Path, name: &str) -> bool {
        if !valid_directory(path) {
            return false;
        }
        let Ok(mut marker) = existing_private_file(&path.join(OWNER)) else {
            return false;
        };
        let mut bytes = Vec::new();
        if Read::by_ref(&mut marker)
            .take(MAX_MARKER_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err() ||
            bytes.len() as u64 > MAX_MARKER_BYTES
        {
            return false;
        }
        let Ok(owner) = serde_json::from_slice::<Owner>(&bytes) else {
            return false;
        };
        if owner.format != FORMAT || owner.account != self.account || owner.workspace != name {
            return false;
        }
        drop(marker);
        let Ok(lease) = existing_private_file(&path.join(LEASE)) else {
            return false;
        };
        if lease.try_lock().is_err() {
            return false;
        }
        let Ok(entries) = fs::read_dir(path) else {
            return false;
        };
        let mut payloads = Vec::new();
        let mut count = 0;
        for entry in entries {
            let Ok(entry) = entry else { return false };
            count += 1;
            if count > MAX_ENTRIES {
                return false;
            }
            let Some(entry_name) = entry.file_name().to_str().map(str::to_owned) else {
                return false;
            };
            if !valid_regular_file(&entry.path()) {
                return false;
            }
            if entry_name == OWNER || entry_name == LEASE {
                continue;
            }
            if !valid_payload_name(&entry_name) {
                return false;
            }
            payloads.push(entry.path());
        }
        // The account cleanup lock serializes reclaimers. Hold the workspace lease while plaintext
        // is removed; close its handle before unlinking it so this also works on Windows.
        if payloads.iter().any(|file| fs::remove_file(file).is_err()) {
            return false;
        }
        drop(lease);
        fs::remove_file(path.join(OWNER)).is_ok() &&
            fs::remove_file(path.join(LEASE)).is_ok() &&
            fs::remove_dir(path).is_ok()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    format: String,
    account: String,
    workspace: String,
    // Diagnostic metadata only. A PID is never used as proof that an owner is dead.
    process: u32,
}

/// The file is dropped before this guard, and the guard remains live for every player Arc.
pub(in crate::backend) struct Workspace {
    scope: Scope,
    path: PathBuf,
    lease: Option<File>,
}
impl Workspace {
    pub(in crate::backend) fn lease_path(&self) -> PathBuf {
        self.path.join(LEASE)
    }

    pub(in crate::backend) fn file(&self, suffix: &str) -> Result<tempfile::NamedTempFile, String> {
        if !SUFFIXES.contains(&suffix) {
            return Err(failure());
        }
        let file = tempfile::Builder::new()
            .prefix("video-")
            .suffix(suffix)
            .tempfile_in(&self.path)
            .map_err(|_| failure())?;
        if !windows_private(file.path()) {
            return Err(failure());
        }
        Ok(file)
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        // If a concurrent creation owns the cleanup lock, leave this now-abandoned workspace for
        // the next bounded scan. Removing plaintext file ownership never depends on taking it.
        if let Ok(_cleanup) = self.scope.account_lock() {
            // Normal file ownership has ended. The lease can now close before removing Windows
            // directory entries; other reclaimers remain excluded by the account cleanup lock.
            drop(self.lease.take());
            if let Some(name) = self.path.file_name().and_then(|name| name.to_str()) {
                // Keep identification intact when an OS-held payload cannot yet be removed.
                let _ = self.scope.remove_abandoned(&self.path, name);
            }
        }
    }
}

fn default_root() -> PathBuf {
    #[cfg(unix)]
    let name = format!("ode-media-v1-{}", unsafe { libc::geteuid() });
    #[cfg(not(unix))]
    let name = "ode-media-v2";
    std::env::temp_dir().join(name)
}

fn private_directory(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(_) if valid_directory(path) => Ok(()),
        Ok(_) => Err(failure()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            create_private_directory(path)
        },
        Err(_) => Err(failure()),
    }
}
fn create_new_private_directory(path: &Path) -> Result<(), String> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    // A nonce collision must never authorize cleanup of someone else's workspace.
    builder.create(path).map_err(|_| failure())?;
    #[cfg(windows)]
    if !windows_acl::protect(path) {
        return Err(failure());
    }
    Ok(())
}

fn create_private_directory(path: &Path) -> Result<(), String> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => {
            #[cfg(windows)]
            if !windows_acl::protect(path) {
                return Err(failure());
            }
            Ok(())
        },
        // Another same-account creator can establish the root before taking the cleanup lock.
        Err(error)
            if error.kind() == std::io::ErrorKind::AlreadyExists && valid_directory(path) =>
        {
            Ok(())
        },
        Err(_) => Err(failure()),
    }
}
fn valid_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.is_dir() &&
            !metadata.file_type().is_symlink() &&
            private_metadata(&metadata, 0o700) &&
            windows_private(path)
    })
}
fn valid_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.is_file() &&
            !metadata.file_type().is_symlink() &&
            private_metadata(
                &metadata,
                if path.to_string_lossy().ends_with(".audio-helper") {
                    0o700
                } else {
                    0o600
                },
            ) &&
            windows_private(path)
    })
}

#[cfg(not(windows))]
fn windows_private(_path: &Path) -> bool {
    true
}
#[cfg(windows)]
fn windows_private(path: &Path) -> bool {
    windows_acl::valid(path)
}

fn private_metadata(metadata: &fs::Metadata, mode: u32) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        metadata.uid() == unsafe { libc::geteuid() } &&
            metadata.permissions().mode() & 0o777 == mode &&
            (metadata.is_dir() || metadata.nlink() == 1)
    }
    #[cfg(not(unix))]
    {
        let _ = (metadata, mode);
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 == 0
        }
        #[cfg(not(windows))]
        {
            true
        }
    }
}
fn private_file(path: &Path, create_new: bool) -> Result<File, String> {
    if !create_new {
        match fs::symlink_metadata(path) {
            Ok(_) if valid_regular_file(path) => {},
            Ok(_) => return Err(failure()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(_) => return Err(failure()),
        }
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(!create_new).create_new(create_new);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = options.open(path).map_err(|_| failure())?;
    if !private_metadata(&file.metadata().map_err(|_| failure())?, 0o600) || !windows_private(path)
    {
        return Err(failure());
    }
    Ok(file)
}
fn existing_private_file(path: &Path) -> Result<File, String> {
    if !valid_regular_file(path) {
        return Err(failure());
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = options.open(path).map_err(|_| failure())?;
    let metadata = file.metadata().map_err(|_| failure())?;
    if !metadata.is_file() || !private_metadata(&metadata, 0o600) {
        return Err(failure());
    }
    Ok(file)
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
fn valid_workspace_name(name: &str) -> bool {
    name.strip_prefix("run-").is_some_and(|suffix| {
        suffix.len() == 32 &&
            suffix
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    })
}
fn valid_payload_name(name: &str) -> bool {
    let Some(tail) = name.strip_prefix("video-") else {
        return false;
    };
    let Some((random, extension)) = tail.split_once('.') else {
        return false;
    };
    !random.is_empty() &&
        random.len() <= 32 &&
        random.bytes().all(|byte| byte.is_ascii_alphanumeric()) &&
        SUFFIXES.iter().any(|suffix| suffix.strip_prefix('.') == Some(extension))
}

/// Windows temp inheritance is not assumed private. New directories get an
/// explicit protected owner/System/Admin DACL; every used path is verified.
#[cfg(windows)]
mod windows_acl {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    use super::*;
    type Pointer = *mut c_void;
    #[repr(C)]
    struct TokenUser {
        sid: Pointer,
        attributes: u32,
    }
    #[repr(C)]
    struct AclSize {
        count: u32,
        used: u32,
        free: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Pointer;
        fn CloseHandle(handle: Pointer) -> i32;
        fn LocalFree(memory: Pointer) -> Pointer;
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: Pointer, access: u32, token: *mut Pointer) -> i32;
        fn GetTokenInformation(
            token: Pointer,
            class: u32,
            output: Pointer,
            size: u32,
            needed: *mut u32,
        ) -> i32;
        fn ConvertSidToStringSidW(sid: Pointer, text: *mut *mut u16) -> i32;
        fn ConvertStringSidToSidW(text: *const u16, sid: *mut Pointer) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text: *const u16,
            revision: u32,
            descriptor: *mut Pointer,
            size: *mut u32,
        ) -> i32;
        fn GetSecurityDescriptorDacl(
            descriptor: Pointer,
            present: *mut i32,
            acl: *mut Pointer,
            defaulted: *mut i32,
        ) -> i32;
        fn SetNamedSecurityInfoW(
            name: *const u16,
            kind: u32,
            information: u32,
            owner: Pointer,
            group: Pointer,
            dacl: Pointer,
            sacl: Pointer,
        ) -> u32;
        fn GetNamedSecurityInfoW(
            name: *const u16,
            kind: u32,
            information: u32,
            owner: *mut Pointer,
            group: *mut Pointer,
            dacl: *mut Pointer,
            sacl: *mut Pointer,
            descriptor: *mut Pointer,
        ) -> u32;
        fn GetSecurityDescriptorControl(
            descriptor: Pointer,
            control: *mut u16,
            revision: *mut u32,
        ) -> i32;
        fn GetAclInformation(acl: Pointer, information: Pointer, size: u32, class: u32) -> i32;
        fn GetAce(acl: Pointer, index: u32, ace: *mut Pointer) -> i32;
        fn EqualSid(a: Pointer, b: Pointer) -> i32;
    }
    struct Alloc(Pointer);
    impl Drop for Alloc {
        fn drop(&mut self) {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }
    fn path(path: &Path) -> Option<Vec<u16>> {
        let value: Vec<_> = path.as_os_str().encode_wide().collect();
        if value.contains(&0) {
            return None;
        }
        Some(value.into_iter().chain(Some(0)).collect())
    }
    fn token() -> Option<Vec<u64>> {
        unsafe {
            let mut handle = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), 8, &mut handle) == 0 {
                return None;
            }
            let mut needed = 0;
            GetTokenInformation(handle, 1, std::ptr::null_mut(), 0, &mut needed);
            if needed == 0 || needed > 64 * 1024 {
                CloseHandle(handle);
                return None;
            }
            let mut bytes = vec![0u64; (needed as usize).div_ceil(8)];
            let result =
                GetTokenInformation(handle, 1, bytes.as_mut_ptr().cast(), needed, &mut needed);
            CloseHandle(handle);
            (result != 0).then_some(bytes)
        }
    }
    pub(super) fn protect(location: &Path) -> bool {
        unsafe {
            let Some(user) = token() else {
                return false;
            };
            let sid = (*(user.as_ptr().cast::<TokenUser>())).sid;
            let mut text = std::ptr::null_mut();
            if ConvertSidToStringSidW(sid, &mut text) == 0 {
                return false;
            }
            let _text = Alloc(text.cast());
            let mut length = 0;
            while length < 256 && *text.add(length) != 0 {
                length += 1;
            }
            if length == 256 {
                return false;
            }
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            let sddl = wide(&format!("D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"));
            let mut descriptor = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            ) == 0
            {
                return false;
            }
            let _descriptor = Alloc(descriptor);
            let (mut present, mut defaulted, mut acl) = (0, 0, std::ptr::null_mut());
            if GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted) == 0 ||
                present == 0 ||
                acl.is_null()
            {
                return false;
            }
            let Some(name) = path(location) else {
                return false;
            };
            if SetNamedSecurityInfoW(
                name.as_ptr(),
                1,
                4 | 0x80000000,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                acl,
                std::ptr::null_mut(),
            ) != 0
            {
                return false;
            }
            valid(location)
        }
    }
    pub(super) fn valid(location: &Path) -> bool {
        unsafe {
            use std::os::windows::fs::MetadataExt;
            let Ok(metadata) = fs::symlink_metadata(location) else {
                return false;
            };
            if metadata.file_attributes() & 0x400 != 0 {
                return false;
            }
            let Some(user) = token() else {
                return false;
            };
            let user_sid = (*(user.as_ptr().cast::<TokenUser>())).sid;
            let Some(name) = path(location) else {
                return false;
            };
            let (mut owner, mut acl, mut descriptor) =
                (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            if GetNamedSecurityInfoW(
                name.as_ptr(),
                1,
                1 | 4,
                &mut owner,
                std::ptr::null_mut(),
                &mut acl,
                std::ptr::null_mut(),
                &mut descriptor,
            ) != 0
            {
                return false;
            }
            let _descriptor = Alloc(descriptor);
            if owner.is_null() || acl.is_null() || EqualSid(owner, user_sid) == 0 {
                return false;
            }
            let (mut control, mut revision) = (0, 0);
            if GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) == 0 ||
                (metadata.is_dir() && control & 0x1000 == 0)
            {
                return false;
            }
            let mut system = std::ptr::null_mut();
            let mut admins = std::ptr::null_mut();
            if ConvertStringSidToSidW(wide("S-1-5-18").as_ptr(), &mut system) == 0 {
                return false;
            }
            let _system = Alloc(system);
            if ConvertStringSidToSidW(wide("S-1-5-32-544").as_ptr(), &mut admins) == 0 {
                return false;
            }
            let _admins = Alloc(admins);
            let mut size = AclSize { count: 0, used: 0, free: 0 };
            if GetAclInformation(
                acl,
                (&mut size as *mut AclSize).cast(),
                std::mem::size_of::<AclSize>() as u32,
                2,
            ) == 0 ||
                size.count == 0 ||
                size.count > 16
            {
                return false;
            }
            let mut user_allowed = false;
            for index in 0..size.count {
                let mut ace = std::ptr::null_mut();
                if GetAce(acl, index, &mut ace) == 0 || ace.is_null() {
                    return false;
                }
                let bytes = ace.cast::<u8>();
                let length = u16::from_le_bytes([*bytes.add(2), *bytes.add(3)]);
                if *bytes != 0 || length < 12 {
                    return false;
                }
                let mask = std::ptr::read_unaligned(bytes.add(4).cast::<u32>());
                let sid = bytes.add(8).cast();
                if EqualSid(sid, user_sid) != 0 {
                    user_allowed |= mask & 0x1f01ff == 0x1f01ff;
                } else if EqualSid(sid, system) == 0 && EqualSid(sid, admins) == 0 {
                    return false;
                }
            }
            user_allowed
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use super::*;

    fn scope(root: &Path, account: &str) -> Scope {
        Scope::new(root.join("media"), account, "https://example.invalid")
    }
    fn abandoned(scope: &Scope, index: usize) -> PathBuf {
        let _lock = test_lock(scope);
        let name = format!("run-{index:032x}");
        let path = scope.account_directory().join(&name);
        create_private_directory(&path).unwrap();
        let lease = private_file(&path.join(LEASE), true).unwrap();
        lease.try_lock().unwrap();
        let marker = Owner {
            format: FORMAT.into(),
            account: scope.account.clone(),
            workspace: name,
            process: 0,
        };
        private_file(&path.join(OWNER), true)
            .unwrap()
            .write_all(&serde_json::to_vec(&marker).unwrap())
            .unwrap();
        private_file(&path.join("video-fixture.mp4"), true)
            .unwrap()
            .write_all(b"decrypted fixture media")
            .unwrap();
        drop(lease);
        path
    }
    fn test_lock(scope: &Scope) -> File {
        // Parallel process creation can briefly retain an inherited lock before exec.
        // Fixture setup and pruning both tolerate this without changing cleanup policy.
        let until = Instant::now() + Duration::from_secs(1);
        loop {
            match scope.account_lock() {
                Ok(lock) => return lock,
                Err(error) if Instant::now() >= until => {
                    panic!("test cleanup lock remained unavailable: {error}");
                },
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
    fn prune(scope: &Scope) {
        let _lock = test_lock(scope);
        scope.prune_locked();
    }

    fn prune_until_removed(scope: &Scope, path: &Path) {
        let until = Instant::now() + Duration::from_secs(1);
        while path.exists() && Instant::now() < until {
            prune(scope);
            if path.exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        assert!(!path.exists(), "abandoned workspace survived bounded cleanup scans");
    }

    #[test]
    fn abandoned_inputs_are_reclaimed_but_a_live_lease_and_other_account_are_preserved() {
        let root = tempfile::tempdir().unwrap();
        let alice = scope(root.path(), "alice");
        let bob = scope(root.path(), "bob");
        let stale_alice = abandoned(&alice, 1);
        let stale_bob = abandoned(&bob, 2);
        let live = alice.prepare().unwrap();
        let mut input = live.file(".mov").unwrap();
        input.write_all(b"live decoder input").unwrap();
        let live_path = live.path.clone();
        prune(&alice);
        prune_until_removed(&alice, &stale_alice);
        assert!(stale_bob.join("video-fixture.mp4").exists());
        assert_eq!(fs::read(input.path()).unwrap(), b"live decoder input");
        assert!(live_path.exists());
        let payload_path = input.path().to_owned();
        drop(input);
        assert!(
            !payload_path.exists(),
            "dropping the owned input must immediately unlink plaintext"
        );
        drop(live);
        // Workspace::drop may defer directory cleanup when its nonblocking lock
        // is unavailable; payload ownership above must not depend on that lock.
        prune_until_removed(&alice, &live_path);
    }

    #[test]
    fn concurrent_media_preparation_preserves_each_live_input() {
        let root = tempfile::tempdir().unwrap();
        let account = scope(root.path(), "alice");
        let barrier = Arc::new(std::sync::Barrier::new(2));
        std::thread::scope(|threads| {
            for _ in 0..2 {
                let account = account.clone();
                let barrier = barrier.clone();
                threads.spawn(move || {
                    for _ in 0..8 {
                        barrier.wait();
                        let workspace = account.prepare().unwrap();
                        let mut input = workspace.file(".mp4").unwrap();
                        input.write_all(b"parallel input").unwrap();
                        barrier.wait();
                        assert_eq!(fs::read(input.path()).unwrap(), b"parallel input");
                        drop(input);
                        drop(workspace);
                    }
                });
            }
        });
    }

    #[test]
    fn malformed_markers_unknown_entries_and_unrelated_sources_are_never_reclaimed() {
        let root = tempfile::tempdir().unwrap();
        let account = scope(root.path(), "alice");
        let unknown = abandoned(&account, 1);
        private_file(&unknown.join("user-document.txt"), true).unwrap();
        let corrupt = abandoned(&account, 2);
        fs::write(corrupt.join(OWNER), b"not an owner marker").unwrap();
        let foreign = abandoned(&account, 3);
        let mut marker: Owner =
            serde_json::from_slice(&fs::read(foreign.join(OWNER)).unwrap()).unwrap();
        marker.account = "different-account".into();
        fs::write(foreign.join(OWNER), serde_json::to_vec(&marker).unwrap()).unwrap();
        let original = root.path().join("rex-clipboard-image.png");
        fs::write(&original, b"user input").unwrap();
        let generic = root.path().join("ode-video-legacy.mov");
        fs::write(&generic, b"legacy unowned temporary input").unwrap();
        prune(&account);
        for path in [&unknown, &corrupt, &foreign] {
            assert_eq!(
                fs::read(path.join("video-fixture.mp4")).unwrap(),
                b"decrypted fixture media"
            );
        }
        assert_eq!(fs::read(original).unwrap(), b"user input");
        assert_eq!(fs::read(generic).unwrap(), b"legacy unowned temporary input");
    }

    #[test]
    fn cleanup_is_bounded_and_never_uses_a_pid_as_death_evidence() {
        let root = tempfile::tempdir().unwrap();
        let account = scope(root.path(), "alice");
        let paths: Vec<_> = (0..MAX_REMOVALS + 3).map(|index| abandoned(&account, index)).collect();
        // A stale PID equal to our own must not prevent lock-proven cleanup.
        for path in &paths {
            let mut marker: Owner =
                serde_json::from_slice(&fs::read(path.join(OWNER)).unwrap()).unwrap();
            marker.process = std::process::id();
            fs::write(path.join(OWNER), serde_json::to_vec(&marker).unwrap()).unwrap();
        }
        prune(&account);
        assert_eq!(paths.iter().filter(|path| !path.exists()).count(), MAX_REMOVALS);
        prune(&account);
        assert!(paths.iter().all(|path| !path.exists()));
        assert!(account.prepare().unwrap().file("../../user-input").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_roots_workspaces_payloads_and_unsafe_permissions_are_left_untouched() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("sentinel"), b"outside").unwrap();
        let account = scope(root.path(), "alice");
        let payload_link = abandoned(&account, 1);
        fs::remove_file(payload_link.join("video-fixture.mp4")).unwrap();
        symlink(outside.path().join("sentinel"), payload_link.join("video-fixture.mp4")).unwrap();
        let workspace_link = account.account_directory().join(format!("run-{:032x}", 2));
        symlink(outside.path(), &workspace_link).unwrap();
        let unsafe_workspace = abandoned(&account, 3);
        fs::set_permissions(&unsafe_workspace, fs::Permissions::from_mode(0o755)).unwrap();
        prune(&account);
        assert!(payload_link.symlink_metadata().is_ok());
        assert!(workspace_link.symlink_metadata().unwrap().file_type().is_symlink());
        assert!(unsafe_workspace.exists());
        assert_eq!(fs::read(outside.path().join("sentinel")).unwrap(), b"outside");
        let other = root.path().join("linked-root");
        symlink(outside.path(), &other).unwrap();
        assert!(Scope::new(other, "alice", "server").prepare().is_err());
        assert!(outside.path().read_dir().unwrap().count() == 1);
    }

    struct OwnedChild(Child);
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn an_actual_child_lease_survives_pruning_and_a_killed_child_is_reclaimed() {
        let root = tempfile::tempdir().unwrap();
        let ready = root.path().join("ready");
        let account = scope(root.path(), "child-account");
        let mut child = OwnedChild(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "backend::video::temp::tests::child_lease_holder",
                    "--ignored",
                ])
                .env("ODE_TEMP_MEDIA_TEST_ROOT", root.path())
                .env("ODE_TEMP_MEDIA_TEST_READY", &ready)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let until = Instant::now() + Duration::from_secs(8);
        while !ready.exists() && Instant::now() < until {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "owned child exited before publishing its lease"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let name = fs::read_to_string(&ready).expect("child created its private workspace");
        assert!(valid_workspace_name(&name));
        let workspace = account.account_directory().join(name);
        prune(&account);
        assert!(workspace.exists(), "an active cross-process lease must survive cleanup");
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        prune(&account);
        assert!(!workspace.exists(), "a crashed child's account-owned plaintext must be reclaimed");
    }

    #[test]
    #[ignore = "owned child fixture; launched only by the parent cleanup test"]
    fn child_lease_holder() {
        let root = std::env::var_os("ODE_TEMP_MEDIA_TEST_ROOT").expect("parent-owned fixture root");
        let ready = std::env::var_os("ODE_TEMP_MEDIA_TEST_READY").expect("parent-owned ready path");
        let account = scope(Path::new(&root), "child-account");
        let workspace = account.prepare().unwrap();
        let mut input = workspace.file(".mp4").unwrap();
        input.write_all(b"crash cleanup fixture").unwrap();
        input.flush().unwrap();
        fs::write(ready, workspace.path.file_name().unwrap().to_str().unwrap()).unwrap();
        std::thread::sleep(Duration::from_secs(30));
        drop(input);
        drop(workspace);
    }
}

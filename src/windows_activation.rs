//! Private per-worker foreground grant leases and immutable native helper cache.
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetSecurityInfo,
    SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE,
    ACE_HEADER,
    DACL_SECURITY_INFORMATION,
    GetAce,
    GetSecurityDescriptorControl,
    GetTokenInformation,
    IsValidAcl,
    IsValidSid,
    OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR,
    PSID,
    SECURITY_ATTRIBUTES,
    TOKEN_QUERY,
    TOKEN_USER,
    TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    CREATE_NEW,
    CreateDirectoryW,
    CreateFileW,
    FILE_ATTRIBUTE_NORMAL,
    FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_GENERIC_READ,
    FILE_GENERIC_WRITE,
    FILE_READ_ATTRIBUTES,
    FILE_SHARE_READ,
    FILE_SHARE_WRITE,
    MOVEFILE_WRITE_THROUGH,
    MoveFileExW,
    READ_CONTROL,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    GetCurrentProcess,
    GetProcessTimes,
    OpenProcessToken,
    PROCESS_NAME_WIN32,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::{PCWSTR, PWSTR};

pub(super) const CLSID_TEXT: &str = "{858D4A4B-7BC7-4DE0-9D3D-9F89F878C9A3}";
pub(super) const CLSID: windows::core::GUID =
    windows::core::GUID::from_u128(0x858d4a4b_7bc7_4de0_9d3d_9f89f878c9a3);
const HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ode-notification-activator.exe"));
fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}
fn sid_text(sid: PSID) -> Result<String, String> {
    if !unsafe { IsValidSid(sid) }.as_bool() {
        return Err("Invalid notification activation SID".into());
    }
    let mut text = PWSTR::null();
    unsafe { ConvertSidToStringSidW(sid, &mut text) }.map_err(|e| e.to_string())?;
    let result = unsafe { text.to_string() }.map_err(|e| e.to_string());
    unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
    result
}
fn current_sid() -> Result<String, String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(|e| e.to_string())?;
    let result = (|| {
        let mut bytes = 0;
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut bytes) };
        if bytes == 0 || bytes > 65536 {
            return Err("Invalid process token size".into());
        }
        let mut buf = vec![0usize; (bytes as usize).div_ceil(std::mem::size_of::<usize>())];
        unsafe {
            GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), bytes, &mut bytes)
        }
        .map_err(|e| e.to_string())?;
        sid_text(unsafe { (*(buf.as_ptr().cast::<TOKEN_USER>())).User.Sid })
    })();
    let _ = unsafe { CloseHandle(token) };
    result
}
struct Descriptor(PSECURITY_DESCRIPTOR);
impl Descriptor {
    fn new(sid: &str) -> Result<Self, String> {
        let sddl = wide(OsStr::new(&format!("O:{sid}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{sid})")));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(|e| e.to_string())?;
        Ok(Self(descriptor))
    }
    fn attrs(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        }
    }
}
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}
fn verify(file: &File, sid: &str, private: bool) -> Result<(), String> {
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if meta.file_attributes() & 0x400 != 0 {
        return Err("Notification activation path is a reparse point".into());
    }
    let mut owner = PSID::default();
    let mut dacl = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut descriptor),
        )
    }
    .ok()
    .map_err(|e| e.to_string())?;
    let allocated = Descriptor(descriptor);
    if sid_text(owner)? != sid {
        return Err("Notification activation path has another owner".into());
    }
    if private {
        let mut control = 0;
        let mut revision = 0;
        unsafe { GetSecurityDescriptorControl(allocated.0, &mut control, &mut revision) }
            .map_err(|e| e.to_string())?;
        if control & 0x1000 == 0 ||
            control & 4 == 0 ||
            dacl.is_null() ||
            !unsafe { IsValidAcl(dacl) }.as_bool()
        {
            return Err("Notification activation path lacks a protected private ACL".into());
        }
        for index in 0..u32::from(unsafe { (*dacl).AceCount }) {
            let mut ace = std::ptr::null_mut();
            unsafe { GetAce(dacl, index, &mut ace) }.map_err(|e| e.to_string())?;
            let header = unsafe { &*ace.cast::<ACE_HEADER>() };
            if header.AceType == 1 {
                continue;
            } // A deny ACE cannot widen access.
            if header.AceType != 0 ||
                usize::from(header.AceSize) < std::mem::size_of::<ACCESS_ALLOWED_ACE>()
            {
                return Err("Notification activation path has unsupported ACL entries".into());
            }
            let allowed = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
            let available =
                usize::from(header.AceSize) - std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart);
            if available < 8 {
                return Err("Truncated notification ACL SID".into());
            }
            let count = unsafe { *((&raw const allowed.SidStart).cast::<u8>().add(1)) };
            if count > 15 || 8 + usize::from(count) * 4 > available {
                return Err("Notification ACL SID exceeds its ACE".into());
            }
            let trustee = sid_text(PSID((&raw const allowed.SidStart).cast_mut().cast()))?;
            if trustee != sid && trustee != "S-1-5-18" && trustee != "S-1-5-32-544" {
                return Err("Notification activation path grants access to another user".into());
            }
        }
    }
    Ok(())
}
fn directory(path: &Path, sid: &str, private: bool) -> Result<File, String> {
    if !path.try_exists().map_err(|e| e.to_string())? {
        let descriptor = Descriptor::new(sid)?;
        let name = wide(path.as_os_str());
        let attrs = descriptor.attrs();
        if let Err(error) = unsafe {
            CreateDirectoryW(PCWSTR(name.as_ptr()), if private { Some(&attrs) } else { None })
        } && !path.exists()
        {
            return Err(error.to_string());
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .access_mode(READ_CONTROL.0 | FILE_READ_ATTRIBUTES.0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_dir() {
        return Err("Notification activation directory is not a directory".into());
    }
    verify(&file, sid, private)?;
    Ok(file)
}
fn secure_file(path: &Path, sid: &str) -> Result<File, String> {
    let descriptor = Descriptor::new(sid)?;
    let attrs = descriptor.attrs();
    let name = wide(path.as_os_str());
    let handle = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0 | READ_CONTROL.0,
            FILE_SHARE_READ,
            Some(&attrs),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map_err(|e| e.to_string())?;
    Ok(unsafe { File::from_raw_handle(handle.0) })
}
struct PrivateRoot {
    path: PathBuf,
    sid: String,
    _directories: Vec<File>,
}
impl PrivateRoot {
    fn new() -> Result<Self, String> {
        let sid = current_sid()?;
        let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) }
            .map_err(|e| e.to_string())?;
        let path = unsafe { raw.to_string() }.map(PathBuf::from).map_err(|e| e.to_string());
        unsafe { CoTaskMemFree(Some(raw.0.cast())) };
        let local = path?;
        let mut directories = vec![directory(&local, &sid, false)?];
        let ode = local.join("Ode");
        directories.push(directory(&ode, &sid, false)?);
        let path = ode.join("NotificationActivation");
        directories.push(directory(&path, &sid, true)?);
        directories.push(directory(&path.join("leases"), &sid, true)?);
        directories.push(directory(&path.join("helpers"), &sid, true)?);
        Ok(Self { path, sid, _directories: directories })
    }
}
/// Persistent immutable helper; all cache content is verified before registration.
pub(super) fn helper_path() -> Result<PathBuf, String> {
    let mut root = PrivateRoot::new()?;
    let hash = format!("{:x}", Sha256::digest(HELPER));
    let dir = root.path.join("helpers").join(hash);
    root._directories.push(directory(&dir, &root.sid, true)?);
    let path = dir.join("ode-notification-activator.exe");
    if !path.try_exists().map_err(|e| e.to_string())? {
        let staging = dir.join(format!("{}.tmp", nonce()?));
        let result = (|| {
            let mut file = secure_file(&staging, &root.sid)?;
            file.write_all(HELPER).map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            drop(file);
            let staging_name = wide(staging.as_os_str());
            let target_name = wide(path.as_os_str());
            match unsafe {
                MoveFileExW(
                    PCWSTR(staging_name.as_ptr()),
                    PCWSTR(target_name.as_ptr()),
                    MOVEFILE_WRITE_THROUGH,
                )
            } {
                Ok(()) => Ok(()),
                Err(_) if path.exists() => Ok(()),
                Err(error) => Err(error.to_string()),
            }
        })();
        let _ = std::fs::remove_file(&staging);
        result?;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .access_mode(FILE_GENERIC_READ.0 | READ_CONTROL.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&path)
        .map_err(|e| e.to_string())?;
    verify(&file, &root.sid, true)?;
    if file.metadata().map_err(|e| e.to_string())?.len() != HELPER.len() as u64 {
        return Err("Notification helper cache has unexpected content".into());
    }
    let mut bytes = Vec::with_capacity(HELPER.len());
    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes != HELPER {
        return Err("Notification helper cache failed byte verification".into());
    }
    Ok(path)
}
fn nonce() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
pub(super) struct Lease {
    nonce: String,
    path: PathBuf,
    file: Option<File>,
    _root: PrivateRoot,
}
impl Lease {
    pub(super) fn new() -> Result<Self, String> {
        let root = PrivateRoot::new()?;
        let nonce = nonce()?;
        let path = root.path.join("leases").join(format!("{nonce}.lease"));
        let bytes = lease_bytes()?;
        let mut file = secure_file(&path, &root.sid)?;
        if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(error.to_string());
        }
        drop(file);
        let file = OpenOptions::new()
            .read(true)
            .access_mode(FILE_GENERIC_READ.0 | READ_CONTROL.0)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&path)
            .map_err(|e| e.to_string())?;
        verify(&file, &root.sid, true)?;
        Ok(Self { nonce, path, file: Some(file), _root: root })
    }
    pub(super) fn payload(&self, id: &str) -> Result<String, String> {
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err("Invalid native notification ID".into());
        }
        Ok(format!("ode-fg-v1:{}:{id}", self.nonce))
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        drop(self.file.take());
        if let Err(error) = std::fs::remove_file(&self.path) {
            tracing::warn!("Could not remove notification activation lease: {error}");
        }
    }
}
fn lease_bytes() -> Result<Vec<u8>, String> {
    let process = unsafe { GetCurrentProcess() };
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) }
        .map_err(|e| e.to_string())?;
    let mut session = 0;
    unsafe { ProcessIdToSessionId(std::process::id(), &mut session) }.map_err(|e| e.to_string())?;
    let mut image = vec![0u16; 32768];
    let mut count = image.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(image.as_mut_ptr()),
            &mut count,
        )
    }
    .map_err(|e| e.to_string())?;
    image.truncate(count as usize);
    if image.is_empty() || image.len() > 32767 || image.contains(&0) {
        return Err("Invalid producer image path".into());
    }
    let birth = (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime);
    let mut bytes = b"ODEFG001".to_vec();
    bytes.extend(std::process::id().to_le_bytes());
    bytes.extend(session.to_le_bytes());
    bytes.extend(birth.to_le_bytes());
    bytes.extend((image.len() as u32).to_le_bytes());
    bytes.extend(image.iter().flat_map(|unit| unit.to_le_bytes()));
    Ok(bytes)
}

/// A previous owned registration may point to another immutable Ode helper version.
/// Verify the exact private hash-cache file before replacing that command.
pub(super) fn owned_helper_command(command: &str) -> Result<bool, String> {
    let Some(text) = command.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return Ok(false);
    };
    if text.contains('"') {
        return Ok(false);
    }
    let root = PrivateRoot::new()?;
    let path = PathBuf::from(text);
    let Some(directory) = path.parent() else {
        return Ok(false);
    };
    let Some(hash) = directory.file_name().and_then(|s| s.to_str()) else {
        return Ok(false);
    };
    if hash.len() != 64 ||
        !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) ||
        path.file_name().and_then(|s| s.to_str()) != Some("ode-notification-activator.exe") ||
        directory.parent() != Some(root.path.join("helpers").as_path())
    {
        return Ok(false);
    }
    let _directory = directory_file(directory, &root.sid)?;
    let mut file = OpenOptions::new()
        .read(true)
        .access_mode(FILE_GENERIC_READ.0 | READ_CONTROL.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&path)
        .map_err(|e| e.to_string())?;
    verify(&file, &root.sid, true)?;
    let length = file.metadata().map_err(|e| e.to_string())?.len();
    if length == 0 || length > 16 * 1024 * 1024 {
        return Ok(false);
    }
    let mut bytes = Vec::with_capacity(length as usize);
    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", Sha256::digest(&bytes)) == hash)
}

fn directory_file(path: &Path, sid: &str) -> Result<File, String> {
    // Verification never creates a missing previous-version directory.
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Err("Previous helper directory is missing".into());
    }
    directory(path, sid, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate(helper: &Path, lease: &Lease) -> bool {
        std::process::Command::new(helper)
            .args(["--validate-lease", &lease.nonce])
            .status()
            .expect("run grant-free lease validator")
            .success()
    }

    #[test]
    fn native_helper_accepts_live_lease_and_rejects_forged_process_identity() {
        let helper = helper_path().unwrap();
        assert!(
            std::process::Command::new(&helper)
                .arg("--self-test")
                .status()
                .unwrap()
                .success()
        );
        let mut lease = Lease::new().unwrap();
        let path = lease.path.clone();
        assert!(
            validate(&helper, &lease),
            "a live exact producer must validate without granting focus"
        );
        let original = std::fs::read(&path).unwrap();
        let mut invalid_records = Vec::new();
        for range in [0..8, 8..12, 12..16, 16..24, 24..28, 28..30] {
            let mut bytes = original.clone();
            for byte in &mut bytes[range] {
                *byte ^= 0xff;
            }
            invalid_records.push(bytes);
        }
        invalid_records.push(original[..27].to_vec());
        let mut trailing = original.clone();
        trailing.push(0);
        invalid_records.push(trailing);
        // The test owns this random lease only. Release the immutable read handle while
        // replacing test contents, then restore the exact record for the positive control.
        drop(lease.file.take());
        for bytes in invalid_records {
            std::fs::write(&path, bytes).unwrap();
            assert!(!validate(&helper, &lease), "forged/truncated/trailing lease must fail");
        }
        std::fs::write(&path, &original).unwrap();
        assert!(validate(&helper, &lease));
        let payload = lease.payload("11111111111111111111111111111111").unwrap();
        assert_eq!(payload.len(), 75);
        assert!(lease.payload("../other").is_err());
        assert!(lease.payload("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").is_err());
        drop(lease);
        assert!(!path.exists(), "worker drop removes only its own lease");
    }
}

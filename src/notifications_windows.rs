//! Per-user Windows toast identity. Registration occurs only on opted-in delivery.
use std::ffi::OsStr;
use std::mem::ManuallyDrop;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::Win32::Foundation::{
    CloseHandle,
    ERROR_FILE_NOT_FOUND,
    HANDLE,
    PROPERTYKEY,
    WAIT_ABANDONED,
    WAIT_OBJECT_0,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT,
    PROPVARIANT_0,
    PROPVARIANT_0_0,
    PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
    CoCreateInstance,
    CoInitializeEx,
    CoTaskMemAlloc,
    CoTaskMemFree,
    CoUninitialize,
    IPersistFile,
    STGM_READ,
};
use windows::Win32::System::Registry::{
    HKEY,
    HKEY_CURRENT_USER,
    KEY_READ,
    KEY_WRITE,
    REG_CREATE_KEY_DISPOSITION,
    REG_CREATED_NEW_KEY,
    REG_OPTION_NON_VOLATILE,
    REG_SZ,
    REG_VALUE_TYPE,
    RegCloseKey,
    RegCreateKeyExW,
    RegDeleteKeyW,
    RegOpenKeyExW,
    RegQueryInfoKeyW,
    RegQueryValueExW,
    RegSetValueExW,
};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::Win32::System::Variant::{VT_CLSID, VT_EMPTY, VT_LPWSTR};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    FOLDERID_Programs,
    IShellLinkW,
    KF_FLAG_DEFAULT,
    SHCNE_UPDATEITEM,
    SHCNF_PATHW,
    SHChangeNotify,
    SHGetKnownFolderPath,
    SHStrDupW,
    ShellLink,
};
use windows::core::{GUID, Interface, PCWSTR, PWSTR, w};

use super::activation;

pub(super) const APP_ID: &str = "io.github.rlcurrall.ode";
const REGISTRY_PATH: &str = "Software\\Classes\\AppUserModelId\\io.github.rlcurrall.ode";
const OWNER: &str = "ode-windows-notification-identity-v1";
const APP_ID_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
    pid: 5,
};
const ACTIVATOR_KEY: PROPERTYKEY = PROPERTYKEY { fmtid: APP_ID_KEY.fmtid, pid: 26 };
static REGISTERED: OnceLock<()> = OnceLock::new();

/// Never leave notify-rust to substitute its PowerShell identity. Failed attempts
/// may retry on a later notification; successful setup is shared by this process.
pub(super) async fn ensure_registered() -> Result<(), String> {
    if REGISTERED.get().is_some() {
        return Ok(());
    }
    tokio::task::spawn_blocking(|| {
        // A fresh STA avoids an incompatible COM apartment on a reused Tokio thread.
        std::thread::Builder::new()
            .name("ode-notification-identity".into())
            .spawn(register)
            .map_err(|error| format!("Could not start registration: {error}"))?
            .join()
            .map_err(|_| "Notification registration stopped unexpectedly.".to_owned())?
    })
    .await
    .map_err(|_| "Notification registration task stopped unexpectedly.".to_owned())??;
    let _ = REGISTERED.set(());
    Ok(())
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

fn identity_property() -> windows::core::Result<PROPVARIANT> {
    // Shell application identity properties use VT_LPWSTR, not VT_BSTR. The
    // PROPVARIANT owns this CoTaskMem string and its Drop clears it correctly.
    let text = unsafe { SHStrDupW(w!("io.github.rlcurrall.ode"))? };
    Ok(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_LPWSTR,
                Anonymous: PROPVARIANT_0_0_0 { pwszVal: text },
                ..Default::default()
            }),
        },
    })
}

struct Apartment;
impl Apartment {
    fn initialize() -> windows::core::Result<Self> {
        // SAFETY: This is a dedicated registration thread; the guard balances COM.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct WriterLock(HANDLE);
impl WriterLock {
    fn acquire() -> Result<Self, String> {
        let handle = unsafe {
            CreateMutexW(None, false, w!("Local\\io.github.rlcurrall.ode.NotificationIdentity"))
        }
        .map_err(|error| format!("Could not open notification registration lock: {error}"))?;
        let outcome = unsafe { WaitForSingleObject(handle, 5_000) };
        if outcome == WAIT_OBJECT_0 || outcome == WAIT_ABANDONED {
            Ok(Self(handle))
        } else {
            let _ = unsafe { CloseHandle(handle) };
            Err("Notification registration is busy; retry on the next notification.".into())
        }
    }
}
impl Drop for WriterLock {
    fn drop(&mut self) {
        let _ = unsafe { ReleaseMutex(self.0) };
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct RegistryKey {
    raw: HKEY,
    path: String,
    remove_if_uncommitted: bool,
}
impl RegistryKey {
    fn open() -> windows::core::Result<(Self, bool)> {
        Self::open_path(REGISTRY_PATH)
    }

    fn open_path(name: &str) -> windows::core::Result<(Self, bool)> {
        let path = wide(OsStr::new(name));
        let mut key = HKEY::default();
        let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                None,
                &mut key,
                Some(&mut disposition),
            )
            .ok()?;
        }
        let created = disposition == REG_CREATED_NEW_KEY;
        Ok((
            Self {
                raw: key,
                path: name.to_owned(),
                remove_if_uncommitted: created,
            },
            created,
        ))
    }

    fn existing_path(path: &str) -> windows::core::Result<Option<Self>> {
        let name = wide(OsStr::new(path));
        let mut raw = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(name.as_ptr()), None, KEY_READ, &mut raw)
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        status.ok()?;
        Ok(Some(Self {
            raw,
            path: path.into(),
            remove_if_uncommitted: false,
        }))
    }

    fn is_empty(&self) -> windows::core::Result<bool> {
        let mut children = 0;
        let mut values = 0;
        unsafe {
            RegQueryInfoKeyW(
                self.raw,
                None,
                None,
                None,
                Some(&mut children),
                None,
                None,
                Some(&mut values),
                None,
                None,
                None,
                None,
            )
            .ok()?;
        }
        Ok(children == 0 && values == 0)
    }

    fn get(&self, name: &str) -> windows::core::Result<Option<String>> {
        let name = wide(OsStr::new(name));
        let mut kind = REG_VALUE_TYPE::default();
        let mut bytes = 0;
        let status = unsafe {
            RegQueryValueExW(
                self.raw,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut kind),
                None,
                Some(&mut bytes),
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        status.ok()?;
        if kind != REG_SZ || bytes > 65_536 || bytes % 2 != 0 {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x8007000D_u32 as i32,
            )));
        }
        let mut value = vec![0_u16; (bytes / 2) as usize];
        unsafe {
            RegQueryValueExW(
                self.raw,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut kind),
                Some(value.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
            .ok()?;
        }
        let end = value.iter().position(|unit| *unit == 0).unwrap_or(value.len());
        String::from_utf16(&value[..end]).map(Some).map_err(|_| {
            windows::core::Error::from_hresult(windows::core::HRESULT(0x8007000D_u32 as i32))
        })
    }

    fn set(&self, name: &str, value: &OsStr) -> windows::core::Result<()> {
        let name = wide(OsStr::new(name));
        let value = wide(value);
        let bytes: Vec<u8> = value.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        unsafe { RegSetValueExW(self.raw, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&bytes)).ok() }
    }
}
impl Drop for RegistryKey {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.raw) };
        if self.remove_if_uncommitted {
            let path = wide(OsStr::new(&self.path));
            let result = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr())) };
            if let Err(error) = result.ok() {
                tracing::warn!(
                    "Could not remove incomplete Ode notification registration: {error}"
                );
            }
        }
    }
}

fn programs_directory() -> windows::core::Result<PathBuf> {
    let directory: PWSTR =
        unsafe { SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None)? };
    let text = unsafe { directory.to_string() };
    unsafe { CoTaskMemFree(Some(directory.0.cast())) };
    text.map(PathBuf::from).map_err(|_| {
        windows::core::Error::from_hresult(windows::core::HRESULT(0x8007000D_u32 as i32))
    })
}

fn verify_shortcut(path: &Path, executable: &str) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("Could not inspect notification shortcut: {error}"))?;
    if !metadata.is_file() || metadata.file_attributes() & 0x400 != 0 {
        return Err("Notification shortcut is not an ordinary owned file.".into());
    }
    let path = wide(path.as_os_str());
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(|error| format!("Could not inspect notification shortcut: {error}"))?;
    let persist: IPersistFile = link.cast().map_err(|error| error.to_string())?;
    unsafe { persist.Load(PCWSTR(path.as_ptr()), STGM_READ) }.map_err(|error| error.to_string())?;
    let mut target = vec![0_u16; 32_768];
    unsafe { link.GetPath(&mut target, std::ptr::null_mut(), 4) }
        .map_err(|error| error.to_string())?;
    let end = target.iter().position(|unit| *unit == 0).unwrap_or(target.len());
    let target =
        String::from_utf16(&target[..end]).map_err(|_| "Invalid shortcut target.".to_owned())?;
    let properties: IPropertyStore = link.cast().map_err(|error| error.to_string())?;
    let identity =
        unsafe { properties.GetValue(&APP_ID_KEY) }.map_err(|error| error.to_string())?;
    let activator =
        unsafe { properties.GetValue(&ACTIVATOR_KEY) }.map_err(|error| error.to_string())?;
    if unsafe { activator.Anonymous.Anonymous.vt } != VT_EMPTY &&
        activator != activator_property().map_err(|error| error.to_string())?
    {
        return Err(
            "The Ode shortcut has a foreign notification activator; it was preserved.".into()
        );
    }
    if identity != identity_property().map_err(|error| error.to_string())? ||
        !target.eq_ignore_ascii_case(executable)
    {
        return Err("The Ode Start Menu shortcut belongs to another executable or identity; it was preserved.".into());
    }
    Ok(())
}

fn write_shortcut(path: &Path, executable: &Path, replacing: bool) -> Result<(), String> {
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(|error| error.to_string())?;
    let target = wide(executable.as_os_str());
    let directory = wide(
        executable
            .parent()
            .ok_or("Executable has no parent directory.")?
            .as_os_str(),
    );
    unsafe {
        link.SetPath(PCWSTR(target.as_ptr())).map_err(|error| error.to_string())?;
        link.SetWorkingDirectory(PCWSTR(directory.as_ptr()))
            .map_err(|error| error.to_string())?;
        link.SetDescription(w!("Ode terminal Matrix client"))
            .map_err(|error| error.to_string())?;
    }
    let properties: IPropertyStore = link.cast().map_err(|error| error.to_string())?;
    unsafe {
        properties
            .SetValue(&APP_ID_KEY, &identity_property().map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
        properties
            .SetValue(&ACTIVATOR_KEY, &activator_property().map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
        properties.Commit().map_err(|error| error.to_string())?;
    }
    let staged = tempfile::NamedTempFile::new_in(path.parent().ok_or("Shortcut has no parent.")?)
        .map_err(|error| error.to_string())?
        .into_temp_path();
    let staged_path = wide(staged.as_os_str());
    let persist: IPersistFile = link.cast().map_err(|error| error.to_string())?;
    unsafe { persist.Save(PCWSTR(staged_path.as_ptr()), true) }
        .map_err(|error| error.to_string())?;
    let expected = executable
        .to_str()
        .ok_or("Notification executable path must be valid Unicode.")?;
    verify_shortcut(&staged, expected)?;
    if replacing {
        staged.persist(path).map_err(|error| error.to_string())?;
    } else {
        staged.persist_noclobber(path).map_err(|error| error.to_string())?;
    }
    let path = wide(path.as_os_str());
    unsafe { SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(path.as_ptr().cast()), None) };
    Ok(())
}

fn register() -> Result<(), String> {
    let _writer = WriterLock::acquire()?;
    let _apartment = Apartment::initialize()
        .map_err(|error| format!("Could not initialize notification registration: {error}"))?;
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let executable_text = executable
        .to_str()
        .ok_or("Notification executable path must be valid Unicode.")?;
    let programs = programs_directory()
        .map_err(|error| format!("Could not locate per-user Start Menu: {error}"))?;
    let shortcut = programs.join("Ode.lnk");
    let (mut key, created) = RegistryKey::open()
        .map_err(|error| format!("Could not open per-user notification identity: {error}"))?;
    let old_owner = key.get("OdeOwner").map_err(|error| error.to_string())?;
    let previous_executable = key.get("OdeExecutable").map_err(|error| error.to_string())?;
    // Recover an interruption between key creation and the first ownership write.
    // Never adopt an existing key with foreign values or subkeys.
    let empty = key.is_empty().map_err(|error| error.to_string())?;
    if !created && !empty && old_owner.as_deref() != Some(OWNER) {
        return Err("The Ode notification identity is already registered by another owner; it was preserved.".into());
    }
    let target = previous_executable
        .as_deref()
        .filter(|path| Path::new(path).exists())
        .map(PathBuf::from)
        .unwrap_or_else(|| executable.clone());
    let target_text = target.to_str().ok_or("Notification target is not Unicode.")?;
    if let Some(existing) = key.get("CustomActivator").map_err(|error| error.to_string())? &&
        !existing.eq_ignore_ascii_case(activation::CLSID_TEXT)
    {
        return Err(
            "The Ode notification identity has a foreign activator; it was preserved.".into()
        );
    }
    let replacing = shortcut.try_exists().map_err(|error| error.to_string())?;
    if replacing {
        if old_owner.as_deref() != Some(OWNER) {
            return Err(
                "An existing Ode shortcut has no matching owned registration; it was preserved."
                    .into(),
            );
        }
        let previous = previous_executable.as_deref().unwrap_or(executable_text);
        // Recover a crash after shortcut activation but before registry checkpoint.
        verify_shortcut(&shortcut, previous)
            .or_else(|_| verify_shortcut(&shortcut, executable_text))?;
    }
    // Claim only our own key. Incomplete owned setup is repairable on the next delivery.
    key.set("OdeOwner", OsStr::new(OWNER)).map_err(|error| error.to_string())?;
    let helper = activation::helper_path()?;
    register_activator(&helper)?;
    // Rewrite only a verified owned shortcut to migrate the v1 identity property.
    write_shortcut(&shortcut, &target, replacing)?;
    key.set("CustomActivator", OsStr::new(activation::CLSID_TEXT))
        .map_err(|error| error.to_string())?;
    // Preserve ownership once the verified shortcut exists, so later failures
    // can be repaired without leaving an orphan link.
    key.remove_if_uncommitted = false;
    key.set("OdeExecutable", target.as_os_str())
        .map_err(|error| error.to_string())?;
    key.set("DisplayName", OsStr::new("Ode"))
        .map_err(|error| error.to_string())?;
    verify_shortcut(&shortcut, target_text)?;
    Ok(())
}

fn activator_property() -> windows::core::Result<PROPVARIANT> {
    let value = unsafe { CoTaskMemAlloc(std::mem::size_of::<GUID>()) }.cast::<GUID>();
    if value.is_null() {
        return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
            0x8007000Eu32 as i32,
        )));
    }
    unsafe {
        *value = activation::CLSID;
    }
    Ok(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_CLSID,
                Anonymous: PROPVARIANT_0_0_0 { puuid: value },
                ..Default::default()
            }),
        },
    })
}

fn register_activator(helper: &Path) -> Result<(), String> {
    let clsid_path = format!("Software\\Classes\\CLSID\\{}", activation::CLSID_TEXT);
    register_activator_at(&clsid_path, helper)
}

fn register_activator_at(clsid_path: &str, helper: &Path) -> Result<(), String> {
    let (mut key, created) =
        RegistryKey::open_path(clsid_path).map_err(|error| error.to_string())?;
    let owner = key.get("OdeOwner").map_err(|error| error.to_string())?;
    if !created &&
        !key.is_empty().map_err(|error| error.to_string())? &&
        owner.as_deref() != Some(OWNER)
    {
        return Err("The Ode activator CLSID belongs to another owner; it was preserved.".into());
    }
    if key.get("AppID").map_err(|e| e.to_string())?.is_some() ||
        key.get("LocalService").map_err(|e| e.to_string())?.is_some() ||
        RegistryKey::existing_path(&format!("{clsid_path}\\InprocServer32"))
            .map_err(|e| e.to_string())?
            .is_some()
    {
        return Err(
            "The Ode activator CLSID has a foreign server configuration; it was preserved.".into(),
        );
    }
    if let Some(server) = RegistryKey::existing_path(&format!("{clsid_path}\\LocalServer32"))
        .map_err(|e| e.to_string())?
    {
        if server.get("ServerExecutable").map_err(|e| e.to_string())?.is_some() {
            return Err(
                "The Ode activator has a foreign explicit server executable; it was preserved."
                    .into(),
            );
        }
        if let Some(command) = server.get("").map_err(|e| e.to_string())? &&
            !command.is_empty() &&
            !activation::owned_helper_command(&command)?
        {
            return Err(
                "The Ode activator server command belongs to another owner; it was preserved."
                    .into(),
            );
        }
    }
    // No foreign CLSID values/subkeys are overwritten; this marker makes interrupted setup retryable.
    key.set("OdeOwner", OsStr::new(OWNER)).map_err(|error| error.to_string())?;
    key.remove_if_uncommitted = false;
    let (mut server, _) = RegistryKey::open_path(&format!("{clsid_path}\\LocalServer32"))
        .map_err(|error| error.to_string())?;
    let command = format!("\"{}\"", helper.display());
    server.set("", OsStr::new(&command)).map_err(|error| error.to_string())?;
    server.remove_if_uncommitted = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activator_registration_preserves_foreign_owner_and_updates_owned_helper() {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).unwrap();
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = format!("Software\\Classes\\OdeNotificationTest.{suffix}");
        let (mut key, _) = RegistryKey::open_path(&path).unwrap();
        key.remove_if_uncommitted = false;
        key.set("OdeOwner", OsStr::new("foreign-fixture")).unwrap();
        assert!(register_activator_at(&path, Path::new("C:\\owned\\helper.exe")).is_err());
        assert_eq!(key.get("OdeOwner").unwrap().as_deref(), Some("foreign-fixture"));
        {
            let (child, created) =
                RegistryKey::open_path(&format!("{path}\\LocalServer32")).unwrap();
            assert!(created, "foreign ownership rejection must not create a server subkey");
            drop(child);
        }
        key.set("OdeOwner", OsStr::new(OWNER)).unwrap();
        let helper = activation::helper_path().unwrap();
        register_activator_at(&path, &helper).unwrap();
        register_activator_at(&path, &helper).unwrap();
        let (server, _) = RegistryKey::open_path(&format!("{path}\\LocalServer32")).unwrap();
        assert_eq!(
            server.get("").unwrap().as_deref(),
            Some(format!("\"{}\"", helper.display()).as_str())
        );
        server.set("", OsStr::new("\"C:\\foreign.exe\"")).unwrap();
        assert!(register_activator_at(&path, &helper).is_err());
        assert_eq!(server.get("").unwrap().as_deref(), Some("\"C:\\foreign.exe\""));
        server.set("", OsStr::new(&format!("\"{}\"", helper.display()))).unwrap();
        server.set("ServerExecutable", OsStr::new("C:\\foreign.exe")).unwrap();
        assert!(register_activator_at(&path, &helper).is_err());
        assert_eq!(server.get("ServerExecutable").unwrap().as_deref(), Some("C:\\foreign.exe"));
        let value_name = wide(OsStr::new("ServerExecutable"));
        unsafe {
            windows::Win32::System::Registry::RegDeleteValueW(
                server.raw,
                PCWSTR(value_name.as_ptr()),
            )
        }
        .ok()
        .unwrap();
        key.set("AppID", OsStr::new("{11111111-2222-3333-4444-555555555555}"))
            .unwrap();
        assert!(register_activator_at(&path, &helper).is_err());
        let value_name = wide(OsStr::new("AppID"));
        unsafe {
            windows::Win32::System::Registry::RegDeleteValueW(key.raw, PCWSTR(value_name.as_ptr()))
        }
        .ok()
        .unwrap();
        let (inproc, _) = RegistryKey::open_path(&format!("{path}\\InprocServer32")).unwrap();
        assert!(register_activator_at(&path, &helper).is_err());
        drop(inproc);
        drop(server);
        drop(key);
        let name = wide(OsStr::new(&path));
        unsafe {
            windows::Win32::System::Registry::RegDeleteTreeW(
                HKEY_CURRENT_USER,
                PCWSTR(name.as_ptr()),
            )
        }
        .ok()
        .unwrap();
    }

    #[test]
    fn owned_v1_shortcut_migrates_and_foreign_activator_is_rejected() {
        let _apartment = Apartment::initialize().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Ode fixture.lnk");
        let executable = std::env::current_exe().unwrap();
        // Build the prior v1 shortcut without an activator property.
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.unwrap();
        let name = wide(executable.as_os_str());
        unsafe { link.SetPath(PCWSTR(name.as_ptr())) }.unwrap();
        let properties: IPropertyStore = link.cast().unwrap();
        unsafe {
            properties.SetValue(&APP_ID_KEY, &identity_property().unwrap()).unwrap();
            properties.Commit()
        }
        .unwrap();
        let persist: IPersistFile = link.cast().unwrap();
        let shortcut_name = wide(path.as_os_str());
        unsafe { persist.Save(PCWSTR(shortcut_name.as_ptr()), true) }.unwrap();
        let expected = executable.to_str().unwrap();
        verify_shortcut(&path, expected).unwrap();
        write_shortcut(&path, &executable, true).unwrap();
        verify_shortcut(&path, expected).unwrap();
        let foreign = unsafe { CoTaskMemAlloc(std::mem::size_of::<GUID>()) }.cast::<GUID>();
        unsafe {
            *foreign = GUID::from_u128(0x11111111_2222_3333_4444_555555555555);
        }
        let value = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_CLSID,
                    Anonymous: PROPVARIANT_0_0_0 { puuid: foreign },
                    ..Default::default()
                }),
            },
        };
        unsafe {
            persist
                .Load(PCWSTR(shortcut_name.as_ptr()), windows::Win32::System::Com::STGM_READWRITE)
                .unwrap();
            properties.SetValue(&ACTIVATOR_KEY, &value).unwrap();
            properties.Commit().unwrap();
            persist.Save(PCWSTR(shortcut_name.as_ptr()), true)
        }
        .unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(verify_shortcut(&path, expected).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}

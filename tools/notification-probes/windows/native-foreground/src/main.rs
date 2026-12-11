#![allow(non_snake_case)]
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER,
    CoRegisterClassObject,
    CoRevokeClassObject,
    IClassFactory,
    IClassFactory_Impl,
    REGCLS_MULTIPLEUSE,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::Notifications::{
    INotificationActivationCallback,
    INotificationActivationCallback_Impl,
    NOTIFICATION_USER_INPUT_DATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow,
    GetForegroundWindow,
    GetWindowThreadProcessId,
    IsIconic,
    SC_RESTORE,
    SMTO_ABORTIFHUNG,
    SendMessageTimeoutW,
    SetForegroundWindow,
    WM_SYSCOMMAND,
};
use windows::core::{BOOL, GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, Ref, implement};
pub(crate) struct State {
    pub(crate) done: AtomicBool,
    pub(crate) target: usize,
    pub(crate) app: String,
    pub(crate) clsid: GUID,
    pub(crate) log: Mutex<PathBuf>,
}
impl State {
    pub(crate) fn log(&self, text: &str) {
        let path = self.log.lock().unwrap();
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&*path) {
            let _ = writeln!(file, "pid={} {text}", std::process::id());
        }
    }
}
#[implement(INotificationActivationCallback)]
struct Callback(Arc<State>);
impl INotificationActivationCallback_Impl for Callback_Impl {
    fn Activate(
        &self,
        app: &PCWSTR,
        args: &PCWSTR,
        _: *const NOTIFICATION_USER_INPUT_DATA,
        count: u32,
    ) -> windows::core::Result<()> {
        let app = unsafe { app.to_string() }?;
        let args = unsafe { args.to_string() }?;
        self.0
            .log(&format!("Activate entered app={app} args={args} count={count}"));
        if app == self.0.app && args == "open-message" {
            let target = HWND(self.0.target as *mut c_void);
            let requested = unsafe { SetForegroundWindow(target) }.as_bool();
            let observed = unsafe { GetForegroundWindow() } == target;
            self.0.log(&format!(
                "foreground requested={requested} observed={observed} target={}",
                self.0.target
            ));
            let own = unsafe { AllowSetForegroundWindow(std::process::id()) };
            let after_own = unsafe { SetForegroundWindow(target) }.as_bool();
            let mut pid = 0;
            unsafe {
                GetWindowThreadProcessId(target, Some(&mut pid));
            }
            let grant = unsafe { AllowSetForegroundWindow(pid) };
            let after_host = unsafe { SetForegroundWindow(target) }.as_bool();
            self.0.log(&format!("grantSelf={own:?} requestedAfterSelf={after_own} grantHostPID={pid} result={grant:?} requestedAfterHost={after_host}"));
            if grant.is_ok() && unsafe { IsIconic(target) }.as_bool() {
                let result = unsafe {
                    SendMessageTimeoutW(
                        target,
                        WM_SYSCOMMAND,
                        WPARAM(SC_RESTORE as usize),
                        LPARAM(0),
                        SMTO_ABORTIFHUNG,
                        1000,
                        None,
                    )
                };
                std::thread::sleep(Duration::from_millis(150));
                self.0.log(&format!(
                    "ownThreadRestore result={result:?} foregroundObserved={}",
                    unsafe { GetForegroundWindow() } == target
                ));
            }
            self.0.done.store(true, Ordering::Release);
            let path = self.0.log.lock().unwrap().with_extension("done");
            let _ = std::fs::write(path, b"activated");
        }
        Ok(())
    }
}
#[implement(IClassFactory)]
pub(crate) struct Factory(pub(crate) Arc<State>);
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        output: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        if iid.is_null() || output.is_null() {
            return Err(HRESULT(0x80004003u32 as i32).into());
        }
        unsafe { *output = std::ptr::null_mut() };
        self.0.log(&format!("CreateInstance iid={:?}", unsafe { *iid }));
        if outer.as_ref().is_some() {
            return Err(HRESULT(0x80040110u32 as i32).into());
        }
        let callback: INotificationActivationCallback = Callback(self.0.clone()).into();
        if unsafe { *iid } == self.0.clsid || unsafe { *iid } == IUnknown::IID {
            unsafe { *output = callback.into_raw() };
            Ok(())
        } else {
            unsafe { callback.query(iid, output) }.ok()
        }
    }
    fn LockServer(&self, _: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 5 || !matches!(args[1].as_str(), "--listen" | "--show-only") {
        return Err("--listen HEX32 HWND LOG".into());
    }
    let session = &args[2];
    if session.len() != 32 ||
        !session.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err("invalid session".into());
    }
    let state = Arc::new(State {
        done: AtomicBool::new(false),
        target: args[3].parse()?,
        app: format!("Ode.NotificationProbe.{session}"),
        clsid: GUID::from_u128(u128::from_str_radix(session, 16)?),
        log: Mutex::new(PathBuf::from(&args[4])),
    });
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }?;
    let factory: IClassFactory = Factory(state.clone()).into();
    let cookie = if args[1] == "--listen" {
        Some(unsafe {
            CoRegisterClassObject(&state.clsid, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE)
        }?)
    } else {
        None
    };
    state.log(&format!(
        "registered native={} clsid={:?} cookie={cookie:?}",
        std::env::consts::ARCH,
        state.clsid
    ));
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let notifier =
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(&state.app))?;
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from("<toast duration=\"long\" launch=\"open-message\"><visual><binding template=\"ToastGeneric\"><text>Ode native ARM64 COM probe</text><text>Click this disposable native COM notification</text></binding></visual></toast>"))?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        toast.SetTag(&HSTRING::from("nativecom"))?;
        toast.SetGroup(&HSTRING::from("native-probe"))?;
        notifier.Show(&toast)?;
        state.log("shown");
        let start = Instant::now();
        while !state.done.load(Ordering::Acquire) &&
            start.elapsed() < Duration::from_secs(90) &&
            !(args[1] == "--show-only" &&
                PathBuf::from(&args[4]).with_extension("done").exists())
        {
            std::thread::sleep(Duration::from_millis(25));
        }
        ToastNotificationManager::History()?.RemoveGroupedTagWithId(
            &HSTRING::from("nativecom"),
            &HSTRING::from("native-probe"),
            &HSTRING::from(&state.app),
        )?;
        notifier.Hide(&toast)?;
        Ok(())
    })();
    unsafe {
        if let Some(cookie) = cookie {
            CoRevokeClassObject(cookie)?;
        }
        RoUninitialize()
    };
    state.log("native cleanup completed");
    result
}

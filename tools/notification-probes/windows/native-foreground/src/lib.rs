#![allow(non_snake_case)]
#[allow(dead_code)]
#[path = "main.rs"]
mod probe;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::System::Com::IClassFactory;
use windows::core::{GUID, HRESULT, Interface};
const SESSION: &str = "c4084c3d65e84378bb8c4d388fc7aaf5";
const CLSID: GUID = GUID::from_u128(0xc4084c3d65e84378bb8c4d388fc7aaf5);
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    iid: *const GUID,
    output: *mut *mut c_void,
) -> HRESULT {
    if class.is_null() || iid.is_null() || output.is_null() {
        return HRESULT(0x80004003u32 as i32);
    }
    unsafe { *output = std::ptr::null_mut() };
    if unsafe { *class } != CLSID {
        return HRESULT(0x80040111u32 as i32);
    }
    static STATE: OnceLock<Arc<probe::State>> = OnceLock::new();
    let state = STATE
        .get_or_init(|| {
            Arc::new(probe::State {
                done: AtomicBool::new(false),
                target: 1180886,
                app: format!("Ode.NotificationProbe.{SESSION}"),
                clsid: CLSID,
                log: Mutex::new(PathBuf::from(r"C:\ode\target\native-inproc-com.log")),
            })
        })
        .clone();
    state.log(&format!(
        "DllGetClassObject host={:?} iid={:?} native={}",
        std::env::current_exe(),
        unsafe { *iid },
        std::env::consts::ARCH
    ));
    let factory: IClassFactory = probe::Factory(state).into();
    unsafe { factory.query(iid, output) }
}
// Firefox's real server also exports only DllGetClassObject; the surrogate owns lifetime.

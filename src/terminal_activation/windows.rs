//! Use the attached console's verified owner chain, never titles or foreground guessing.
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Console::GetConsoleWindow;
use windows::Win32::System::Threading::{
    OpenProcess,
    PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT,
    GA_ROOTOWNER,
    GetAncestor,
    GetClassNameW,
    GetForegroundWindow,
    GetWindowThreadProcessId,
    IsIconic,
    IsWindow,
    IsWindowVisible,
    SW_RESTORE,
    SetForegroundWindow,
    ShowWindowAsync,
};
use windows::core::PWSTR;

use super::Outcome;

#[derive(Clone)]
pub(super) struct Target {
    // Integer storage keeps this captured identity Send/Sync without retaining a foreign HWND.
    console: usize,
    class: String,
}

impl Target {
    pub(super) fn capture() -> Self {
        let console = unsafe { GetConsoleWindow() };
        Self {
            console: console.0 as usize,
            class: window_class(console),
        }
    }

    pub(super) async fn request(&self, _token: Option<&str>) -> Outcome {
        let console = HWND(self.console as *mut core::ffi::c_void);
        // The current console association must still identify the captured session.
        if self.console == 0 ||
            unsafe { GetConsoleWindow() } != console ||
            !unsafe { IsWindow(Some(console)) }.as_bool() ||
            window_class(console) != self.class
        {
            return Outcome::Unsupported("The originating console is no longer attached.".into());
        }
        let (window, exact) = if self.class == "ConsoleWindowClass" &&
            unsafe { GetAncestor(console, GA_ROOT) } == console
        {
            (console, true)
        } else if self.class == "PseudoConsoleWindow" {
            // Windows Terminal explicitly reparents ConPTY's pseudo window to its hosting HWND.
            // GA_ROOT alone returns the pseudo window; GA_ROOTOWNER follows its native owner.
            let host = unsafe { GetAncestor(console, GA_ROOTOWNER) };
            if host == console ||
                host.0.is_null() ||
                window_class(host) != "CASCADIA_HOSTING_WINDOW_CLASS" ||
                !is_windows_terminal(host)
            {
                return Outcome::Unsupported(
                    "The pseudoconsole has no verifiable Windows Terminal owner.".into(),
                );
            }
            if unsafe { GetAncestor(console, GA_ROOTOWNER) } != host {
                return Outcome::Failed(
                    "The terminal moved while activation was being resolved.".into(),
                );
            }
            // This identifies the exact host window even after tab tear-out. It does not select
            // an inactive tab: there is no WT_SESSION-to-tab public activation primitive.
            (host, false)
        } else {
            return Outcome::Unsupported("The attached console host is not supported.".into());
        };
        if !unsafe { IsWindowVisible(window) }.as_bool() {
            return Outcome::Unsupported("The verified terminal window is not displayed.".into());
        }
        if unsafe { IsIconic(window) }.as_bool() &&
            !unsafe { ShowWindowAsync(window, SW_RESTORE) }.as_bool()
        {
            return Outcome::Failed("Windows could not restore the terminal window.".into());
        }
        if !unsafe { SetForegroundWindow(window) }.as_bool() {
            return Outcome::Denied("Windows declined the foreground request.".into());
        }
        tracing::info!(
            terminal_hwnd = self.console,
            host_hwnd = window.0 as usize,
            foreground_observed = unsafe { GetForegroundWindow() } == window,
            exact_session = exact,
            "Requested originating Windows terminal"
        );
        if exact {
            Outcome::ExactSessionRequested
        } else {
            Outcome::HostRequested
        }
    }
}

fn window_class(window: HWND) -> String {
    if window.0.is_null() {
        return String::new();
    }
    let mut text = [0; 128];
    let length = unsafe { GetClassNameW(window, &mut text) }.max(0) as usize;
    String::from_utf16_lossy(&text[..length])
}

fn is_windows_terminal(window: HWND) -> bool {
    let mut process = 0;
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
    }
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) })
    else {
        return false;
    };
    let mut path = [0_u16; 32768];
    let mut length = path.len() as u32;
    let result = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut length,
        )
    };
    let _ = unsafe { CloseHandle(handle) };
    if result.is_err() {
        return false;
    }
    let path = String::from_utf16_lossy(&path[..length as usize]);
    path.rsplit(['\\', '/'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("WindowsTerminal.exe"))
}

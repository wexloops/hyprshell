//! Small Win32 helpers: show, hide and raise the shell window.

use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub fn hwnd(window: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

#[cfg(windows)]
pub fn show(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow};
    unsafe {
        // SW_SHOW leaves a minimized window minimized.
        ShowWindow(hwnd as _, if IsIconic(hwnd as _) != 0 { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(hwnd as _);
    }
}

#[cfg(windows)]
pub fn is_minimized(hwnd: isize) -> bool {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(hwnd as _) != 0 }
}
#[cfg(not(windows))]
pub fn is_minimized(_: isize) -> bool {
    false
}

#[cfg(windows)]
pub fn hide(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    unsafe {
        ShowWindow(hwnd as _, SW_HIDE);
    }
}

#[cfg(windows)]
pub fn is_visible(hwnd: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
    unsafe { IsWindowVisible(hwnd as _) != 0 }
}

#[cfg(not(windows))]
pub fn show(_: isize) {}
#[cfg(not(windows))]
pub fn hide(_: isize) {}
#[cfg(not(windows))]
pub fn is_visible(_: isize) -> bool {
    true
}
// ---------------------------------------------------------------- shell layer
//
// The shell is a desktop: it lives at the bottom of the window stack so tiled apps and
// their dialogs stay visible above it. It rises only to draw over them (launcher, drag
// targets), either to the very top or just below one window.

use std::sync::atomic::{AtomicIsize, Ordering};

/// -1 = free, 1 = pinned to bottom (HWND_BOTTOM), 0 = top, anything else = just below that hwnd.
static LAYER: AtomicIsize = AtomicIsize::new(-1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Free,
    Bottom,
    Top,
    Below(isize),
}

#[cfg(windows)]
unsafe extern "system" fn subclass_proc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
    _id: usize,
    _data: usize,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::Shell::DefSubclassProc;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BOTTOM, HWND_TOP, SC_MINIMIZE, SWP_NOZORDER, WINDOWPOS, WM_SYSCOMMAND, WM_WINDOWPOSCHANGING,
    };
    // Win+M, Win+D and "minimize all" ask every window to minimize; the desktop stays put.
    if msg == WM_SYSCOMMAND && (wparam & 0xFFF0) == SC_MINIMIZE as usize {
        return 0;
    }
    if msg == WM_WINDOWPOSCHANGING && lparam != 0 {
        let layer = LAYER.load(Ordering::Relaxed);
        if layer != -1 {
            let wp = unsafe { &mut *(lparam as *mut WINDOWPOS) };
            if wp.flags & SWP_NOZORDER == 0 {
                wp.hwndInsertAfter = match layer {
                    1 => HWND_BOTTOM,
                    0 => HWND_TOP,
                    h => h as _,
                };
            }
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

#[cfg(windows)]
pub fn install_layer(hwnd: isize) {
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;
    unsafe {
        SetWindowSubclass(hwnd as _, Some(subclass_proc), 0x4847, 0);
    }
}

#[cfg(windows)]
pub fn set_layer(hwnd: isize, layer: Layer) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BOTTOM, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
    };
    let v = match layer {
        Layer::Free => -1,
        Layer::Bottom => 1,
        Layer::Top => 0,
        Layer::Below(h) => h,
    };
    if LAYER.swap(v, Ordering::Relaxed) == v {
        return;
    }
    let after = match layer {
        Layer::Free => return,
        Layer::Bottom => HWND_BOTTOM,
        Layer::Top => HWND_TOP,
        Layer::Below(h) => h as _,
    };
    unsafe {
        SetWindowPos(hwnd as _, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

#[cfg(not(windows))]
pub fn install_layer(_: isize) {}
#[cfg(not(windows))]
pub fn set_layer(_: isize, _: Layer) {}

// ---------------------------------------------------------------- Windows taskbar
//
// In shell mode the taskbar on the shell's monitor is hidden. Every exit path (quit,
// window close, panic, next launch) shows it again.

static HIDDEN_TRAYS: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());

#[cfg(windows)]
fn trays() -> Vec<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowExW;
    let mut out = vec![];
    for class in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
        let wide: Vec<u16> = class.encode_utf16().chain(Some(0)).collect();
        let mut h: windows_sys::Win32::Foundation::HWND = std::ptr::null_mut();
        loop {
            h = unsafe { FindWindowExW(std::ptr::null_mut(), h, wide.as_ptr(), std::ptr::null()) };
            if h.is_null() {
                break;
            }
            out.push(h as isize);
        }
    }
    out
}

/// Hide every taskbar that overlaps the given physical rect (x, y, w, h).
#[cfg(windows)]
pub fn hide_taskbars_on(r: (i32, i32, i32, i32)) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SW_HIDE, ShowWindow};
    for t in trays() {
        let (x, y, w, h) = crate::winmgr::window_rect(t);
        let overlaps = x < r.0 + r.2 && x + w > r.0 && y < r.1 + r.3 && y + h > r.1;
        if overlaps && unsafe { IsWindowVisible(t as _) } != 0 {
            unsafe { ShowWindow(t as _, SW_HIDE) };
            if let Ok(mut v) = HIDDEN_TRAYS.lock() {
                if !v.contains(&t) {
                    v.push(t);
                }
            }
        }
    }
}

/// Show every taskbar again (the ones we hid, and any left hidden by an earlier crash).
#[cfg(windows)]
pub fn show_taskbars() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_SHOWNA, ShowWindow};
    for t in trays() {
        unsafe { ShowWindow(t as _, SW_SHOWNA) };
    }
    if let Ok(mut v) = HIDDEN_TRAYS.lock() {
        v.clear();
    }
}

#[cfg(not(windows))]
pub fn hide_taskbars_on(_: (i32, i32, i32, i32)) {}
#[cfg(not(windows))]
pub fn show_taskbars() {}

// ---------------------------------------------------------------- terminal host cleanup

/// Terminal hosts (OpenConsole/conhost) and their shells go into a job that is killed when
/// this process ends, however it ends. Orphaned hosts otherwise spin a CPU core forever.
/// Only those processes join: apps launched from the shell stay independent.
#[cfg(windows)]
pub fn bind_terminal_processes(extra_pid: Option<u32>) {
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    static JOB: OnceLock<isize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let j = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if j.is_null() {
            return 0;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            j,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        j as isize
    });
    if job == 0 {
        return;
    }
    let me = unsafe { GetCurrentProcessId() };
    let mut pids: Vec<u32> = extra_pid.into_iter().collect();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap != INVALID_HANDLE_VALUE {
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e) != 0;
            while ok {
                if e.th32ParentProcessID == me {
                    let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                    let name = String::from_utf16_lossy(&e.szExeFile[..len]).to_ascii_lowercase();
                    if name == "openconsole.exe" || name == "conhost.exe" {
                        pids.push(e.th32ProcessID);
                    }
                }
                ok = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
        }
        for pid in pids {
            let h = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if !h.is_null() {
                AssignProcessToJobObject(job as _, h);
                CloseHandle(h);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn bind_terminal_processes(_: Option<u32>) {}

// ---------------------------------------------------------------- start with Windows
//
// A value under HKCU\...\Run: per user, no admin rights, and visible in Task Manager's
// Startup tab, where it can also be switched off.

pub const AUTOSTART_NAME: &str = "HYPRSHELL";
/// The name earlier builds registered under.
pub const OLD_AUTOSTART_NAME: &str = "HYPRGRPH Shell";

#[cfg(windows)]
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The command Windows runs at sign-in under `name`, if there is one.
#[cfg(windows)]
pub fn autostart_command(name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let (key, val) = (wide(RUN_KEY), wide(name));
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut _, &mut len)
    };
    if r != 0 {
        return None;
    }
    let n = (len as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// Add or remove the sign-in entry `name`, pointing at `exe`. True when it worked.
#[cfg(windows)]
pub fn set_autostart(name: &str, exe: Option<&std::path::Path>) -> bool {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    };
    let (key, val) = (wide(RUN_KEY), wide(name));
    unsafe {
        let mut h: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_SET_VALUE, &mut h) != 0 {
            return false;
        }
        let r = match exe {
            Some(p) => {
                // Quoted: the path has spaces.
                let cmd = wide(&format!("\"{}\"", p.display()));
                RegSetValueExW(h, val.as_ptr(), 0, REG_SZ, cmd.as_ptr() as *const u8, (cmd.len() * 2) as u32)
            }
            None => match RegDeleteValueW(h, val.as_ptr()) {
                2 => 0, // already gone
                r => r,
            },
        };
        RegCloseKey(h);
        r == 0
    }
}

#[cfg(not(windows))]
pub fn autostart_command(_: &str) -> Option<String> {
    None
}
#[cfg(not(windows))]
pub fn set_autostart(_: &str, _: Option<&std::path::Path>) -> bool {
    false
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn autostart_round_trip() {
        // A throwaway name, so the real entry (if any) is never touched.
        let name = format!("HYPRGRPH Shell test {}", std::process::id());
        assert_eq!(autostart_command(&name), None);
        let exe = std::path::Path::new(r"C:\Some Folder\hyprshell.exe");
        assert!(set_autostart(&name, Some(exe)));
        assert_eq!(autostart_command(&name).as_deref(), Some("\"C:\\Some Folder\\hyprshell.exe\""));
        assert!(set_autostart(&name, None));
        assert_eq!(autostart_command(&name), None);
        // Removing what isn't there is fine.
        assert!(set_autostart(&name, None));
    }
}

/// Write a file only this user, administrators and the system can open. Files in %LOCALAPPDATA%
/// inherit the folder's permissions, and other programs (sandboxes, for one) add readers there;
/// a control token must not be readable that way.
#[cfg(windows)]
pub fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_READ};
    let last = std::io::Error::last_os_error;
    // The permissions apply when the file is created, so an old one has to go first.
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    // Protected (nothing inherited): full access for the system, administrators and the owner.
    let sddl: Vec<u16> = "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;OW)\0".encode_utf16().collect();
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut file = unsafe {
        let mut sd = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 {
            return Err(last());
        }
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
        let h = CreateFileW(wide.as_ptr(), FILE_GENERIC_WRITE, FILE_SHARE_READ, &sa, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, std::ptr::null_mut());
        let err = last();
        LocalFree(sd as _);
        if h == INVALID_HANDLE_VALUE {
            return Err(err);
        }
        std::fs::File::from_raw_handle(h as _)
    };
    file.write_all(text.as_bytes())
}

#[cfg(not(windows))]
pub fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    std::fs::write(path, text)
}

//! Real Windows app windows as tiles.
//!
//! The shell never reparents another process's window. It moves and resizes the
//! window into a tile slot, keeps it above the shell surface, hides it when its
//! tile is off screen, and puts it back exactly as it was when released.

#![allow(clippy::missing_safety_doc)]

use std::sync::{Mutex, OnceLock, mpsc};

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, SelectObject,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows_sys::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub type Hwnd = isize;

// ---------------------------------------------------------------- events

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinEvent {
    Foreground(Hwnd),
    Shown(Hwnd),
    Destroyed(Hwnd),
    MoveSizeStart(Hwnd),
    MoveSizeEnd(Hwnd),
    MinimizeStart(Hwnd),
}

static EVENTS: OnceLock<Mutex<mpsc::Sender<WinEvent>>> = OnceLock::new();

unsafe extern "system" fn hook_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if hwnd.is_null() || id_object != OBJID_WINDOW || id_child != CHILDID_SELF as i32 {
        return;
    }
    let h = hwnd as Hwnd;
    let ev = match event {
        EVENT_SYSTEM_FOREGROUND => WinEvent::Foreground(h),
        EVENT_OBJECT_SHOW => WinEvent::Shown(h),
        EVENT_OBJECT_DESTROY => WinEvent::Destroyed(h),
        EVENT_SYSTEM_MOVESIZESTART => WinEvent::MoveSizeStart(h),
        EVENT_SYSTEM_MOVESIZEEND => WinEvent::MoveSizeEnd(h),
        EVENT_SYSTEM_MINIMIZESTART => WinEvent::MinimizeStart(h),
        _ => return,
    };
    if let Some(tx) = EVENTS.get() {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(ev);
        }
    }
}

/// Install the WinEvent hooks. Must be called on a thread that pumps messages (the UI thread).
pub fn install_hooks() -> mpsc::Receiver<WinEvent> {
    let (tx, rx) = mpsc::channel();
    let _ = EVENTS.set(Mutex::new(tx));
    let ranges = [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZESTART),
        (EVENT_OBJECT_DESTROY, EVENT_OBJECT_SHOW),
    ];
    for (a, b) in ranges {
        unsafe {
            SetWinEventHook(a, b, std::ptr::null_mut(), Some(hook_proc), 0, 0, WINEVENT_OUTOFCONTEXT);
        }
    }
    rx
}

// ---------------------------------------------------------------- queries

pub fn is_window(h: Hwnd) -> bool {
    unsafe { IsWindow(h as HWND) != 0 }
}

pub fn is_minimized(h: Hwnd) -> bool {
    unsafe { IsIconic(h as HWND) != 0 }
}

/// Shown by its app (not hidden with SW_HIDE). Minimized windows count as shown.
pub fn is_shown(h: Hwnd) -> bool {
    unsafe { IsWindowVisible(h as HWND) != 0 }
}

/// The full rect (x, y, w, h) of the monitor a window is on.
pub fn monitor_rect(h: Hwnd) -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    unsafe {
        let mon = MonitorFromWindow(h as HWND, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if mon.is_null() || GetMonitorInfoW(mon, &mut mi) == 0 {
            return None;
        }
        let r = mi.rcMonitor;
        Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
    }
}

/// Move and size a window to a rect (x, y, w, h) without activating it or changing the stack.
pub fn move_to(h: Hwnd, r: (i32, i32, i32, i32)) {
    unsafe {
        SetWindowPos(h as HWND, std::ptr::null_mut(), r.0, r.1, r.2, r.3, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
    }
}

pub fn title(h: Hwnd) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(h as HWND, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub(crate) fn class_name(h: Hwnd) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h as HWND, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn pid(h: Hwnd) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h as HWND, &mut pid) };
    pid
}

pub fn exe_path(h: Hwnd) -> Option<String> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid(h));
        if p.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(p);
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}


fn cloaked(h: Hwnd) -> bool {
    let mut v: u32 = 0;
    let r = unsafe {
        DwmGetWindowAttribute(h as HWND, DWMWA_CLOAKED as u32, &mut v as *mut u32 as *mut _, 4)
    };
    r == 0 && v != 0
}

/// Windows that show up in Alt+Tab: visible, top level, unowned, captioned, not tool windows.
pub fn is_app_window(h: Hwnd, own_pid: u32) -> bool {
    unsafe {
        let hw = h as HWND;
        if IsWindowVisible(hw) == 0 || GetAncestor(hw, GA_ROOT) != hw || pid(h) == own_pid {
            return false;
        }
        if !GetWindow(hw, GW_OWNER).is_null() {
            return false;
        }
        let ex = GetWindowLongPtrW(hw, GWL_EXSTYLE) as u32;
        let st = GetWindowLongPtrW(hw, GWL_STYLE) as u32;
        if ex & WS_EX_TOOLWINDOW != 0 || ex & WS_EX_NOACTIVATE != 0 {
            return false;
        }
        if st & WS_CAPTION != WS_CAPTION && ex & WS_EX_APPWINDOW == 0 {
            return false;
        }
        if cloaked(h) || title(h).is_empty() {
            return false;
        }
        let cls = class_name(h);
        !matches!(cls.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
    }
}

/// A dialog or prompt worth showing: visible, top-level, titled, not a tooltip or menu.
pub fn is_dialog(h: Hwnd, own_pid: u32) -> bool {
    unsafe {
        let hw = h as HWND;
        if IsWindowVisible(hw) == 0 || GetAncestor(hw, GA_ROOT) != hw || pid(h) == own_pid {
            return false;
        }
        let ex = GetWindowLongPtrW(hw, GWL_EXSTYLE) as u32;
        let st = GetWindowLongPtrW(hw, GWL_STYLE) as u32;
        if ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 {
            return false;
        }
        (st & WS_CAPTION == WS_CAPTION || class_name(h) == "#32770") && !auto_tileable(h) || !GetWindow(hw, GW_OWNER).is_null() && st & WS_CAPTION == WS_CAPTION
    }
}

/// The top-level window that owns `h`, if any.
pub fn owner(h: Hwnd) -> Option<Hwnd> {
    let o = unsafe { GetWindow(h as HWND, GW_OWNER) };
    (!o.is_null()).then(|| unsafe { GetAncestor(o, GA_ROOT) } as Hwnd)
}

/// Move a window (keeping its size) so its center sits at (cx, cy), in screen pixels.
pub fn center_at(h: Hwnd, cx: i32, cy: i32) {
    let (_, _, w, hh) = window_rect(h);
    unsafe {
        SetWindowPos(h as HWND, HWND_TOP, cx - w / 2, cy - hh / 2, 0, 0, SWP_NOSIZE | SWP_ASYNCWINDOWPOS);
    }
}

/// Windows the shell may tile on its own. Dialogs, alerts, always-on-top prompts and fixed-size
/// windows stay floating above the tiles (they can still be dragged in by hand).
pub fn auto_tileable(h: Hwnd) -> bool {
    unsafe {
        let hw = h as HWND;
        let ex = GetWindowLongPtrW(hw, GWL_EXSTYLE) as u32;
        let st = GetWindowLongPtrW(hw, GWL_STYLE) as u32;
        if ex & (WS_EX_TOPMOST | WS_EX_DLGMODALFRAME) != 0 {
            return false;
        }
        if st & WS_THICKFRAME == 0 {
            return false;
        }
    }
    let cls = class_name(h);
    if matches!(cls.as_str(), "#32770" | "Credential Dialog Xaml Host" | "Windows.UI.Core.CoreWindow" | "OperationStatusWindow") {
        return false;
    }
    // System prompts (consent, credentials, security alerts).
    let exe = exe_path(h).map(|e| e.to_lowercase()).unwrap_or_default();
    !["\\consent.exe", "\\credentialuibroker.exe", "\\securityhealthhost.exe", "\\lockapp.exe", "\\pickerhost.exe"]
        .iter()
        .any(|s| exe.ends_with(s))
}

pub fn app_windows(own_pid: u32) -> Vec<Hwnd> {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> i32 {
        let v = unsafe { &mut *(lp as *mut Vec<Hwnd>) };
        v.push(h as Hwnd);
        1
    }
    let mut all: Vec<Hwnd> = Vec::new();
    unsafe { EnumWindows(Some(cb), &mut all as *mut _ as LPARAM) };
    all.into_iter().filter(|h| is_app_window(*h, own_pid)).collect()
}

pub fn left_button_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    unsafe { (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0 }
}

pub fn cursor() -> (i32, i32) {
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    (p.x, p.y)
}

pub fn window_rect(h: Hwnd) -> (i32, i32, i32, i32) {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetWindowRect(h as HWND, &mut r) };
    (r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// The rect you actually see (DWM frame bounds), falling back to the window rect.
pub fn visible_rect(h: Hwnd) -> (i32, i32, i32, i32) {
    let mut fr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let ok = unsafe {
        DwmGetWindowAttribute(
            h as HWND,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut fr as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        ) == 0
    };
    if !ok {
        return window_rect(h);
    }
    (fr.left, fr.top, fr.right - fr.left, fr.bottom - fr.top)
}

/// Invisible resize borders: how far the window rect extends past what you see.
fn frame_insets(h: Hwnd) -> (i32, i32, i32, i32) {
    let mut wr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut fr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe {
        GetWindowRect(h as HWND, &mut wr);
        if DwmGetWindowAttribute(
            h as HWND,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut fr as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        ) != 0
        {
            return (0, 0, 0, 0);
        }
    }
    (fr.left - wr.left, fr.top - wr.top, wr.right - fr.right, wr.bottom - fr.bottom)
}

// ---------------------------------------------------------------- control

#[derive(Clone, Copy, Debug)]
pub struct Saved {
    rect: (i32, i32, i32, i32),
    maximized: bool,
}

/// Remember how a window looked before the shell took it.
pub fn save(h: Hwnd) -> Saved {
    unsafe {
        let hw = h as HWND;
        let maximized = IsZoomed(hw) != 0;
        // A minimized window reports a parking spot far off screen, a maximized one the whole
        // monitor: ask where it sits when restored instead, so that is where it goes back.
        if maximized || IsIconic(hw) != 0 {
            let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
            wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
            if GetWindowPlacement(hw, &mut wp) != 0 {
                let r = wp.rcNormalPosition;
                if r.right > r.left && r.bottom > r.top {
                    let maximized = maximized || (wp.flags & WPF_RESTORETOMAXIMIZED) != 0;
                    return Saved { rect: (r.left, r.top, r.right - r.left, r.bottom - r.top), maximized };
                }
            }
        }
        Saved { rect: window_rect(h), maximized }
    }
}

pub fn prepare(h: Hwnd) {
    unsafe {
        let hw = h as HWND;
        if IsIconic(hw) != 0 || IsZoomed(hw) != 0 {
            ShowWindowAsync(hw, SW_RESTORE);
        }
    }
}

/// Put the visible frame of `h` exactly on the physical-pixel rect. Returns false if Windows refused
/// (usually an elevated app).
pub fn place(h: Hwnd, x: i32, y: i32, w: i32, h_: i32) -> bool {
    let (l, t, r, b) = frame_insets(h);
    unsafe {
        let hw = h as HWND;
        if IsZoomed(hw) != 0 {
            ShowWindowAsync(hw, SW_RESTORE);
        }
        SetWindowPos(
            hw,
            std::ptr::null_mut(),
            x - l,
            y - t,
            w + l + r,
            h_ + t + b,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
        ) != 0
    }
}

// ---------------------------------------------------------------- crash safety net

static MANAGED: parking_lot::Mutex<Vec<(Hwnd, Saved)>> = parking_lot::Mutex::new(Vec::new());

/// Track a window the shell took, so a crash can still hand it back.
pub fn remember_managed(h: Hwnd, s: Saved) {
    let mut m = MANAGED.lock();
    m.retain(|(x, _)| *x != h);
    m.push((h, s));
    persist(&m);
}

pub fn forget_managed(h: Hwnd) {
    let mut m = MANAGED.lock();
    m.retain(|(x, _)| *x != h);
    persist(&m);
}

/// Set once by the real shell (not test windows): the list of held windows is also kept on disk,
/// so the next start can hand them back after a hard kill (Task Manager, power loss of the GPU
/// driver) that no panic hook sees.
static PERSIST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn managed_file() -> Option<std::path::PathBuf> {
    crate::apps::data_dir().map(|d| d.join("managed.json"))
}

fn window_pid(h: Hwnd) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h as HWND, &mut pid) };
    pid
}

fn persist(m: &[(Hwnd, Saved)]) {
    if !PERSIST.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Some(path) = managed_file() else { return };
    if m.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let rows: Vec<serde_json::Value> = m
        .iter()
        .map(|(h, s)| serde_json::json!({ "hwnd": h, "pid": window_pid(*h), "rect": [s.rect.0, s.rect.1, s.rect.2, s.rect.3], "maximized": s.maximized }))
        .collect();
    let _ = std::fs::write(path, serde_json::Value::Array(rows).to_string());
}

/// Parse a saved list of held windows: (hwnd, pid, how it looked).
pub(crate) fn parse_managed(text: &str) -> Vec<(Hwnd, u32, Saved)> {
    let Ok(serde_json::Value::Array(rows)) = serde_json::from_str::<serde_json::Value>(text) else { return vec![] };
    rows.iter()
        .filter_map(|r| {
            let rect = r.get("rect")?.as_array()?;
            let n = |i: usize| rect.get(i).and_then(|v| v.as_i64()).map(|v| v as i32);
            let (w, h) = (n(2)?, n(3)?);
            if w <= 0 || h <= 0 {
                return None;
            }
            Some((
                r.get("hwnd")?.as_i64()? as Hwnd,
                r.get("pid")?.as_u64()? as u32,
                Saved { rect: (n(0)?, n(1)?, w, h), maximized: r.get("maximized").and_then(|v| v.as_bool()).unwrap_or(false) },
            ))
        })
        .collect()
}

/// Start of a real shell run: windows a previous run still held when it died go back where they
/// were, visible and uncut. Returns how many. Then starts keeping this run's list on disk.
pub fn recover_from_last_run() -> usize {
    let mut n = 0;
    if let Some(path) = managed_file() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            for (h, pid, s) in parse_managed(&text) {
                // Handles get reused: only touch a window that still belongs to the same process.
                if is_window(h) && window_pid(h) == pid {
                    restore(h, s);
                    n += 1;
                }
            }
            let _ = std::fs::remove_file(&path);
        }
    }
    PERSIST.store(true, std::sync::atomic::Ordering::Relaxed);
    n
}

/// Panic path: every window the shell still holds goes back where it was, visible and uncut.
pub fn restore_all_managed() {
    if let Some(m) = MANAGED.try_lock() {
        for (h, s) in m.iter() {
            if is_window(*h) {
                restore(*h, *s);
            }
        }
    }
}

/// Cut a window that can't shrink down to the visible slot (screen rect), so it never covers its
/// neighbors. Clicks outside the slot fall through to whatever is there.
pub fn clip_to(h: Hwnd, slot: [i32; 4]) {
    use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};
    let (wx, wy, _, _) = window_rect(h);
    let (l, t) = (slot[0] - wx, slot[1] - wy);
    unsafe {
        let rgn = CreateRectRgn(l, t, l + slot[2], t + slot[3]);
        if !rgn.is_null() {
            // The system owns the region after this call.
            SetWindowRgn(h as HWND, rgn, 1);
        }
    }
}

pub fn unclip(h: Hwnd) {
    use windows_sys::Win32::Graphics::Gdi::SetWindowRgn;
    unsafe {
        SetWindowRgn(h as HWND, std::ptr::null_mut(), 1);
    }
}

pub fn restore(h: Hwnd, s: Saved) {
    unclip(h);
    unsafe {
        let hw = h as HWND;
        ShowWindowAsync(hw, SW_SHOWNOACTIVATE);
        let (x, y, w, hh) = s.rect;
        SetWindowPos(hw, std::ptr::null_mut(), x, y, w, hh, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
        if s.maximized {
            ShowWindowAsync(hw, SW_MAXIMIZE);
        }
    }
}

pub fn saved_center_in(s: &Saved, r: (i32, i32, i32, i32)) -> bool {
    let (x, y, w, h) = s.rect;
    let (cx, cy) = (x + w / 2, y + h / 2);
    cx >= r.0 && cx < r.0 + r.2 && cy >= r.1 && cy < r.1 + r.3
}

pub fn minimize(h: Hwnd) {
    unsafe {
        ShowWindowAsync(h as HWND, SW_MINIMIZE);
    }
}

pub fn set_visible(h: Hwnd, on: bool) {
    unsafe {
        ShowWindowAsync(h as HWND, if on { SW_SHOWNOACTIVATE } else { SW_HIDE });
    }
}

pub fn raise_no_activate(h: Hwnd) {
    unsafe {
        SetWindowPos(
            h as HWND,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
        );
    }
}

pub fn activate(h: Hwnd) {
    unsafe {
        SetForegroundWindow(h as HWND);
    }
}

/// End the process that owns `h` immediately. Refuses Explorer and this shell.
pub fn force_quit(h: Hwnd) -> bool {
    use windows_sys::Win32::System::Threading::{GetCurrentProcessId, PROCESS_TERMINATE, TerminateProcess};
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h as HWND, &mut pid) };
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return false;
    }
    if exe_path(h).is_some_and(|e| e.to_lowercase().ends_with("\\explorer.exe")) {
        return false;
    }
    unsafe {
        let p = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if p.is_null() {
            return false;
        }
        let ok = TerminateProcess(p, 1) != 0;
        CloseHandle(p);
        ok
    }
}

pub fn close(h: Hwnd) {
    unsafe {
        PostMessageW(h as HWND, WM_CLOSE, 0, 0);
    }
}

pub fn launch(path: &str) -> bool {
    launch_args(path, "")
}

pub fn launch_args(path: &str, args: &str) -> bool {
    launch_on(path, args, None)
}

/// Launch on the monitor that holds `near`, so the app opens where it will be tiled (no move
/// across monitors, no rescale for a different DPI).
pub fn launch_on(path: &str, args: &str, near: Option<Hwnd>) -> bool {
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    use windows_sys::Win32::UI::Shell::{SEE_MASK_HMONITOR, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let wargs: Vec<u16> = args.encode_utf16().chain(Some(0)).collect();
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = wide.as_ptr();
        info.lpParameters = if args.is_empty() { std::ptr::null() } else { wargs.as_ptr() };
        info.nShow = SW_SHOWNORMAL;
        if let Some(h) = near {
            let mon = MonitorFromWindow(h as HWND, MONITOR_DEFAULTTONEAREST);
            if !mon.is_null() {
                info.fMask |= SEE_MASK_HMONITOR;
                info.Anonymous.hMonitor = mon as _;
            }
        }
        ShellExecuteExW(&mut info) != 0
    }
}

/// True when the window's process runs as administrator and this one doesn't: Windows then
/// refuses to let us move or resize it.
pub fn out_of_reach(h: Hwnd) -> bool {
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe fn elevated(proc_: windows_sys::Win32::Foundation::HANDLE) -> Option<bool> {
        unsafe {
            let mut tok = std::ptr::null_mut();
            if OpenProcessToken(proc_, TOKEN_QUERY, &mut tok) == 0 {
                return None;
            }
            let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut len = 0u32;
            let ok = GetTokenInformation(tok, TokenElevation, &mut e as *mut _ as *mut _, std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len) != 0;
            CloseHandle(tok);
            ok.then_some(e.TokenIsElevated != 0)
        }
    }
    unsafe {
        if elevated(GetCurrentProcess()) == Some(true) {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(h as HWND, &mut pid);
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return false;
        }
        let r = elevated(p);
        CloseHandle(p);
        r == Some(true)
    }
}

// ---------------------------------------------------------------- icons

/// A square BGRA icon, ready for gpui's RenderImage.
pub struct IconPixels {
    pub size: u32,
    pub bgra: Vec<u8>,
}

unsafe fn hicon_to_pixels(icon: HICON, size: u32) -> Option<IconPixels> {
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bmp);
        DrawIconEx(dc, 0, 0, icon, size as i32, size as i32, 0, std::ptr::null_mut(), DI_NORMAL);
        let n = (size * size * 4) as usize;
        let mut bgra = std::slice::from_raw_parts(bits as *const u8, n).to_vec();
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
        // Old-style icons carry no alpha: treat drawn pixels as opaque.
        if bgra.chunks_exact(4).all(|p| p[3] == 0) {
            for p in bgra.chunks_exact_mut(4) {
                if p[0] != 0 || p[1] != 0 || p[2] != 0 {
                    p[3] = 255;
                }
            }
        }
        Some(IconPixels { size, bgra })
    }
}

/// High resolution icon from an executable (any size, via PrivateExtractIconsW).
pub fn exe_icon(path: &str, size: u32) -> Option<IconPixels> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let mut icon: HICON = std::ptr::null_mut();
    let mut id = 0u32;
    unsafe {
        let n = PrivateExtractIconsW(wide.as_ptr(), 0, size as i32, size as i32, &mut icon, &mut id, 1, 0);
        if n == 0 || icon.is_null() {
            return None;
        }
        let px = hicon_to_pixels(icon, size);
        DestroyIcon(icon);
        px
    }
}

/// The shell's icon for a file type, by extension only (no file needed).
pub fn ext_icon(ext: &str) -> Option<IconPixels> {
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
    use windows_sys::Win32::UI::Shell::SHGFI_USEFILEATTRIBUTES;
    let name = format!("x.{ext}");
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut info: SHFILEINFOW = std::mem::zeroed();
        let r = SHGetFileInfoW(
            wide.as_ptr(),
            FILE_ATTRIBUTE_NORMAL,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
        );
        if r == 0 || info.hIcon.is_null() {
            return None;
        }
        let px = hicon_to_pixels(info.hIcon, 32);
        DestroyIcon(info.hIcon);
        px
    }
}

/// Icon for any file, including .lnk shortcuts (32 px from the shell).
pub fn file_icon(path: &str) -> Option<IconPixels> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut info: SHFILEINFOW = std::mem::zeroed();
        let r = SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if r == 0 || info.hIcon.is_null() {
            return None;
        }
        let px = hicon_to_pixels(info.hIcon, 32);
        DestroyIcon(info.hIcon);
        px
    }
}

pub fn window_icon(h: Hwnd, size: u32) -> Option<IconPixels> {
    if let Some(p) = exe_path(h) {
        if let Some(px) = exe_icon(&p, size) {
            return Some(px);
        }
    }
    unsafe {
        let mut res: usize = 0;
        SendMessageTimeoutW(h as HWND, WM_GETICON, ICON_BIG as usize, 0, SMTO_ABORTIFHUNG, 100, &mut res);
        if res == 0 {
            res = GetClassLongPtrW(h as HWND, GCLP_HICON);
        }
        if res == 0 {
            return None;
        }
        hicon_to_pixels(res as HICON, 32)
    }
}

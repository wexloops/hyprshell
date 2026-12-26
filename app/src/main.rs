#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agents;
mod day;
mod day_el;
mod apps;
mod capture;
mod desktop;
mod dock;
mod dockmenu;
mod files;
mod layout;
mod layouts;
mod media;
mod overview;
mod prof;
mod pty;
mod shell;
mod sys;
mod tilectl;
mod topbar;
mod widgets;
mod winmgr;
mod wsl;
mod control;
mod mcp;
mod connect;
mod host;
mod terms;
mod showcase;
mod glass;
mod palette;
mod spaces;
mod sprites;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui::*;
use shell::{Opts, Shell};
use std::time::Duration;

struct Args {
    opts: Opts,
    /// Run on the smallest display in a 1600x900 window (test runs).
    test_window: bool,
    no_focus: bool,
    /// A plain window used by tests as something to tile.
    dummy: bool,
}

/// Test and screenshot switches. Release builds ignore them.
pub fn dev_flag(name: &str) -> bool {
    cfg!(debug_assertions) && std::env::args().any(|a| a == name)
}

fn parse_args() -> Args {
    let mut a = Args { opts: Opts::default(), test_window: false, no_focus: false, dummy: false };
    if !cfg!(debug_assertions) {
        return a;
    }
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--demo" => a.opts.demo = true,
            "--adopt-test" => a.opts.adopt_test = true,
            "--widgets-test" => a.opts.widgets_test = true,
            "--agents-test" => a.opts.agents_test = true,
            "--tilectl-test" => a.opts.tilectl_test = true,
            "--rail-test" => a.opts.rail_test = true,
            "--layout-test" => a.opts.layout_test = true,
            "--overview-test" => a.opts.overview_test = true,
            "--files-test" => a.opts.files_test = it.next(),
            "--dummy-window" => a.dummy = true,
            "--test-window" => {
                a.test_window = true;
                a.opts.test = true;
            }
            "--no-focus" => a.no_focus = true,
            "--auto-exit" => a.opts.auto_exit = it.next().and_then(|s| s.parse().ok()),
            _ => {}
        }
    }
    a
}

#[cfg(windows)]
fn single_instance() -> bool {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = "Local\\HYPRGRPH.HYPRSHELL\0".encode_utf16().collect();
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        !h.is_null() && GetLastError() != ERROR_ALREADY_EXISTS
    }
}

#[cfg(not(windows))]
fn single_instance() -> bool {
    true
}

fn install_panic_log() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = apps::data_dir() {
            let _ = std::fs::create_dir_all(&dir);
            let msg = format!(
                "{} panic: {info}\n{}\n",
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
                std::backtrace::Backtrace::force_capture()
            );
            use std::io::Write;
            let log = dir.join("shell.log");
            // Keep it small: past 1 MB the old log is set aside and a new one starts.
            if std::fs::metadata(&log).is_ok_and(|m| m.len() > 1 << 20) {
                let _ = std::fs::rename(&log, dir.join("shell.old.log"));
            }
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
                let _ = f.write_all(msg.as_bytes());
            }
        }
        // Never leave the user without a taskbar when the shell itself goes down. Panics on
        // worker threads are logged and survived (the 1s scan would only hide it again).
        if std::thread::current().name() == Some("main") {
            winmgr::restore_all_managed();
            sys::show_taskbars();
        }
        default(info);
    }));
}

struct Dummy;
impl Render for Dummy {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x2a3a5a))
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(0xffffff))
            .text_xl()
            .child("hg dummy window")
    }
}

fn run_dummy() {
    unsafe { std::env::set_var("GPUI_DISABLE_DIRECT_COMPOSITION", "1") };
    Application::new().run(|cx: &mut App| {
        let b = Bounds::centered(None, size(px(640.0), px(400.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(b)),
                titlebar: Some(TitlebarOptions { title: Some("hg-dummy".into()), ..Default::default() }),
                focus: false,
                ..Default::default()
            },
            |_, cx| cx.new(|_| Dummy),
        )
        .ok();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_secs(25)).await;
            std::process::exit(0);
        })
        .detach();
    });
}

fn main() {
    // Headless modes first: no window, no single-instance lock.
    let argv: Vec<String> = std::env::args().collect();
    match argv.get(1).map(String::as_str) {
        Some("mcp") => {
            mcp::serve();
            return;
        }
        Some("ctl") => std::process::exit(mcp::ctl(&argv[2..])),
        Some("connect") => std::process::exit(connect::cli(&argv[2..])),
        Some("host") => {
            host::serve_main();
            return;
        }
        _ => {}
    }
    let args = parse_args();
    if !args.test_window {
        apps::migrate_old_dirs();
    }
    install_panic_log();
    wsl::detect_async();
    // An autostart entry from an earlier build points at the old exe: move it to this one.
    if !args.test_window && sys::autostart_command(sys::OLD_AUTOSTART_NAME).is_some() {
        sys::set_autostart(sys::OLD_AUTOSTART_NAME, None);
        if let Ok(exe) = std::env::current_exe() {
            sys::set_autostart(sys::AUTOSTART_NAME, Some(&exe));
        }
    }
    if args.dummy {
        run_dummy();
        return;
    }
    if !args.test_window && !single_instance() {
        // Already running (maybe hidden on the Windows desktop): bring that copy forward.
        let _ = control::call("show", serde_json::Value::Null);
        return;
    }
    if !args.test_window {
        // Windows an earlier run still held when it was killed: hand them back first.
        if winmgr::recover_from_last_run() > 0 {
            sys::show_taskbars();
        }
    }
    if args.test_window {
        // Lets PrintWindow capture the frame for automated screenshots.
        unsafe { std::env::set_var("GPUI_DISABLE_DIRECT_COMPOSITION", "1") };
    }

    Application::new().run(move |cx: &mut App| {
        let displays = cx.displays();
        let area = |d: &std::rc::Rc<dyn PlatformDisplay>| {
            let b = d.bounds();
            f32::from(b.size.width) * f32::from(b.size.height)
        };
        let display = if args.test_window && !dev_flag("--largest") {
            displays.iter().min_by(|a, b| area(a).total_cmp(&area(b)))
        } else {
            displays.iter().max_by(|a, b| area(a).total_cmp(&area(b)))
        }
        .cloned()
        .or_else(|| cx.primary_display())
        .expect("no display");

        let db = display.bounds();
        let bounds = if args.test_window {
            // Inset 40 px, less when the test size is close to the display's (a full-screen press
            // capture must fit, or the window falls back to a default size).
            let (w, h) = (test_w(db.size.width.into()), test_h());
            let inset = |room: f32| px(room.clamp(0.0, 40.0));
            let origin = point(db.origin.x + inset(f32::from(db.size.width) - w), db.origin.y + inset(f32::from(db.size.height) - h));
            Bounds { origin, size: size(px(w), px(h)) }
        } else {
            db
        };

        let opts = args.opts.clone();
        let handle = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    focus: !args.no_focus,
                    show: true,
                    kind: WindowKind::Normal,
                    is_movable: false,
                    is_resizable: false,
                    // A desktop does not minimize: Win+D or Win+M would strand it (and drag every tile off screen).
                    is_minimizable: false,
                    display_id: Some(display.id()),
                    window_background: WindowBackgroundAppearance::Opaque,
                    app_id: Some("HYPRGRPH.HYPRSHELL".into()),
                    ..Default::default()
                },
                |window, cx| {
                    let shell = cx.new(|cx| Shell::new(opts, window, cx));
                    cx.new(|cx| sprites::Root::new(shell, cx))
                },
            )
            .expect("open window");

        // Tests run out of sight: the window sits far off any display (it still paints, and
        // PrintWindow still captures it), so nothing pops up while someone is working.
        if dev_flag("--offscreen") {
            let _ = handle.update(cx, |root, _, cx| {
                if let Some(h) = root.shell.read(cx).hwnd {
                    let (_, _, w, hh) = winmgr::window_rect(h);
                    winmgr::move_to(h, (-30000, -30000, w, hh));
                }
            });
        }

        // The shell's heartbeat: window events, control commands, dock reveal, animation pace.
        cx.spawn(async move |cx| loop {
            cx.background_executor().timer(Duration::from_millis(20)).await;
            // A beat can fail while Windows runs a nested message loop with the window in use.
            // Skip that one: stopping here would leave a shell that never answers again.
            let _ = handle.update(cx, |root, window, cx| root.shell.clone().update(cx, |s, cx| s.poll(window, cx)));
        })
        .detach();

        // Offscreen tests should never intercept the user's desktop shortcuts.
        if args.test_window {
            return;
        }
        // Global hotkeys. Registered on this (the UI) thread, which runs the Win32 message loop.
        let summon = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyT);
        let toggle = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space);
        let mode = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Escape);
        let quit = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyQ);
        let overview = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyO);
        let names = [(summon, "Ctrl+Alt+T"), (toggle, "Ctrl+Alt+Space"), (mode, "Ctrl+Alt+Esc"), (quit, "Ctrl+Alt+Q"), (overview, "Ctrl+Alt+O")];
        let mut taken: Vec<&str> = Vec::new();
        match GlobalHotKeyManager::new() {
            Ok(manager) => {
                for (hk, name) in names {
                    if let Err(e) = manager.register(hk) {
                        eprintln!("hotkey {hk:?} not registered: {e}");
                        taken.push(name);
                    } else if std::env::var_os("HG_DEBUG").is_some() {
                        eprintln!("hotkey registered: {:?} id={}", hk.key, hk.id());
                    }
                }
                // The manager must outlive the app; it unregisters on drop.
                Box::leak(Box::new(manager));
                let rx = GlobalHotKeyEvent::receiver();
                let (summon_id, toggle_id, mode_id, quit_id) = (summon.id(), toggle.id(), mode.id(), quit.id());
                let overview_id = overview.id();
                cx.spawn(async move |cx| loop {
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                    while let Ok(ev) = rx.try_recv() {
                        if ev.state != HotKeyState::Pressed {
                            continue;
                        }
                        let _ = handle.update(cx, |root, window, cx| root.shell.clone().update(cx, |shell, cx| {
                            if ev.id == summon_id {
                                shell.summon(window, cx);
                            } else if ev.id == quit_id {
                                shell.quit();
                            } else if ev.id == overview_id {
                                shell.toggle_overview(window, cx);
                            } else if ev.id == toggle_id || ev.id == mode_id {
                                shell.toggle_visible(window, cx);
                            }
                        }));
                    }
                })
                .detach();
            }
            Err(e) => {
                eprintln!("global hotkeys unavailable: {e}");
                taken = names.iter().map(|n| n.1).collect();
            }
        }
        // Another app holding one of the keys used to fail without a word.
        if !taken.is_empty() {
            let msg = format!("{} taken by another app. The menus still do the same.", taken.join(", "));
            let _ = handle.update(cx, |root, _, cx| root.shell.clone().update(cx, |s, cx| s.show_toast_for(msg, 9000, cx)));
        }
    });
}

/// Test window width: 1600, or `--wide` for as wide as the test display allows.
/// `--size WxH` (debug): an exact test window size, for press images.
fn test_size() -> Option<(f32, f32)> {
    let a: Vec<String> = std::env::args().collect();
    let i = a.iter().position(|x| x == "--size")?;
    let (w, h) = a.get(i + 1)?.split_once('x')?;
    cfg!(debug_assertions).then_some((w.parse().ok()?, h.parse().ok()?))
}

fn test_h() -> f32 {
    test_size().map(|s| s.1).unwrap_or(900.0)
}

fn test_w(display_w: f32) -> f32 {
    if let Some((w, _)) = test_size() {
        return w;
    }
    if crate::dev_flag("--wide") { (display_w - 80.0).max(1600.0) } else { 1600.0 }
}

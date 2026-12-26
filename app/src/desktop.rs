//! Real app windows living in tiles, plus the background work the shell polls for
//! (Windows events, icons, the open-window list, stats).

use crate::layout::{Rect, TileId};
use crate::shell::{BAR_H, Kind, Shell, Target, Tile};
use crate::winmgr::{self, Hwnd, WinEvent};
use crate::sys;
use gpui::*;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub enum IconReq {
    /// A shortcut or file; resolved to its target exe when possible.
    File(String),
    /// A running window (key = exe path, or a per-window fallback key).
    Window(Hwnd, String),
    /// A file type's icon (key = "ext:<ext>").
    Ext(String),
}

pub fn start_icon_worker() -> (mpsc::Sender<IconReq>, mpsc::Receiver<(String, Option<winmgr::IconPixels>)>) {
    let (req_tx, req_rx) = mpsc::channel::<IconReq>();
    let (res_tx, res_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("hg-icons".into())
        .spawn(move || {
            while let Ok(req) = req_rx.recv() {
                let (key, px) = match req {
                    IconReq::File(path) => {
                        let px = lnk_target(&path)
                            .and_then(|t| winmgr::exe_icon(&t, 64))
                            .or_else(|| {
                                path.to_lowercase().ends_with(".exe").then(|| winmgr::exe_icon(&path, 64)).flatten()
                            })
                            .or_else(|| winmgr::file_icon(&path));
                        (path, px)
                    }
                    IconReq::Window(h, key) => (key, winmgr::window_icon(h, 64)),
                    IconReq::Ext(ext) => (format!("ext:{ext}"), winmgr::ext_icon(&ext)),
                };
                if res_tx.send((key, px)).is_err() {
                    break;
                }
            }
        })
        .ok();
    (req_tx, res_rx)
}

fn expand_env(s: &str) -> String {
    let mut out = s.to_string();
    for (k, v) in std::env::vars() {
        let pat = format!("%{k}%");
        let found = out
            .char_indices()
            .map(|(i, _)| i)
            .find(|&i| out.get(i..i + pat.len()).is_some_and(|part| part.eq_ignore_ascii_case(&pat)));
        if let Some(i) = found {
            out.replace_range(i..i + pat.len(), &v);
        }
    }
    out
}

/// The file a shortcut's icon comes from (its custom icon, else its target), when it's on disk.
fn lnk_target(path: &str) -> Option<String> {
    if !path.to_lowercase().ends_with(".lnk") {
        return None;
    }
    // The lnk crate panics on some malformed shortcuts; treat those as unreadable.
    let p = path.to_string();
    std::panic::catch_unwind(move || lnk_target_inner(&p)).ok().flatten()
}

fn lnk_target_inner(path: &str) -> Option<String> {
    let link = lnk::ShellLink::open(path).ok()?;
    let icon = link.icon_location().as_ref().map(|s| expand_env(s));
    let target = link
        .link_info()
        .as_ref()
        .and_then(|i| i.local_base_path_unicode().clone().or_else(|| i.local_base_path().clone()));
    [icon, target]
        .into_iter()
        .flatten()
        .find(|p| {
            let l = p.to_lowercase();
            (l.ends_with(".exe") || l.ends_with(".ico")) && std::path::Path::new(p).exists()
        })
}

/// The program a pinned path runs: the .exe itself, or a shortcut's target.
pub fn pin_exe(path: &str) -> Option<String> {
    let l = path.to_lowercase();
    if l.ends_with(".exe") {
        return Some(path.to_string());
    }
    if !l.ends_with(".lnk") {
        return None;
    }
    let p = path.to_string();
    std::panic::catch_unwind(move || {
        let link = lnk::ShellLink::open(&p).ok()?;
        link.link_info().as_ref().and_then(|i| i.local_base_path_unicode().clone().or_else(|| i.local_base_path().clone()))
    })
    .ok()
    .flatten()
}

pub fn to_image(px: winmgr::IconPixels) -> Option<Arc<RenderImage>> {
    let buf = image::RgbaImage::from_raw(px.size, px.size, px.bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

#[derive(Clone, Debug)]
pub struct WinInfo {
    pub hwnd: Hwnd,
    pub title: String,
    pub icon_key: String,
}

impl Shell {
    pub(crate) fn managed_tile(&self, h: Hwnd) -> Option<TileId> {
        self.tiles.iter().find_map(|(id, t)| match &t.kind {
            Kind::Window { hwnd, .. } if *hwnd == h => Some(*id),
            _ => None,
        })
    }

    pub(crate) fn request_icon(&mut self, req: IconReq) {
        let key = match &req {
            IconReq::File(p) => p.clone(),
            IconReq::Window(_, k) => k.clone(),
            IconReq::Ext(e) => format!("ext:{e}"),
        };
        if self.icon_requested.insert(key) {
            let _ = self.icon_tx.send(req);
        }
    }

    pub(crate) fn icon(&self, key: &str) -> Option<Arc<RenderImage>> {
        self.icons.get(key).cloned()
    }

    fn window_icon_key(h: Hwnd) -> String {
        winmgr::exe_path(h).unwrap_or_else(|| format!("hwnd:{h}"))
    }

    /// Take a real window into a tile.
    pub(crate) fn adopt(&mut self, h: Hwnd, target: Option<Target>, cx: &mut Context<Self>) {
        if self.managed_tile(h).is_some() || !winmgr::is_window(h) {
            return;
        }
        if winmgr::out_of_reach(h) {
            // Say so once per window; it stays a normal floating window.
            if self.refused.insert(h) {
                let name = winmgr::exe_path(h)
                    .and_then(|e| std::path::Path::new(&e).file_stem().map(|s| s.to_string_lossy().to_string()))
                    .unwrap_or_else(|| winmgr::title(h));
                self.show_toast(format!("{name} runs as administrator, so Windows won't let the shell tile it"), cx);
            }
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        let saved = winmgr::save(h);
        winmgr::remember_managed(h, saved);
        winmgr::prepare(h);
        let key = Self::window_icon_key(h);
        self.request_icon(IconReq::Window(h, key.clone()));
        self.tiles.insert(
            id,
            Tile {
                title: winmgr::title(h).into(),
                aspect: None,
                kind: Kind::Window { hwnd: h, saved, applied: None, shown: true, icon_key: key },
            },
        );
        match target {
            Some(Target::Split(o, side)) if self.tree.contains(o) => {
                self.tree.insert_at(id, o, side);
                self.relayout();
            }
            Some(Target::Swap(o)) if self.tree.contains(o) => {
                // Dropping onto the middle of a tile: take its place and push it beside.
                let r = self.layout.rect(o).unwrap_or_default();
                let side = if r.w >= r.h * 1.2 { crate::layout::Side::Right } else { crate::layout::Side::Bottom };
                self.tree.insert_at(id, o, side);
                self.tree.swap(id, o);
                self.relayout();
            }
            Some(Target::Edge { left }) => {
                self.tree.push_edge(id, left);
                self.relayout();
            }
            _ => self.place_new(id),
        }
        self.focus = Some(id);
        self.zoom = None;
        winmgr::raise_no_activate(h);
        cx.notify();
    }

    /// Hand a window back to Windows. In shell mode a window that came from this monitor is
    /// minimized (it would only float over the tiles); otherwise it goes back where it was.
    pub(crate) fn release_window(&mut self, id: TileId) {
        let shell_rect = self.hwnd.map(winmgr::window_rect);
        let shell_mode = !self.desktop_mode && !self.test;
        if let Some(Tile { kind: Kind::Window { hwnd, saved, .. }, .. }) = self.tiles.get(&id) {
            if !winmgr::is_window(*hwnd) {
                return;
            }
            winmgr::unclip(*hwnd);
            let from_here = shell_rect.is_some_and(|r| winmgr::saved_center_in(saved, r));
            if shell_mode && from_here {
                winmgr::minimize(*hwnd);
            } else {
                winmgr::restore(*hwnd, *saved);
                winmgr::activate(*hwnd);
            }
        }
    }

    /// Quit path: every window goes back exactly where it was, and the taskbar returns.
    pub fn release_all(&mut self) {
        let ids: Vec<TileId> = self.tiles.keys().copied().collect();
        for id in ids {
            if let Some(Tile { kind: Kind::Window { hwnd, saved, .. }, .. }) = self.tiles.get(&id) {
                if winmgr::is_window(*hwnd) {
                    winmgr::restore(*hwnd, *saved);
                }
            }
        }
        if !self.test {
            sys::show_taskbars();
        }
    }

    fn on_shell_monitor(&self, h: Hwnd) -> bool {
        let Some(sh) = self.hwnd else { return false };
        let (sx, sy, sw, shh) = winmgr::window_rect(sh);
        let (x, y, w, hh) = winmgr::window_rect(h);
        let (cx, cy) = (x + w / 2, y + hh / 2);
        cx >= sx && cx < sx + sw && cy >= sy && cy < sy + shh
    }

    /// Shell mode: take every app window currently on the shell's monitor.
    pub(crate) fn adopt_monitor_windows(&mut self, cx: &mut Context<Self>) {
        let list = winmgr::app_windows(self.own_pid);
        for h in list {
            if self.managed_tile(h).is_none() && winmgr::auto_tileable(h) && self.on_shell_monitor(h) {
                self.adopt(h, None, cx);
            }
        }
    }

    pub(crate) fn shell_cursor(&self) -> Option<(f32, f32)> {
        let sh = self.hwnd?;
        let (ox, oy, w, h) = winmgr::window_rect(sh);
        let (cx, cy) = winmgr::cursor();
        if cx < ox || cy < oy || cx > ox + w || cy > oy + h || !sys::is_visible(sh) {
            return None;
        }
        let s = self.scale.max(0.5);
        Some(((cx - ox) as f32 / s, (cy - oy) as f32 / s))
    }

    /// Called every ~20 ms from the UI thread.
    pub fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scale = window.scale_factor();
        let mut dirty = false;

        // Commands from `hyprshell ctl` and the MCP server.
        if let Some(rx) = self.control_rx.take() {
            while let Ok(req) = rx.try_recv() {
                let v = self.control_exec(&req.cmd, &req.args, window, cx);
                let _ = req.reply.send(v);
                dirty = true;
            }
            self.control_rx = Some(rx);
        }
        // Store apps arrive a moment after startup.
        if let Some(found) = self.store_apps.lock().take() {
            for a in found {
                if !self.apps.iter().any(|x| x.name.eq_ignore_ascii_case(&a.name)) {
                    self.apps.push(a);
                }
            }
            self.apps.sort_by_key(|a| a.name.to_lowercase());
        }

        let events: Vec<WinEvent> = match &self.win_rx {
            Some(rx) => rx.try_iter().collect(),
            None => vec![],
        };
        for ev in events {
            dirty |= self.on_win_event(ev, cx);
        }

        dirty |= self.overview_poll(window, cx);

        while let Ok((key, px)) = self.icon_rx.try_recv() {
            if let Some(img) = px.and_then(to_image) {
                self.icons.insert(key, img);
                dirty = true;
            }
        }

        // Our own tile drag, when the cursor crosses a real app window (which takes the mouse events).
        if self.drag.is_some() {
            if !winmgr::left_button_down() {
                self.finish(cx);
                dirty = true;
            } else if let Some((x, y)) = self.shell_cursor() {
                let id = self.drag.as_ref().map(|d| d.id).unwrap_or(0);
                let t = self.target_at(id, x, y);
                if let Some(d) = self.drag.as_mut() {
                    if (x - d.start.0).hypot(y - d.start.1) >= 6.0 {
                        d.on = true;
                    }
                    if d.on && (d.target != t || d.pos != (x, y)) {
                        d.target = t;
                        d.pos = (x, y);
                        dirty = true;
                    }
                }
            }
        }

        // Auto-hidden dock: reveal at the bottom edge, tuck away once the mouse leaves it.
        if self.config.dock_autohide && !self.desktop_mode {
            if let Some(sh) = self.hwnd {
                let (sx, sy, sw, shh) = winmgr::window_rect(sh);
                let (mx, my) = winmgr::cursor();
                let inside_x = mx >= sx && mx < sx + sw;
                let bottom = sy + shh;
                let dock_top = bottom - ((crate::dock::DOCK_H + 16.0) * self.scale) as i32;
                let strip = ((crate::dock::HANDLE_H + 2.0) * self.scale) as i32;
                // The reserved strip at the bottom, or just past the edge (another monitor below).
                if inside_x && my >= bottom - strip && my <= bottom + 6 {
                    if !self.dock_revealed {
                        self.dock_revealed = true;
                        dirty = true;
                    }
                    self.dock_leave = None;
                } else if self.dock_revealed && !self.launcher.open {
                    if inside_x && my >= dock_top && my <= bottom {
                        self.dock_leave = None;
                    } else {
                        let t = *self.dock_leave.get_or_insert_with(Instant::now);
                        if t.elapsed() > Duration::from_millis(500) {
                            self.dock_revealed = false;
                            self.dock_leave = None;
                            dirty = true;
                        }
                    }
                }
            }
        }

        // A window being dragged by its own title bar: show where it would land.
        if let Some(h) = self.ext_drag {
            if !self.ext_raised && self.shell_cursor().is_some() {
                self.ext_raised = true;
                self.set_layer(sys::Layer::Below(h));
            }
            let src = self.managed_tile(h).unwrap_or(0);
            let t = self.shell_cursor().and_then(|(x, y)| self.target_at(src, x, y));
            if t != self.ext_target {
                self.ext_target = t;
                dirty = true;
            }
        }

        // Pixel-art pace for the invaders. Each step redraws the window, so the pace follows what
        // is on screen: 12 a second while one works, slower while they only wait or sleep, and
        // nothing when none is showing.
        if !self.desktop_mode && self.last_anim.elapsed() >= Duration::from_millis(83) {
            let pace = match crate::widgets::SPRITE_PACE.load(std::sync::atomic::Ordering::Relaxed) {
                3 => Some((83, 1)),
                2 => Some((415, 5)),
                1 if !self.visible_agents().is_empty() => Some((500, 6)),
                _ => None,
            };
            if let Some((ms, steps)) = pace {
                if self.last_anim.elapsed() >= Duration::from_millis(ms) {
                    self.last_anim = Instant::now();
                    self.anim_tick = self.anim_tick.wrapping_add(steps);
                    // Only the invaders move: the rest of the desktop is reused as it was.
                    match (&self.sprite_layer, crate::sprites::step(self.anim_tick)) {
                        (Some(layer), true) => drop(layer.update(cx, |_, cx| cx.notify())),
                        _ => dirty = true,
                    }
                }
            }
        }

        // Widgets redraw when their data moves.
        let v = (
            self.agents.lock().0,
            self.feed.lock().0,
            self.thumbs.version.load(std::sync::atomic::Ordering::Relaxed),
            self.day.lock().0,
        );
        // The headline in the dock turns over every few seconds.
        let slot = crate::day_el::news_slot();
        if slot != self.news_slot {
            self.news_slot = slot;
            dirty = true;
        }
        if v != self.data_versions {
            self.data_versions = v;
            dirty = true;
        }
        if !self.pending_input.is_empty() {
            dirty = true;
        }

        // Some apps land a few pixels off: they resize themselves on a DPI change, or the frame
        // they report shifts after the move. Check what you can actually see and nudge it back.
        if self.last_fit.elapsed() > Duration::from_millis(300) {
            self.last_fit = Instant::now();
            self.fit_windows(cx);
            if let Some(m) = self.pending_toast.take() {
                self.show_toast_for(m, 4500, cx);
            }
        }

        if self.last_scan.elapsed() > Duration::from_millis(1000) {
            self.last_scan = Instant::now();
            // Explorer brings the taskbar back now and then; keep it away in shell mode.
            if !self.desktop_mode && !self.test && self.config.hide_taskbar {
                if let Some(h) = self.hwnd {
                    sys::hide_taskbars_on(winmgr::window_rect(h));
                }
            }
            let before: Vec<(isize, String)> = self.windows.iter().map(|w| (w.hwnd, w.title.clone())).collect();
            self.scan_windows();
            self.floating.retain(|h| winmgr::is_window(*h));
            if !self.desktop_mode && !self.test {
                // The display changed under the shell (monitor woke, resolution or scaling
                // changed): cover it again.
                if let Some(sh) = self.hwnd {
                    if !sys::is_minimized(sh) && sys::is_visible(sh) {
                        if let Some(m) = winmgr::monitor_rect(sh) {
                            if m != winmgr::window_rect(sh) {
                                winmgr::move_to(sh, m);
                                dirty = true;
                            }
                        }
                    }
                }
                // Windows that showed up cloaked or untitled were skipped when they appeared: tile
                // them now. Ones you sent back to Windows stay floating.
                if self.config.auto_tile && self.ext_drag.is_none() && self.drag.is_none() {
                    let late: Vec<Hwnd> = self
                        .windows
                        .iter()
                        .map(|w| w.hwnd)
                        .filter(|h| {
                            self.managed_tile(*h).is_none()
                                && !self.floating.contains(h)
                                && !self.refused.contains(h)
                                && !winmgr::is_minimized(*h)
                                && winmgr::auto_tileable(*h)
                                && self.on_shell_monitor(*h)
                        })
                        .collect();
                    for h in late {
                        self.adopt(h, None, cx);
                        dirty = true;
                    }
                }
            }
            if before.len() != self.windows.len() || before.iter().zip(&self.windows).any(|(b, w)| b.0 != w.hwnd || b.1 != w.title) {
                dirty = true;
            }
            // Readouts (GPU, CPU, clock) move once a second; nothing to draw on the Windows desktop.
            let monitor_showing = !self.desktop_mode
                && (self.ov.showing() || self.widget_tile(crate::widgets::Widget::Monitor).is_some_and(|id| self.layout.rect(id).is_some()));
            let v = {
                let mut st = self.stats.lock();
                st.watching = monitor_showing;
                st.version
            };
            if v != self.stats_version {
                self.stats_version = v;
                // The top bar shows whole percents: nothing to draw when they haven't moved.
                let shown = {
                    let st = self.stats.lock();
                    (st.gpu.now.round() as i32, st.cpu.now.round() as i32)
                };
                let moved = std::mem::replace(&mut self.readout, shown) != shown;
                dirty |= !self.desktop_mode && (monitor_showing || moved);
            }
            let minute = chrono::Local::now().format("%H%M").to_string();
            if minute != self.clock_minute {
                self.clock_minute = minute;
                dirty = true;
            }
        }

        if dirty {
            cx.notify();
        }
    }

    fn scan_windows(&mut self) {
        for p in self.config.pins.clone() {
            if !self.pin_exes.contains_key(&p) {
                let exe = pin_exe(&p).map(|e| e.to_lowercase());
                self.pin_exes.insert(p, exe);
            }
        }
        // Press images never show what is really open here.
        let list = if crate::showcase::on() { vec![] } else { winmgr::app_windows(self.own_pid) };
        let mut out = Vec::with_capacity(list.len());
        for h in list {
            let key = Self::window_icon_key(h);
            self.request_icon(IconReq::Window(h, key.clone()));
            out.push(WinInfo { hwnd: h, title: winmgr::title(h), icon_key: key });
        }
        // App windows on other spaces are hidden, so Windows doesn't list them: the dock and the
        // agent links still should.
        for id in self.stowed.iter().flat_map(|s| s.ids()) {
            if let Some(Tile { kind: Kind::Window { hwnd, icon_key, .. }, title, .. }) = self.tiles.get(&id) {
                if !out.iter().any(|w| w.hwnd == *hwnd) && winmgr::is_window(*hwnd) {
                    out.push(WinInfo { hwnd: *hwnd, title: title.to_string(), icon_key: icon_key.clone() });
                }
            }
        }
        // Keep tile titles current.
        for t in self.tiles.values_mut() {
            if let Kind::Window { hwnd, .. } = &t.kind {
                let title = winmgr::title(*hwnd);
                if !title.is_empty() && title != t.title.as_ref() {
                    t.title = title.into();
                }
            }
        }
        self.windows = out;
    }

    fn on_win_event(&mut self, ev: WinEvent, cx: &mut Context<Self>) -> bool {
        let pending = self.pending_launch.is_some_and(|d| Instant::now() < d);
        let title_ok = |h: Hwnd, want: &Option<String>| want.as_ref().is_none_or(|t| winmgr::title(h) == *t);
        match ev {
            WinEvent::Foreground(h) => {
                if Some(h) == self.hwnd {
                    return false;
                }
                if let Some(id) = self.managed_tile(h) {
                    if let Some(n) = self.space_of(id) {
                        self.go_space(n, cx);
                    }
                    self.focus = Some(id);
                    return true;
                }
                if pending && winmgr::is_app_window(h, self.own_pid) && winmgr::auto_tileable(h) && title_ok(h, &self.pending_title) {
                    self.pending_launch = None;
                    self.pending_title = None;
                    self.adopt(h, None, cx);
                    return true;
                }
                false
            }
            WinEvent::Shown(h) if !self.desktop_mode && !self.test && winmgr::is_dialog(h, self.own_pid) && self.managed_tile(h).is_none() => {
                self.present_dialog(h, cx);
                true
            }
            WinEvent::Shown(h) => {
                // Shell mode: new windows on this monitor tile themselves.
                if !self.desktop_mode
                    && !self.test
                    && self.config.auto_tile
                    && self.managed_tile(h).is_none()
                    && winmgr::is_app_window(h, self.own_pid)
                    && winmgr::auto_tileable(h)
                    && self.on_shell_monitor(h)
                {
                    self.pending_launch = None;
                    self.adopt(h, None, cx);
                    return true;
                }
                if pending
                    && self.managed_tile(h).is_none()
                    && winmgr::is_app_window(h, self.own_pid)
                    && winmgr::auto_tileable(h)
                    && title_ok(h, &self.pending_title)
                {
                    self.pending_launch = None;
                    self.pending_title = None;
                    self.adopt(h, None, cx);
                    return true;
                }
                false
            }
            WinEvent::Destroyed(h) => {
                if self.ext_drag == Some(h) {
                    self.ext_drag = None;
                    self.ext_target = None;
                    self.set_layer(sys::Layer::Bottom);
                }
                if let Some(id) = self.managed_tile(h) {
                    self.remove_tile(id, cx);
                    return true;
                }
                false
            }
            WinEvent::MoveSizeStart(h) => {
                if !self.desktop_mode && (self.managed_tile(h).is_some() || winmgr::is_app_window(h, self.own_pid)) {
                    self.ext_drag = Some(h);
                    self.ext_target = None;
                    self.ext_start = winmgr::window_rect(h);
                    // The shell rises under the dragged window (to show drop targets) only once
                    // the pointer is over it: a drag on another monitor leaves the tiles alone.
                    self.ext_raised = false;
                    return true;
                }
                false
            }
            WinEvent::MoveSizeEnd(h) => {
                if self.ext_drag != Some(h) {
                    return false;
                }
                self.ext_drag = None;
                self.ext_raised = false;
                self.set_layer(sys::Layer::Bottom);
                let target = self.ext_target.take();
                let over = self.shell_cursor().is_some();
                // Pulled by an edge, not carried by the title bar: the size changed. A tiled
                // window just snaps back to its tile; nothing is rearranged.
                let (_, _, w0, h0) = self.ext_start;
                let (_, _, w1, h1) = winmgr::window_rect(h);
                if let (Some(id), true) = (self.managed_tile(h), (w1 - w0).abs() > 6 || (h1 - h0).abs() > 6) {
                    self.force_place(id);
                    return true;
                }
                match (self.managed_tile(h), over) {
                    (Some(id), true) => {
                        // Rearranged by its own title bar.
                        if let Some(t) = target {
                            self.drop_tile(id, t);
                        }
                        self.force_place(id);
                    }
                    (Some(id), false) => {
                        // Dragged off the shell: it floats again where it was dropped.
                        self.floating.insert(h);
                        self.remove_tile(id, cx);
                    }
                    (None, true) => {
                        self.floating.remove(&h);
                        self.adopt(h, target, cx)
                    }
                    (None, false) => {}
                }
                true
            }
            WinEvent::MinimizeStart(h) => {
                // Its own minimize button, or Win+M: the tile goes to the dock like any
                // minimized tile, and comes back from there. (It used to be dropped, which left
                // "minimize all" with an empty desktop and windows floating over it.)
                if let Some(id) = self.managed_tile(h) {
                    self.minimize(id, cx);
                    return true;
                }
                false
            }
        }
    }

    pub(crate) fn force_place(&mut self, id: TileId) {
        if let Some(Tile { kind: Kind::Window { applied, .. }, .. }) = self.tiles.get_mut(&id) {
            *applied = None;
        }
    }


    /// Move each tiled window onto its slot (physical pixels), and hide the ones off screen.
    pub(crate) fn sync_windows(&mut self) {
        let Some(sh) = self.hwnd else { return };
        let (ox, oy, _, _) = winmgr::window_rect(sh);
        let scale = self.scale.max(0.5);
        if self.desktop_mode || sys::is_minimized(sh) {
            // Minimized, the shell reports a parking spot far off screen; tiles must not follow it.
            return;
        }
        let shell_visible = sys::is_visible(sh);
        let Shell { tiles, disp, layout, zoom, ext_drag, .. } = self;
        for (id, t) in tiles.iter_mut() {
            let Kind::Window { hwnd, applied, shown, .. } = &mut t.kind else { continue };
            let h = *hwnd;
            if *ext_drag == Some(h) {
                continue;
            }
            let on_screen = layout.rect(*id).is_some() && zoom.is_none_or(|z| z == *id);
            if !shell_visible || !on_screen {
                if *shown {
                    winmgr::set_visible(h, false);
                    *shown = false;
                }
                continue;
            }
            let Some(r) = disp.get(id).copied() else { continue };
            let inner = Rect { x: r.x + 6.0, y: r.y + BAR_H, w: r.w - 12.0, h: r.h - BAR_H - 6.0 };
            let phys = [
                ox + (inner.x * scale).round() as i32,
                oy + (inner.y * scale).round() as i32,
                (inner.w * scale).round() as i32,
                (inner.h * scale).round() as i32,
            ];
            if !*shown {
                winmgr::set_visible(h, true);
                *shown = true;
                *applied = None;
            }
            if *applied != Some(phys) {
                winmgr::place(h, phys[0], phys[1], phys[2], phys[3]);
                *applied = Some(phys);
            }
        }
        if std::mem::take(&mut self.wake_focus) && shell_visible && !self.test {
            match self.focus.and_then(|f| self.tiles.get(&f)).map(|t| &t.kind) {
                Some(Kind::Window { hwnd, shown: true, .. }) => winmgr::activate(*hwnd),
                // The app that had the keyboard may just have been hidden.
                _ => winmgr::activate(sh),
            }
        }
    }

    /// Re-place tiled windows whose visible frame drifted off their slot. A window that keeps
    /// refusing (its minimum size is bigger than the slot) is left alone after a few tries.
    /// A dialog popped up. If its app lives in a tile, center it over that tile; anything else
    /// on this monitor comes to the front. Either way it gets the keyboard, so nothing waits on
    /// a prompt nobody can see.
    fn present_dialog(&mut self, h: Hwnd, cx: &mut Context<Self>) {
        let Some(sh) = self.hwnd else { return };
        let (ox, oy, sw, shh) = winmgr::window_rect(sh);
        let scale = self.scale.max(0.5);
        let owner_tile = winmgr::owner(h).and_then(|o| self.managed_tile(o));
        if let Some(id) = owner_tile {
            // Make sure the owner is on screen, then put the dialog in the middle of it.
            if self.minimized.contains(&id) {
                return; // restoring is the user's call; the dock shows it
            }
            if let Some(n) = self.space_of(id) {
                self.go_space(n, cx);
            }
            if self.zoom.is_some_and(|z| z != id) {
                self.zoom = None;
            }
            if let Some(r) = self.layout.rect(id) {
                let (cxp, cyp) = (ox + ((r.x + r.w / 2.0) * scale) as i32, oy + ((r.y + r.h / 2.0) * scale) as i32);
                winmgr::center_at(h, cxp, cyp);
            }
        } else if self.on_shell_monitor(h) || winmgr::owner(h).is_none() {
            // Off on another screen with no owner here: leave it. On this one: bring it up.
            if !self.on_shell_monitor(h) {
                return;
            }
            let (x, y, w, hh) = winmgr::window_rect(h);
            if x < ox || y < oy || x + w > ox + sw || y + hh > oy + shh {
                winmgr::center_at(h, ox + sw / 2, oy + shh / 2);
            }
        } else {
            return;
        }
        winmgr::activate(h);
        cx.notify();
    }

    fn toast_later(&mut self, m: String) {
        self.pending_toast = Some(m);
    }

    fn fit_windows(&mut self, cx: &mut Context<Self>) {
        if self.desktop_mode || self.drag.is_some() || self.ext_drag.is_some() || winmgr::left_button_down() {
            return;
        }
        let mut live = std::collections::HashSet::new();
        let mut clip_notes: Vec<(Hwnd, String, i32, i32)> = Vec::new();
        // Something maximized a tiled window (double click on its title bar, Win+Up): back to its slot.
        let zoomed: Vec<TileId> = self
            .tiles
            .iter()
            .filter(|(_, t)| matches!(&t.kind, Kind::Window { hwnd, shown: true, .. } if winmgr_is_zoomed(*hwnd)))
            .map(|(id, _)| *id)
            .collect();
        for id in zoomed {
            self.force_place(id);
        }
        // An app that hid its own window (closed to the tray) while the shell was showing it:
        // after a few looks in a row its tile goes, and the window stays hidden as the app left it.
        let mut gone: Vec<TileId> = Vec::new();
        for (id, t) in &self.tiles {
            let Kind::Window { hwnd, shown: true, applied: Some(_), .. } = &t.kind else { continue };
            if winmgr::is_window(*hwnd) && !winmgr::is_shown(*hwnd) {
                let n = self.hidden_looks.entry(*hwnd).or_insert(0);
                *n += 1;
                if *n >= 5 {
                    gone.push(*id);
                }
            } else {
                self.hidden_looks.remove(hwnd);
            }
        }
        for id in gone {
            self.remove_tile(id, cx);
        }
        for t in self.tiles.values() {
            if let Kind::Window { hwnd, .. } = &t.kind {
                live.insert(*hwnd);
            }
            let Kind::Window { hwnd, applied: Some(want), shown: true, .. } = &t.kind else { continue };
            let (x, y, w, h) = winmgr::visible_rect(*hwnd);
            let off = (x - want[0]).abs().max((y - want[1]).abs()).max((w - want[2]).abs()).max((h - want[3]).abs());
            let entry = self.fit_tries.entry(*hwnd).or_insert((*want, 0));
            if entry.0 != *want {
                *entry = (*want, 0);
                if self.clipped.remove(hwnd) {
                    winmgr::unclip(*hwnd);
                }
            }
            if off > 1 && entry.1 < 4 {
                entry.1 += 1;
                winmgr::place(*hwnd, want[0], want[1], want[2], want[3]);
            } else if off > 1 && (w > want[2] + 2 || h > want[3] + 2) {
                // It won't get smaller than this: trim it to the tile, and say so once.
                if !self.clipped.contains(hwnd) {
                    winmgr::clip_to(*hwnd, *want);
                    self.clipped.insert(*hwnd);
                    let name = t.title.to_string();
                    clip_notes.push((*hwnd, name, w, h));
                }
            } else if off <= 1 && self.clipped.remove(hwnd) {
                winmgr::unclip(*hwnd);
            } else if off <= 1 && winmgr::class_name(*hwnd) == "Chrome_WidgetWin_1" && self.nudged.insert((*hwnd, *want)) {
                // Chromium apps (Discord, Chrome, VS Code, Electron) sometimes keep drawing at their
                // old size after someone else resizes them. Settled at the tile: nudge 2 px once;
                // the next pass puts it back, and the real resize makes them redraw.
                entry.1 = 0; // the put-back must not count against its tries
                winmgr::place(*hwnd, want[0], want[1], want[2], want[3] - 2);
            }
        }
        self.fit_tries.retain(|h, _| live.contains(h));
        self.hidden_looks.retain(|h, _| live.contains(h));
        self.clipped.retain(|h| live.contains(h));
        self.nudged.retain(|(h, _)| live.contains(h));
        for (h, name, w, hh) in clip_notes {
            if self.clip_told.insert(h) {
                let s = self.scale.max(0.5);
                let short: String = name.chars().take(40).collect();
                self.toast_later(format!(
                    "{short} can't get smaller than {}\u{00D7}{}, so part of it is hidden. Give it a bigger tile.",
                    (w as f32 / s) as i32,
                    (hh as f32 / s) as i32
                ));
            }
        }
    }

    /// The open windows a pin's program owns, in dock order.
    pub(crate) fn pin_windows(&self, path: &str) -> Vec<Hwnd> {
        let Some(Some(exe)) = self.pin_exes.get(path) else { return vec![] };
        self.windows.iter().filter(|w| w.icon_key.to_lowercase() == *exe).map(|w| w.hwnd).collect()
    }

    /// Clicking a pin: bring its window forward (the next one on each click), or start it.
    pub(crate) fn pin_click(&mut self, path: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let wins = self.pin_windows(&path);
        if wins.is_empty() {
            self.launch_path(path, name, cx);
            return;
        }
        let n = self.pin_cycle.entry(path).or_insert(0);
        let h = wins[*n % wins.len()];
        *n = n.wrapping_add(1);
        match self.managed_tile(h) {
            Some(id) => {
                self.reveal(id, window, cx);
            }
            None if !self.desktop_mode => self.adopt(h, None, cx),
            None => winmgr::activate(h),
        }
    }

    pub(crate) fn launch_path(&mut self, path: String, name: String, cx: &mut Context<Self>) {
        if winmgr::launch_on(&path, "", self.hwnd) {
            self.config.recent_apps.retain(|p| p != &path);
            self.config.recent_apps.insert(0, path.clone());
            self.config.recent_apps.truncate(8);
            self.config.save();
            self.pending_launch = Some(Instant::now() + Duration::from_secs(15));
            self.show_toast(format!("Opening {name}"), cx);
        } else {
            self.show_toast(format!("Couldn't open {name}"), cx);
        }
    }
}

fn winmgr_is_zoomed(h: Hwnd) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsZoomed;
    unsafe { IsZoomed(h as _) != 0 }
}

//! The shell surface: one fullscreen window that tiles everything.

use crate::apps::{self, AppEntry, Config};
use crate::desktop::{IconReq, WinInfo};
use crate::dock::{DOCK_H, Launcher};
use crate::layout::{Layout, Params, Rect, Side, TileId, Tree};
use crate::winmgr::{self, Hwnd, WinEvent};
use crate::{prof, sys};
use std::collections::HashSet;
use std::sync::{Arc, mpsc};
use gpui::prelude::FluentBuilder;
use gpui::*;
use hg_term::{ColorPalette, TerminalConfig, TerminalView};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub(crate) const GUTTER: f32 = 8.0;
const RADIUS: f32 = 14.0;
pub(crate) const BAR_H: f32 = 34.0;
const EDGE_ZONE: f32 = 40.0;

pub(crate) const TILE_BG: u32 = 0x0f1115;
pub(crate) const INK: u32 = 0xebe8e2;
pub(crate) const DIM: u32 = 0x8c909a;
pub(crate) const ACCENT: u32 = 0xa9b8ff;
pub(crate) const SURFACE_2: u32 = 0x16181e;

const SHAPES: [Option<f32>; 4] = [Some(16.0 / 9.0), Some(1.0), Some(9.0 / 16.0), None];

#[derive(Clone, Debug, Default)]
pub struct Opts {
    /// Test runs: no taskbar changes, no auto-tiling of existing windows, no z-order pinning.
    pub test: bool,
    pub demo: bool,
    pub adopt_test: bool,
    /// Test: open every widget and a menu.
    pub widgets_test: bool,
    pub agents_test: bool,
    pub tilectl_test: bool,
    pub rail_test: bool,
    pub layout_test: bool,
    /// Test: open the 3D overview after a few seconds.
    pub overview_test: bool,
    pub files_test: Option<String>,
    pub auto_exit: Option<u64>,
}

pub(crate) struct Tile {
    pub title: SharedString,
    pub aspect: Option<f32>,
    pub kind: Kind,
}

pub(crate) enum Kind {
    /// One or more terminal tabs.
    Term(crate::terms::Terms),
    /// A real Windows app window placed over this tile.
    Window { hwnd: Hwnd, saved: winmgr::Saved, applied: Option<[i32; 4]>, shown: bool, icon_key: String },
    Monitor,
    Agents,
    Viewfinder,
    Media,
}

impl Tile {
    fn focus_handle(&self, cx: &App) -> Option<FocusHandle> {
        match &self.kind {
            Kind::Term(tm) => Some(tm.view().read(cx).focus_handle().clone()),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Target {
    Swap(TileId),
    Split(TileId, Side),
    Edge { left: bool },
}

pub(crate) struct Drag {
    pub id: TileId,
    pub start: (f32, f32),
    pub pos: (f32, f32),
    pub on: bool,
    pub target: Option<Target>,
}

struct DivDrag {
    path: Vec<usize>,
    index: usize,
    horiz: bool,
    start: f32,
    wa: f32,
    wb: f32,
    fluid_span: f32,
    sum_w: f32,
    d: crate::layout::Divider,
}

pub struct Shell {
    pub(crate) tree: Tree,
    pub(crate) tiles: HashMap<TileId, Tile>,
    pub(crate) next_id: TileId,
    pub(crate) focus: Option<TileId>,
    pub(crate) focus_dirty: bool,
    pub(crate) zoom: Option<TileId>,
    pub(crate) drag: Option<Drag>,
    div_drag: Option<DivDrag>,
    pub(crate) disp: HashMap<TileId, Rect>,
    pub(crate) layout: Layout,
    pub(crate) bounds: Rect,
    last_tick: Instant,
    pub(crate) root_focus: FocusHandle,
    pub(crate) hwnd: Option<isize>,
    toast: Option<(SharedString, u64)>,
    toast_seq: u64,
    pub(crate) font_size: f32,
    /// A terminal started ahead of time so the next one opens instantly.
    pub(crate) spare: Option<(TileId, Tile)>,
    /// The terminal session host, once reached.
    pub(crate) host: Option<crate::host::Client>,
    pub(crate) host_failed: bool,
    pub(crate) next_tab: u64,
    /// Terminal tile whose shell picker is open.
    pub(crate) tab_menu: Option<TileId>,

    // desktop
    pub(crate) own_pid: u32,
    pub(crate) scale: f32,
    pub(crate) win_rx: Option<mpsc::Receiver<WinEvent>>,
    pub(crate) ext_drag: Option<Hwnd>,
    /// Rect of the window being dragged when the drag began (a changed size means a resize).
    pub(crate) ext_start: (i32, i32, i32, i32),
    /// The shell has risen under the dragged window.
    pub(crate) ext_raised: bool,
    /// Windows you sent back to Windows: auto-tiling leaves them alone.
    pub(crate) floating: HashSet<Hwnd>,
    /// Looks in a row that found a tiled window hidden by its own app.
    pub(crate) hidden_looks: HashMap<Hwnd, u8>,
    pub(crate) ext_target: Option<Target>,
    pub(crate) pending_launch: Option<Instant>,
    /// Normal Windows desktop (shell hidden, taskbar back). Toggled with Ctrl+Alt+Esc.
    pub(crate) desktop_mode: bool,
    pub(crate) dock_revealed: bool,
    pub(crate) dock_leave: Option<Instant>,
    /// Tests: keep the dock up regardless of the cursor.
    pub(crate) hold_dock: bool,
    pub(crate) test: bool,
    /// When set, only a window with this title is taken by a pending launch.
    pub(crate) pending_title: Option<String>,
    pub(crate) windows: Vec<WinInfo>,
    pub(crate) last_scan: Instant,
    pub(crate) last_fit: Instant,
    pub(crate) fit_tries: HashMap<Hwnd, ([i32; 4], u8)>,
    pub(crate) icons: HashMap<String, Arc<RenderImage>>,
    pub(crate) icon_requested: HashSet<String>,
    pub(crate) icon_tx: mpsc::Sender<IconReq>,
    pub(crate) icon_rx: mpsc::Receiver<(String, Option<winmgr::IconPixels>)>,
    pub(crate) stats: prof::Shared,
    pub(crate) stats_version: u64,
    /// GPU and CPU percent as last drawn in the top bar.
    pub(crate) readout: (i32, i32),

    // dock
    pub(crate) launcher: Launcher,
    pub(crate) menu: Option<crate::topbar::Menu>,
    /// Tiles taken out of the layout, waiting in the dock.
    pub(crate) minimized: Vec<TileId>,
    /// Tiles living as small windows in the right-hand rail.
    pub(crate) rail: Vec<TileId>,
    /// Tile whose shape menu is open.
    pub(crate) shape_menu: Option<TileId>,
    pub(crate) panel: Option<crate::topbar::Panel>,
    pub(crate) agents: crate::agents::Shared,
    pub(crate) day: crate::day::Shared,
    pub(crate) news_slot: u64,
    pub(crate) bin_armed: Option<Instant>,
    pub(crate) dock_menu: Option<crate::dockmenu::DockMenu>,
    pub(crate) dismissed: HashMap<String, u64>,
    pub(crate) refused: HashSet<Hwnd>,
    /// Chromium windows already nudged at their current tile rect (see fit_windows).
    pub(crate) nudged: HashSet<(Hwnd, [i32; 4])>,
    pub(crate) clipped: HashSet<Hwnd>,
    pub(crate) clip_told: HashSet<Hwnd>,
    pub(crate) pending_toast: Option<String>,
    pub(crate) pin_exes: HashMap<String, Option<String>>,
    pub(crate) pin_cycle: HashMap<String, usize>,
    /// Settings text being typed: the weather location.
    pub(crate) place_input: Option<String>,
    pub(crate) fast_exits: u32,
    pub(crate) store_apps: std::sync::Arc<parking_lot::Mutex<Option<Vec<AppEntry>>>>,
    pub(crate) control_rx: Option<std::sync::mpsc::Receiver<crate::control::Request>>,
    pub(crate) feed: crate::media::Feed,
    pub(crate) thumbs: crate::media::Thumbs,
    pub(crate) vf: crate::widgets::VfState,
    pub(crate) files: crate::files::FilesState,
    pub(crate) data_versions: (u64, u64, u64, u64),
    pub(crate) flashes: HashMap<TileId, Instant>,
    /// Steps the invaders in the Agents widget (12 per second, only while it's on screen).
    pub(crate) anim_tick: u64,
    /// Hour and minute last drawn, so the clock turns over even when nothing else moves.
    pub(crate) clock_minute: String,
    pub(crate) last_anim: Instant,
    pub(crate) pending_input: Vec<(Entity<TerminalView>, Vec<u8>)>,
    pub(crate) apps: Vec<AppEntry>,
    pub(crate) config: Config,
    /// The 3D overview of every window.
    pub(crate) ov: crate::overview::Overview,

    /// The space on screen, and the others (this one's entry is empty while it's up).
    pub(crate) space: usize,
    pub(crate) stowed: Vec<crate::spaces::Stowed>,
    /// After a switch, the focused app window gets the keyboard once it's back on screen.
    pub(crate) wake_focus: bool,
    pub(crate) palette: Option<crate::palette::Palette>,
    /// Terminal tiles whose agent is waiting for you: they glow amber.
    pub(crate) waiting: HashSet<TileId>,
    /// What the backdrop on screen was made for: style, picture, size in pixels.
    backdrop_for: (String, u32, u32),
    pub(crate) sprite_layer: Option<WeakEntity<crate::sprites::Layer>>,
}

fn palette() -> ColorPalette {
    ColorPalette::builder()
        .background(0x0f, 0x11, 0x15)
        .foreground(0xd8, 0xd5, 0xce)
        .cursor(0xeb, 0xe8, 0xe2)
        .black(0x1b, 0x1e, 0x24)
        .red(0xe8, 0x83, 0x7a)
        .green(0x9f, 0xcf, 0x8f)
        .yellow(0xe6, 0xc4, 0x7a)
        .blue(0x8f, 0xb0, 0xf0)
        .magenta(0xc9, 0xa3, 0xf0)
        .cyan(0x7f, 0xcf, 0xcf)
        .white(0xbf, 0xbc, 0xb5)
        .bright_black(0x54, 0x59, 0x63)
        .bright_red(0xf2, 0xa2, 0x9a)
        .bright_green(0xb8, 0xe0, 0xa8)
        .bright_yellow(0xf0, 0xd6, 0x9a)
        .bright_blue(0xa9, 0xb8, 0xff)
        .bright_magenta(0xdc, 0xbc, 0xff)
        .bright_cyan(0xa0, 0xe0, 0xe0)
        .bright_white(0xeb, 0xe8, 0xe2)
        .build()
}

pub(crate) fn term_config(font_size: f32) -> TerminalConfig {
    TerminalConfig {
        font_family: "Cascadia Mono".into(),
        font_size: px(font_size),
        cols: 120,
        rows: 40,
        scrollback: 20_000,
        line_height_multiplier: 1.22,
        padding: Edges { top: px(BAR_H), right: px(14.0), bottom: px(12.0), left: px(16.0) },
        colors: palette(),
        clear_background: true,
    }
}

fn shrink(r: Rect, s: f32) -> Rect {
    let (cx, cy) = r.center();
    Rect { x: cx - r.w * s / 2.0, y: cy - r.h * s / 2.0, w: r.w * s, h: r.h * s }
}

fn shape_name(a: Option<f32>) -> &'static str {
    match a {
        None => "stretchy",
        Some(a) if (a - 16.0 / 9.0).abs() < 0.01 => "16:9",
        Some(a) if (a - 1.0).abs() < 0.01 => "1:1",
        Some(a) if (a - 9.0 / 16.0).abs() < 0.01 => "9:16",
        Some(_) => "custom",
    }
}

impl Shell {
    pub fn new(opts: Opts, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let root_focus = cx.focus_handle();
        window.focus(&root_focus);
        let (icon_tx, icon_rx) = crate::desktop::start_icon_worker();
        let apps_list = crate::showcase::stock(apps::scan());
        let mut config = if crate::showcase::on() { Config::default() } else { Config::load() };
        config.seed_pins(&apps_list);
        let mut s = Shell {
            tree: Tree::default(),
            tiles: HashMap::new(),
            next_id: 1,
            focus: None,
            focus_dirty: false,
            zoom: None,
            drag: None,
            div_drag: None,
            disp: HashMap::new(),
            layout: Layout::default(),
            bounds: Rect::default(),
            last_tick: Instant::now(),
            root_focus,
            hwnd: sys::hwnd(window),
            toast: None,
            toast_seq: 0,
            font_size: config.font_size.clamp(8.0, 32.0),
            spare: None,
            host: None,
            host_failed: false,
            next_tab: 0,
            tab_menu: None,
            own_pid: std::process::id(),
            scale: window.scale_factor(),
            win_rx: Some(winmgr::install_hooks()),
            ext_drag: None,
            ext_start: (0, 0, 0, 0),
            ext_raised: false,
            floating: HashSet::new(),
            hidden_looks: HashMap::new(),
            ext_target: None,
            pending_launch: None,
            desktop_mode: false,
            dock_revealed: false,
            dock_leave: None,
            hold_dock: false,
            test: opts.test,
            pending_title: None,
            windows: Vec::new(),
            last_scan: Instant::now() - Duration::from_secs(5),
            last_fit: Instant::now(),
            fit_tries: HashMap::new(),
            icons: HashMap::new(),
            icon_requested: HashSet::new(),
            icon_tx,
            icon_rx,
            stats: prof::start(),
            stats_version: 0,
            readout: (-1, -1),
            launcher: Launcher::default(),
            menu: None,
            minimized: Vec::new(),
            rail: Vec::new(),
            shape_menu: None,
            panel: None,
            agents: crate::agents::start(),
            day: crate::day::start(),
            news_slot: 0,
            bin_armed: None,
            dock_menu: None,
            dismissed: HashMap::new(),
            refused: HashSet::new(),
            clipped: HashSet::new(),
            nudged: HashSet::new(),
            clip_told: HashSet::new(),
            pending_toast: None,
            pin_exes: HashMap::new(),
            pin_cycle: HashMap::new(),
            place_input: None,
            fast_exits: 0,
            store_apps: {
                let slot = std::sync::Arc::new(parking_lot::Mutex::new(None));
                let fill = slot.clone();
                std::thread::spawn(move || *fill.lock() = Some(crate::showcase::stock(apps::scan_store())));
                slot
            },
            control_rx: crate::control::start(),
            feed: crate::media::start_feed(),
            thumbs: crate::media::Thumbs::start(),
            vf: Default::default(),
            files: crate::files::FilesState::new(),
            data_versions: (0, 0, 0, 0),
            flashes: HashMap::new(),
            anim_tick: 0,
            clock_minute: String::new(),
            last_anim: Instant::now(),
            pending_input: Vec::new(),
            apps: apps_list,
            config,
            ov: Default::default(),
            space: 0,
            stowed: (0..crate::spaces::SPACES).map(|_| Default::default()).collect(),
            wake_focus: false,
            palette: None,
            waiting: HashSet::new(),
            backdrop_for: Default::default(),
            sprite_layer: None,
        };
        crate::glass::set_level(&s.config.glass);
        let pins = s.config.pins.clone();
        for p in pins {
            s.request_icon(IconReq::File(p));
        }
        // Closing the shell hands every tiled window back to Windows.
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |s, _| s.release_all()).ok();
            true
        });
        s.bounds = s.viewport_bounds(window);
        // Terminals live in the session host. Already running: reattach now; otherwise start it
        // in the background and open (or bring back) terminals when it answers.
        match crate::host::Client::running() {
            Some(c) => {
                s.host = Some(c);
                s.reattach_now(window, cx);
            }
            None => s.start_host(window, cx),
        }
        if !s.test {
            if let Some(h) = s.hwnd {
                sys::install_layer(h);
            }
            s.enter_shell_mode(true, cx);
        }
        if opts.demo {
            s.run_demo(window, cx);
        }
        if crate::showcase::on() {
            s.setup_showcase(window, cx);
        }
        if opts.widgets_test {
            for w in [crate::widgets::Widget::Viewfinder, crate::widgets::Widget::Media, crate::widgets::Widget::Agents] {
                s.add_widget(w);
            }
            s.menu = Some(crate::topbar::Menu::App);
            s.files_go(crate::files::Place::Recent, false, cx);
        }
        if let Some(dir) = opts.files_test.clone() {
            let id = s.add_widget(crate::widgets::Widget::Media);
            s.zoom = Some(id);
            s.files_go(crate::files::Place::Dir(dir.into()), false, cx);
            s.files.selected = s
                .files
                .entries
                .iter()
                .find(|e| e.kind == crate::media::MediaKind::Video)
                .map(|e| e.path.clone());
        }
        if opts.tilectl_test {
            let term = s.focus.unwrap_or(1);
            let vf = s.add_widget(crate::widgets::Widget::Viewfinder);
            let mon = s.add_widget(crate::widgets::Widget::Monitor);
            let ag = s.add_widget(crate::widgets::Widget::Agents);
            s.toggle_rail(mon, cx);
            s.toggle_rail(ag, cx);
            s.new_terminal(window, cx);
            if let Some(t2) = s.focus {
                s.minimize(t2, cx);
            }
            let _ = vf;
            s.dock_revealed = true;
            s.shape_menu = Some(term);
            s.focus = Some(term);
        }
        if opts.rail_test {
            for w in [crate::widgets::Widget::Viewfinder, crate::widgets::Widget::Agents, crate::widgets::Widget::Media] {
                let id = s.add_widget(w);
                s.toggle_rail(id, cx);
            }
            s.files_go(crate::files::Place::Dir(std::env::var("HG_TEST_DIR").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir())), false, cx);
        }
        if crate::dev_flag("--mon") {
            let id = s.add_widget(crate::widgets::Widget::Monitor);
            s.zoom = Some(id);
        }
        if crate::dev_flag("--settings") {
            s.panel = Some(crate::topbar::Panel::Settings);
        }
        if crate::dev_flag("--apps") {
            s.launcher.open = true;
            s.relayout();
        }
        if opts.layout_test {
            // Save a layout with a widget in the rail, scramble, then restore it.
            let ag = s.add_widget(crate::widgets::Widget::Agents);
            let fl = s.add_widget(crate::widgets::Widget::Media);
            s.toggle_rail(ag, cx);
            if let Some(t) = s.tiles.get_mut(&fl) {
                t.aspect = Some(1.0);
            }
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                this.update_in(cx, |s, window, cx| {
                    s.save_layout(cx);
                    s.toggle_rail(ag, cx);
                    s.minimize(fl, cx);
                    s.new_terminal(window, cx);
                })
                .ok();
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                this.update_in(cx, |s, window, cx| {
                    s.restore_layout(0, window, cx);
                    s.panel = Some(crate::topbar::Panel::Layouts);
                })
                .ok();
            })
            .detach();
        }
        s.overview_warm(cx);
        if opts.overview_test {
            s.overview_test(window, cx);
        }
        if opts.agents_test {
            let id = s.add_widget(crate::widgets::Widget::Agents);
            s.zoom = Some(id);
            s.hold_dock = true;
            if crate::dev_flag("--menu") {
                s.dock_menu = Some(crate::dockmenu::DockMenu { x: 760.0, target: crate::dockmenu::Target::Widget(crate::widgets::Widget::Agents) });
            }
        }
        if opts.adopt_test {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(2500)).await;
                this.update(cx, |s, cx| {
                    let exe = std::env::current_exe().unwrap_or_default().to_string_lossy().to_string();
                    if winmgr::launch_args(&exe, "--dummy-window") {
                        s.pending_launch = Some(Instant::now() + Duration::from_secs(10));
                        s.pending_title = Some("hg-dummy".into());
                    }
                    s.add_widget(crate::widgets::Widget::Monitor);
                    s.add_widget(crate::widgets::Widget::Agents);
                    s.add_widget(crate::widgets::Widget::Viewfinder);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        if let Some(secs) = opts.auto_exit {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(secs)).await;
                this.update(cx, |s, _| s.release_all()).ok();
                std::process::exit(0);
            })
            .detach();
        }
        s
    }

    fn viewport_bounds(&self, window: &Window) -> Rect {
        let vp = window.viewport_size();
        let (w, h): (f32, f32) = (vp.width.into(), vp.height.into());
        let bottom = if self.dock_visible() { DOCK_H } else { crate::dock::HANDLE_H };
        let top = crate::topbar::TOP_H;
        Rect { x: GUTTER, y: top, w: w - 2.0 * GUTTER, h: h - top - bottom }
    }

    pub(crate) fn dock_visible(&self) -> bool {
        !self.config.dock_autohide || self.dock_revealed || self.launcher.open || self.hold_dock || self.dock_menu.is_some()
    }

    pub(crate) fn toggle_dock_autohide(&mut self, cx: &mut Context<Self>) {
        self.config.dock_autohide = !self.config.dock_autohide;
        self.config.save();
        self.dock_revealed = false;
        let msg = if self.config.dock_autohide {
            "Dock hides. Touch the bottom edge to bring it up. Alt+D to keep it."
        } else {
            "Dock stays visible."
        };
        self.show_toast_for(msg, 3000, cx);
    }

    pub(crate) fn relayout(&mut self) {
        // The side rail takes a fixed column on the right; the tree fills the rest.
        let mut main = self.bounds;
        if !self.rail.is_empty() {
            main.w -= crate::tilectl::RAIL_W + GUTTER;
        }
        // The apps panel opens on the left and pushes the tiles over.
        if self.launcher.open {
            main.x += crate::tilectl::RAIL_W + GUTTER;
            main.w -= crate::tilectl::RAIL_W + GUTTER;
        }
        let tiles = &self.tiles;
        self.layout = self.tree.layout(main, &Params::default(), &|id| tiles.get(&id).and_then(|t| t.aspect));
        let rail = self.rail_rects(self.bounds);
        self.layout.rects.extend(rail);
    }

    // ---------- tiles ----------

    pub(crate) fn make_terminal(&mut self, cx: &mut Context<Self>) -> Option<(TileId, Tile)> {
        let tab = self.make_tab(None, cx)?;
        Some(self.tile_of(tab))
    }

    /// Start the next terminal in the background, a moment after the current one opened.
    /// A terminal that dies within seconds of starting means its shell can't run here (no WSL
    /// distro, say). After three in a row, stop pre-starting spares and say what to change.
    pub(crate) fn note_exit(&mut self, born: Option<std::time::SystemTime>, cx: &mut Context<Self>) {
        let quick = born.and_then(|b| b.elapsed().ok()).is_some_and(|d| d.as_secs() < 3);
        if quick {
            self.fast_exits += 1;
            if self.fast_exits == 3 {
                self.show_toast_for(
                    format!("New terminals close right away ({}). Pick another shell in Settings.", self.config.shell),
                    6000,
                    cx,
                );
            }
        } else {
            self.fast_exits = 0;
        }
    }

    pub(crate) fn refill_spare(&mut self, cx: &mut Context<Self>) {
        if self.spare.is_some() || self.fast_exits >= 3 {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            this.update(cx, |s, cx| {
                if s.spare.is_none() {
                    s.spare = s.make_terminal(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_terminal_id(window, cx);
    }

    /// A new terminal beside the focused tile; its id, when it started.
    pub(crate) fn new_terminal_id(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<TileId> {
        let made = match self.spare.take() {
            Some(s) => Some(s),
            None => self.make_terminal(cx),
        };
        let (id, tile) = made?;
        claim_tile(&tile);
        self.tiles.insert(id, tile);
        self.place_new(id);
        self.zoom = None;
        self.set_focus(id, window, cx);
        self.refill_spare(cx);
        Some(id)
    }

    /// A terminal tile that isn't placed anywhere yet (layout restore places it).
    pub(crate) fn spawn_terminal_tile(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<TileId> {
        let made = match self.spare.take() {
            Some(s) => Some(s),
            None => self.make_terminal(cx),
        };
        let (id, tile) = made?;
        claim_tile(&tile);
        self.tiles.insert(id, tile);
        self.refill_spare(cx);
        Some(id)
    }

    /// Dwindle placement: split the focused tile along its longer side.
    pub(crate) fn place_new(&mut self, id: TileId) {
        let target = self.focus.filter(|f| self.tree.contains(*f));
        match target.and_then(|f| self.layout.rect(f).map(|r| (f, r))) {
            Some((f, r)) => {
                let side = if r.w >= r.h * 1.2 { Side::Right } else { Side::Bottom };
                self.tree.insert_at(id, f, side);
            }
            None => self.tree.push_edge(id, false),
        }
        self.relayout();
    }

    /// Close a tile. Terminals end; apps get a real close request, the same as their own X
    /// (so they can still ask about unsaved work).
    pub(crate) fn close_tile(&mut self, id: TileId, cx: &mut Context<Self>) {
        if self.spare.as_ref().is_some_and(|(sid, _)| *sid == id) {
            if let Some((_, Tile { kind: Kind::Term(tm), .. })) = self.spare.take() {
                tm.tabs.iter().for_each(crate::terms::end_tab);
            }
            self.refill_spare(cx);
            return;
        }
        if let Some(Tile { kind: Kind::Term(tm), .. }) = self.tiles.get(&id) {
            tm.tabs.iter().for_each(crate::terms::end_tab);
        }
        if let Some(Tile { kind: Kind::Window { hwnd, .. }, .. }) = self.tiles.get(&id) {
            if winmgr::is_window(*hwnd) {
                // Ask, then wait for the answer: the tile goes when the window does. An app that
                // asks about unsaved work and gets "Cancel" keeps its tile (it used to end up
                // floating, or hidden with nothing tracking it).
                winmgr::close(*hwnd);
                return;
            }
        }
        self.remove_tile(id, cx);
    }

    /// Hand an app window back to Windows without closing it.
    pub(crate) fn release_tile(&mut self, id: TileId, cx: &mut Context<Self>) {
        if !matches!(self.tiles.get(&id).map(|t| &t.kind), Some(Kind::Window { .. })) {
            return;
        }
        if let Some(Tile { kind: Kind::Window { hwnd, .. }, .. }) = self.tiles.get(&id) {
            self.floating.insert(*hwnd);
        }
        self.release_window(id);
        self.remove_tile(id, cx);
    }

    /// Drop a tile from the layout without touching any window it holds.
    pub(crate) fn remove_tile(&mut self, id: TileId, cx: &mut Context<Self>) {
        if !self.tiles.contains_key(&id) {
            return;
        }
        // Any drag in flight refers to the old tree.
        if self.drag.as_ref().is_some_and(|d| d.id == id) {
            self.drag = None;
        }
        self.div_drag = None;
        if let Some(Tile { kind: Kind::Window { hwnd, .. }, .. }) = self.tiles.get(&id) {
            if self.clipped.remove(hwnd) {
                winmgr::unclip(*hwnd);
            }
            winmgr::forget_managed(*hwnd);
        }
        self.minimized.retain(|x| *x != id);
        self.rail.retain(|x| *x != id);
        self.unstow(id);
        if self.shape_menu == Some(id) {
            self.shape_menu = None;
        }
        // A dock menu left open may point at this tile.
        self.dock_menu = None;
        let old = self.layout.rect(id);
        self.tree.remove(id);
        self.tiles.remove(&id);
        self.disp.remove(&id);
        if self.zoom == Some(id) {
            self.zoom = None;
        }
        self.relayout();
        if self.focus == Some(id) {
            // A tile that had no place on screen (minimized, behind a filled one) has no
            // neighbor to hand the keyboard to: take any tile rather than none.
            self.focus = old.and_then(|r| self.nearest(r, |_| true)).or_else(|| self.layout.rects.first().map(|(id, _)| *id));
            self.focus_dirty = true;
        }
        cx.notify();
    }

    fn nearest(&self, r: Rect, keep: impl Fn(TileId) -> bool) -> Option<TileId> {
        let (cx, cy) = r.center();
        self.layout
            .rects
            .iter()
            .filter(|(id, _)| keep(*id))
            .min_by(|a, b| {
                let da = (a.1.center().0 - cx).hypot(a.1.center().1 - cy);
                let db = (b.1.center().0 - cx).hypot(b.1.center().1 - cy);
                da.total_cmp(&db)
            })
            .map(|(id, _)| *id)
    }

    pub(crate) fn cancel_drags(&mut self) {
        self.drag = None;
        self.div_drag = None;
    }

    pub(crate) fn set_focus(&mut self, id: TileId, window: &mut Window, cx: &mut Context<Self>) {
        // A tile on another space: go there first.
        if let Some(n) = self.space_of(id) {
            self.go_space(n, cx);
        }
        self.focus = Some(id);
        if let Some(t) = self.tiles.get(&id) {
            match (&t.kind, t.focus_handle(cx)) {
                (_, Some(h)) => window.focus(&h),
                (Kind::Window { hwnd, .. }, None) => winmgr::activate(*hwnd),
                _ => window.focus(&self.root_focus),
            }
        }
        cx.notify();
    }

    pub(crate) fn set_font_size(&mut self, fs: f32, cx: &mut Context<Self>) {
        self.font_size = fs.clamp(8.0, 32.0);
        let fs = self.font_size;
        for t in self.tiles.values() {
            let Kind::Term(tm) = &t.kind else { continue };
            for tab in &tm.tabs {
                tab.view.update(cx, |v, cx| v.update_config(term_config(fs), cx));
            }
        }
        self.config.font_size = fs;
        self.config.save();
        cx.notify();
    }

    /// Light a tile up briefly so the eye finds it.
    pub(crate) fn flash(&mut self, id: TileId) {
        self.flashes.insert(id, Instant::now());
    }

    pub(crate) fn send_to_term(&mut self, id: TileId, bytes: &[u8]) {
        if let Some(Tile { kind: Kind::Term(tm), .. }) = self.tiles.get(&id) {
            let view = tm.view().clone();
            let bytes = bytes.to_vec();
            self.pending_input.push((view, bytes));
        }
    }

    pub(crate) fn show_toast(&mut self, msg: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.show_toast_for(msg, 1800, cx);
    }

    pub(crate) fn show_toast_for(&mut self, msg: impl Into<SharedString>, ms: u64, cx: &mut Context<Self>) {
        self.toast_seq += 1;
        let seq = self.toast_seq;
        self.toast = Some((msg.into(), seq));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            this.update(cx, |s, cx| {
                if s.toast.as_ref().map(|t| t.1) == Some(seq) {
                    s.toast = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // ---------- global hotkey ----------

    /// Ctrl+Alt+T: bring the shell forward with a fresh terminal, ready to type.
    pub fn summon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_overview();
        if self.desktop_mode {
            self.enter_shell_mode(false, cx);
        } else if let Some(h) = self.hwnd {
            sys::show(h);
        }
        self.new_terminal(window, cx);
    }

    /// Ctrl+Alt+Esc (or Ctrl+Alt+Space): switch between the shell and the normal Windows desktop.
    pub fn toggle_visible(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.desktop_mode {
            self.enter_shell_mode(false, cx);
            self.focus_dirty = true;
            if self.tree.is_empty() {
                self.new_terminal(window, cx);
            }
        } else {
            self.enter_desktop_mode(cx);
        }
        cx.notify();
    }

    pub(crate) fn enter_shell_mode(&mut self, first: bool, cx: &mut Context<Self>) {
        self.desktop_mode = false;
        let Some(h) = self.hwnd else { return };
        sys::show(h);
        if self.test {
            return;
        }
        sys::set_layer(h, sys::Layer::Bottom);
        if self.config.hide_taskbar {
            sys::hide_taskbars_on(winmgr::window_rect(h));
        }
        // Everything already open on this monitor joins the layout.
        if self.config.auto_tile {
            self.adopt_monitor_windows(cx);
        }
        let ids: Vec<TileId> = self.tiles.keys().copied().collect();
        for id in ids {
            self.force_place(id);
        }
        let msg = if first {
            "Shell mode. Ctrl+Alt+Esc switches to the normal desktop and back."
        } else {
            "Shell mode. Ctrl+Alt+Esc for the normal desktop."
        };
        self.show_toast_for(msg, 5000, cx);
    }

    pub(crate) fn enter_desktop_mode(&mut self, cx: &mut Context<Self>) {
        self.cancel_overview();
        self.desktop_mode = true;
        self.close_launcher(cx);
        // Apps hidden by zoom or minimized to the dock would vanish on the normal desktop.
        for t in self.tiles.values_mut() {
            if let Kind::Window { hwnd, shown, applied, .. } = &mut t.kind {
                if !*shown {
                    winmgr::set_visible(*hwnd, true);
                    *shown = true;
                    *applied = None;
                }
            }
        }
        if let Some(h) = self.hwnd {
            sys::set_layer(h, sys::Layer::Free);
            sys::hide(h);
        }
        if !self.test {
            sys::show_taskbars();
        }
    }

    // ---------- keys ----------

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        let key = k.key.as_str();

        if self.ov.active() && self.overview_key(ev, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.palette_key(ev, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.launcher_key(ev, cx) {
            cx.stop_propagation();
            return;
        }
        if self.files_key(ev, cx) {
            cx.stop_propagation();
            return;
        }
        if self.settings_key(ev, cx) {
            cx.stop_propagation();
            return;
        }
        if key == "escape" && self.tab_menu.is_some() {
            self.tab_menu = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        // Tabs in terminal tiles.
        if m.control && m.shift && !m.alt && key == "t" {
            if let Some(f) = self.focus.filter(|f| matches!(self.tiles.get(f).map(|t| &t.kind), Some(Kind::Term(_)))) {
                self.new_tab(f, None, window, cx);
                cx.stop_propagation();
                return;
            }
        }
        if m.control && m.shift && !m.alt && key == "w" {
            let cur = self.focus.and_then(|f| self.tiles.get(&f)).and_then(|t| match &t.kind {
                Kind::Term(tm) => Some(tm.cur().key),
                _ => None,
            });
            if let Some(k) = cur {
                self.close_tab(k, true, cx);
                cx.stop_propagation();
                return;
            }
        }
        if m.control && !m.alt && key == "tab" && self.cycle_tab(m.shift, window, cx) {
            cx.stop_propagation();
            return;
        }
        if m.control && !m.alt && !m.shift && key.len() == 1 && key.as_bytes()[0].is_ascii_digit() && key != "0" {
            // Ctrl+1..9: jump to a tab (only when the tile has tabs, so shells still get Ctrl+digits otherwise).
            let n = (key.as_bytes()[0] - b'1') as usize;
            if let Some(f) = self.focus {
                if let Some(Tile { kind: Kind::Term(tm), .. }) = self.tiles.get(&f) {
                    if tm.tabs.len() > 1 && n < tm.tabs.len() {
                        self.select_tab(f, n, window, cx);
                        cx.stop_propagation();
                        return;
                    }
                }
            }
        }
        if key == "escape" && self.shape_menu.is_some() {
            self.shape_menu = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if key == "escape" && (self.menu.is_some() || self.panel.is_some()) {
            self.close_overlays(cx);
            cx.stop_propagation();
            return;
        }
        if m.control && !m.alt && key == "," {
            self.panel = Some(crate::topbar::Panel::Settings);
            window.focus(&self.root_focus);
            cx.stop_propagation();
            cx.notify();
            return;
        }

        if key == "escape" && (self.drag.is_some() || self.div_drag.is_some()) {
            self.drag = None;
            self.div_drag = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Copy the selection; with nothing selected Ctrl+C still reaches the shell.
        if m.control && !m.alt && key == "c" {
            let view = match self.focus.and_then(|f| self.tiles.get(&f)).map(|t| &t.kind) {
                Some(Kind::Term(tm)) => Some(tm.view().clone()),
                _ => None,
            };
            if let Some(view) = view {
                if let Some(text) = view.read(cx).selection_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    view.update(cx, |v, cx| v.clear_selection(cx));
                    cx.stop_propagation();
                    return;
                }
            }
            if m.shift {
                cx.stop_propagation();
                return;
            }
        }

        // Paste into the focused terminal.
        if m.control && !m.alt && key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                if let Some(Kind::Term(tm)) = self.focus.and_then(|f| self.tiles.get(&f)).map(|t| &t.kind) {
                    tm.view().update(cx, |v, cx| v.paste(&text, cx));
                }
            }
            cx.stop_propagation();
            return;
        }

        // Font size for every terminal.
        if m.control && !m.alt && (key == "=" || key == "+" || key == "-" || key == "0") {
            let fs = match key {
                "-" => self.font_size - 1.0,
                "0" => 14.0,
                _ => self.font_size + 1.0,
            };
            self.set_font_size(fs, cx);
            cx.stop_propagation();
            return;
        }

        if !(m.alt && !m.control && !m.platform) {
            return;
        }
        let dir_key = matches!(key, "left" | "right" | "up" | "down");
        match key {
            "enter" if !m.shift => self.new_terminal(window, cx),
            "w" => {
                if let Some(f) = self.focus {
                    self.close_tile(f, cx);
                }
            }
            "z" => {
                self.zoom = if self.zoom.is_some() { None } else { self.focus };
                cx.notify();
            }
            "s" => self.cycle_shape(cx),
            "k" => self.toggle_palette(window, cx),
            "space" => {
                if self.launcher.open {
                    self.close_launcher(cx);
                } else {
                    self.open_launcher(window, cx);
                }
            }
            "p" => self.toggle_widget(crate::widgets::Widget::Monitor, window, cx),
            "g" => self.toggle_widget(crate::widgets::Widget::Agents, window, cx),
            "v" => self.toggle_widget(crate::widgets::Widget::Viewfinder, window, cx),
            "m" => self.toggle_widget(crate::widgets::Widget::Media, window, cx),
            "d" => self.toggle_dock_autohide(cx),
            "o" => self.toggle_overview(window, cx),
            "h" => {
                if let Some(f) = self.focus {
                    self.minimize(f, cx);
                }
            }
            "r" => {
                if let Some(f) = self.focus {
                    self.toggle_rail(f, cx);
                }
            }
            "l" if m.shift => {
                self.panel = Some(crate::topbar::Panel::Layouts);
                window.focus(&self.root_focus);
                cx.notify();
            }
            "l" => self.save_layout(cx),
            "b" => {
                if let Some(f) = self.focus {
                    self.release_tile(f, cx);
                }
            }
            "q" => self.enter_desktop_mode(cx),
            _ if dir_key => {
                if let Some(n) = self.neighbor(key) {
                    if m.shift {
                        if let Some(f) = self.focus {
                            self.swap_tiles(f, n);
                            self.relayout();
                            cx.notify();
                        }
                    } else {
                        self.set_focus(n, window, cx);
                    }
                }
            }
            _ if self.space_key(ev, cx) => {}
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Trade the places of two tiles, wherever each lives (layout or side rail).
    pub(crate) fn swap_tiles(&mut self, a: TileId, b: TileId) {
        let slot = |rail: &[TileId], id: TileId| rail.iter().position(|x| *x == id);
        match (slot(&self.rail, a), slot(&self.rail, b)) {
            (None, None) => self.tree.swap(a, b),
            (Some(i), Some(j)) => self.rail.swap(i, j),
            // One in the rail, one in the layout: the layout leaf takes the rail tile's id and
            // the rail slot takes the other. (Swapping in the tree alone lost the layout tile.)
            (Some(i), None) => {
                self.tree.swap(b, a);
                self.rail[i] = b;
            }
            (None, Some(j)) => {
                self.tree.swap(a, b);
                self.rail[j] = a;
            }
        }
        self.force_place(a);
        self.force_place(b);
    }

    pub(crate) fn cycle_shape(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.focus else { return };
        let Some(t) = self.tiles.get_mut(&f) else { return };
        let i = SHAPES.iter().position(|s| match (s, t.aspect) {
            (None, None) => true,
            (Some(a), Some(b)) => (a - b).abs() < 0.01,
            _ => false,
        });
        t.aspect = SHAPES[(i.map(|i| i + 1).unwrap_or(0)) % SHAPES.len()];
        let name = shape_name(t.aspect);
        self.relayout();
        self.show_toast(format!("Shape: {name}"), cx);
    }

    fn neighbor(&self, dir: &str) -> Option<TileId> {
        let f = self.focus?;
        let r = self.layout.rect(f)?;
        let (cx, cy) = r.center();
        let mut best = None;
        let mut bs = f32::INFINITY;
        for (id, q) in &self.layout.rects {
            if *id == f {
                continue;
            }
            let (x, y) = q.center();
            let (dx, dy) = (x - cx, y - cy);
            let (along, across) = match dir {
                "left" => (-dx, dy.abs()),
                "right" => (dx, dy.abs()),
                "up" => (-dy, dx.abs()),
                _ => (dy, dx.abs()),
            };
            if along <= 4.0 {
                continue;
            }
            let s = along + across * 2.0;
            if s < bs {
                bs = s;
                best = Some(*id);
            }
        }
        best
    }

    // ---------- mouse ----------

    fn begin_drag(&mut self, id: TileId, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let p = (pos.x.into(), pos.y.into());
        self.drag = Some(Drag { id, start: p, pos: p, on: false, target: None });
        cx.notify();
    }

    pub(crate) fn target_at(&self, src: TileId, x: f32, y: f32) -> Option<Target> {
        let b = self.bounds;
        if x < b.x + EDGE_ZONE {
            return Some(Target::Edge { left: true });
        }
        if x > b.x + b.w - EDGE_ZONE {
            return Some(Target::Edge { left: false });
        }
        for (id, r) in &self.layout.rects {
            if *id == src || !r.contains(x, y) {
                continue;
            }
            let u = (x - r.x) / r.w;
            let v = (y - r.y) / r.h;
            if (u - 0.5).abs() < 0.22 && (v - 0.5).abs() < 0.22 {
                return Some(Target::Swap(*id));
            }
            let d = [(Side::Left, u), (Side::Right, 1.0 - u), (Side::Top, v), (Side::Bottom, 1.0 - v)];
            let side = d.iter().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0;
            return Some(Target::Split(*id, side));
        }
        None
    }

    fn on_move(&mut self, ev: &MouseMoveEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let (x, y): (f32, f32) = (ev.position.x.into(), ev.position.y.into());
        if ev.pressed_button != Some(MouseButton::Left) {
            self.finish(cx);
            return;
        }
        if let Some(d) = &self.div_drag {
            let delta = (if d.horiz { x } else { y }) - d.start;
            if !(d.d.fluid_a && d.d.fluid_b) {
                // A fixed-shape tile on either side: reshape it to the new span. A stretchy
                // neighbor absorbs the difference on its own.
                let dv = d.d.clone();
                let min = if dv.horiz { 160.0 } else { 120.0 };
                let (lo, hi) = (min - dv.span_a, dv.span_b - min);
                if !(lo <= hi) || !delta.is_finite() {
                    return;
                }
                let delta = delta.clamp(lo, hi);
                let to_aspect = |span: f32| if dv.horiz { span / dv.cross.max(1.0) } else { dv.cross / span.max(1.0) };
                if let Some(a) = dv.leaf_a {
                    if let Some(t) = self.tiles.get_mut(&a) {
                        t.aspect = Some(to_aspect(dv.span_a + delta));
                    }
                }
                if let Some(b) = dv.leaf_b {
                    if let Some(t) = self.tiles.get_mut(&b) {
                        t.aspect = Some(to_aspect(dv.span_b - delta));
                    }
                }
                self.relayout();
                cx.notify();
                return;
            }
            let dw = delta * d.sum_w / d.fluid_span.max(1.0);
            let tot = d.wa + d.wb;
            let min = tot * 0.12;
            let a = (d.wa + dw).clamp(min, tot - min);
            let (path, index) = (d.path.clone(), d.index);
            if let Some(ch) = self.tree.split_at_mut(&path) {
                if index + 1 < ch.len() {
                    ch[index].set_weight(a);
                    ch[index + 1].set_weight(tot - a);
                }
            }
            self.relayout();
            cx.notify();
            return;
        }
        let Some(d) = &mut self.drag else { return };
        d.pos = (x, y);
        if !d.on && (x - d.start.0).hypot(y - d.start.1) < 6.0 {
            return;
        }
        let was_on = d.on;
        d.on = true;
        let id = d.id;
        if !was_on {
            self.set_layer(sys::Layer::Top);
        }
        let t = self.target_at(id, x, y);
        if let Some(d) = &mut self.drag {
            d.target = t;
        }
        cx.notify();
    }

    fn on_up(&mut self, _ev: &MouseUpEvent, _w: &mut Window, cx: &mut Context<Self>) {
        self.finish(cx);
    }

    pub(crate) fn finish(&mut self, cx: &mut Context<Self>) {
        self.set_layer(sys::Layer::Bottom);
        if self.div_drag.take().is_some() {
            cx.notify();
        }
        let Some(d) = self.drag.take() else { return };
        if d.on {
            if let Some(t) = d.target {
                self.drop_tile(d.id, t);
            }
        }
        cx.notify();
    }

    /// Move the shell surface in the window stack (no-op in test runs and desktop mode).
    pub(crate) fn set_layer(&self, layer: sys::Layer) {
        if self.test || self.desktop_mode {
            return;
        }
        if let Some(h) = self.hwnd {
            sys::set_layer(h, layer);
        }
    }

    pub(crate) fn drop_tile(&mut self, id: TileId, t: Target) {
        if !self.tiles.contains_key(&id) {
            return;
        }
        let target = match t {
            Target::Swap(o) | Target::Split(o, _) => Some(o),
            Target::Edge { .. } => None,
        };
        // Dropping onto a rail tile sends this one to the rail too.
        if let Some(o) = target.filter(|o| self.rail.contains(o)) {
            if o != id && !self.rail.contains(&id) {
                self.tree.remove(id);
                let at = self.rail.iter().position(|x| *x == o).unwrap_or(0);
                self.rail.insert(at, id);
            }
            self.relayout();
            return;
        }
        // Dragging a rail tile into the main area takes it off the rail.
        if self.rail.contains(&id) {
            self.rail.retain(|x| *x != id);
            if let Target::Swap(o) = t {
                let r = self.layout.rect(o).unwrap_or_default();
                let side = if r.w >= r.h * 1.2 { Side::Right } else { Side::Bottom };
                if !self.tree.insert_at(id, o, side) {
                    self.tree.push_edge(id, false);
                }
                self.relayout();
                return;
            }
        }
        match t {
            Target::Swap(other) => self.tree.swap(id, other),
            Target::Split(other, side) => {
                if other == id {
                    return;
                }
                self.tree.remove(id);
                if !self.tree.insert_at(id, other, side) {
                    self.tree.push_edge(id, false);
                }
            }
            Target::Edge { left } => {
                self.tree.remove(id);
                self.tree.push_edge(id, left);
            }
        }
        self.relayout();
    }

    /// Press-image arrangement: agents, two terminals, the Viewfinder as the hero, Files, and
    /// Monitor in the side rail. Everything shown is fictional (see showcase.rs).
    fn setup_showcase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::layout::{Dir, Node};
        use crate::widgets::Widget;
        self.config.pins = crate::showcase::pins(&self.apps);
        self.config.files_places.clear();
        self.config.weather = Some(crate::apps::Place { name: "Lisbon".into(), lat: 38.72, lon: -9.14 });
        self.config.dock_autohide = false;
        self.hold_dock = true;
        // Both terminals made here: the startup terminal arrives later, once the host answers.
        let Some(term_a) = self.spawn_terminal_tile(window, cx) else { return };
        let term_b = self.spawn_terminal_tile(window, cx);
        let ag = self.add_widget(Widget::Agents);
        let vf = self.add_widget(Widget::Viewfinder);
        let fl = self.add_widget(Widget::Media);
        let mon = self.add_widget(Widget::Monitor);
        let mut terms = vec![Node::leaf(term_a)];
        if let Some(b) = term_b {
            terms.push(Node::leaf(b));
        }
        self.tree.root = Node::Split {
            dir: Dir::Row,
            w: 1.0,
            children: vec![
                Node::Leaf { id: ag, w: 0.9 },
                Node::Split { dir: Dir::Col, w: 1.0, children: terms },
                Node::leaf(vf),
                Node::Leaf { id: fl, w: 1.1 },
            ],
        };
        self.rail = vec![mon];
        self.vf.pinned = Some(crate::showcase::media_dir().join("nebula_julia.mp4"));
        self.files_go(crate::files::Place::Dir(crate::showcase::media_dir()), false, cx);
        self.files.selected = Some(crate::showcase::media_dir().join("coral_growth.mp4"));
        self.relayout();
        self.focus = Some(vf);
        // Terminal scenes, typed once the shells are up (scripts from tools/showcase.ps1).
        let a = term_a;
        let b = term_b;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(2500)).await;
            this.update(cx, |s, _| {
                s.send_to_term(a, b"export HOME=/tmp/hyprshell-demo; cd ~/nebula-renderer; clear; bash ~/render.sh\r");
                if let Some(b) = b {
                    s.send_to_term(b, b"export HOME=/tmp/hyprshell-demo; cd ~/spore-sim; clear; git log --graph --oneline --decorate -14 --color=always | cat; echo; git status -sb\r");
                }
            })
            .ok();
        })
        .detach();
    }

    // ---------- demo (headless-ish verification) ----------

    fn run_demo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_terminal(window, cx);
        self.new_terminal(window, cx);
        let ids: Vec<TileId> = self.tree.ids();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(2500)).await;
            this.update(cx, |s, cx| {
                for (i, id) in ids.iter().enumerate() {
                    if let Some(Tile { kind: Kind::Term(tm), .. }) = s.tiles.get(id) {
                        let view = tm.view();
                        let cmd = match i {
                            0 => "printf '\\033[1mhyprgrph shell\\033[0m  '; uname -sr; ls --color=always ~ | head -20\r",
                            1 => "for c in 31 32 33 34 35 36; do printf \"\\033[${c}m\u{25a0} \\033[0m\"; done; echo; seq 1 200 | tail -5\r",
                            _ => "echo \"$TERM $COLORTERM\"; pwd\r",
                        };
                        view.update(cx, |v, _| v.send_input(cmd.as_bytes()));
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    // ---------- backdrop ----------

    pub(crate) fn set_backdrop(&mut self, key: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if key != "picture" {
            self.config.backdrop = key.into();
            self.config.save();
            cx.notify();
            return;
        }
        // Always ask, so choosing it again picks a different one.
        let ask = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Use as backdrop".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = ask.await else { return };
            let Some(p) = paths.into_iter().next() else { return };
            this.update(cx, |s, cx| {
                s.config.picture = Some(p.to_string_lossy().to_string());
                s.config.backdrop = "picture".into();
                s.config.save();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn set_glass(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.config.glass = key.into();
        self.config.save();
        crate::glass::set_level(key);
        cx.notify();
    }

    /// Make the backdrop again when its style, picture or the window's size changed.
    fn refresh_backdrop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vp = window.viewport_size();
        let k = window.scale_factor();
        let (w, h) = ((f32::from(vp.width) * k) as u32, (f32::from(vp.height) * k) as u32);
        let style = self.config.backdrop.clone();
        let picture = self.config.picture.clone().filter(|_| style == "picture");
        let want = (format!("{style}|{}", picture.as_deref().unwrap_or("")), w, h);
        if want == self.backdrop_for || w < 16 || h < 16 {
            return;
        }
        self.backdrop_for = want.clone();
        cx.spawn_in(window, async move |this, cx| {
            let st = style.clone();
            let made = cx
                .background_executor()
                .spawn(async move { crate::glass::make(&st, picture.as_deref().map(std::path::Path::new), w, h) })
                .await;
            this.update_in(cx, |s, window, cx| {
                // Something newer was asked for meanwhile.
                if s.backdrop_for != want {
                    return;
                }
                if made.is_none() && style == "picture" {
                    s.show_toast_for("Couldn't open that picture. Pick another backdrop in Settings.", 4000, cx);
                }
                crate::glass::install(made, window);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---------- render helpers ----------

    fn animate(&mut self) -> bool {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.05);
        self.last_tick = now;
        let k = 1.0 - (-dt * 16.0).exp();
        let mut moving = false;
        let zoom = self.zoom;
        let bounds = self.bounds;
        let live: Vec<(TileId, Rect)> = self.layout.rects.clone();
        for (id, target) in &live {
            let target = if zoom == Some(*id) { bounds } else { *target };
            let d = self.disp.entry(*id).or_insert_with(|| shrink(target, 0.94));
            let mut step = |a: &mut f32, b: f32| {
                let diff = b - *a;
                if diff.abs() < 0.4 {
                    *a = b;
                } else {
                    *a += diff * k;
                    moving = true;
                }
            };
            step(&mut d.x, target.x);
            step(&mut d.y, target.y);
            step(&mut d.w, target.w);
            step(&mut d.h, target.h);
        }
        self.disp.retain(|id, _| live.iter().any(|(i, _)| i == id));
        moving
    }

    fn tile_el(&self, id: TileId, r: Rect, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.tiles[&id];
        let focused = self.focus == Some(id);
        let accent: Hsla = rgb(ACCENT).into();
        let amber: Hsla = rgb(crate::widgets::AMBER).into();
        let waiting = self.waiting.contains(&id);
        let glass = if matches!(t.kind, Kind::Term(_)) { crate::glass::Pane::Terminal } else { crate::glass::Pane::Tile };
        let dragging = self.drag.as_ref().is_some_and(|d| d.on && d.id == id);
        let group: SharedString = format!("tile-{id}").into();

        let body = match &t.kind {
            // Cached: the terminal repaints when it has news (output, input, focus), not every
            // time the shell around it redraws.
            Kind::Term(tm) => AnyView::from(tm.view().clone()).cached(StyleRefinement::default().size_full()).into_any_element(),
            // The real window sits on top of this area; this shows only while it moves.
            Kind::Window { icon_key, .. } => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.35)
                .children(self.icon(icon_key).map(|i| img(ImageSource::Render(i)).size(px(48.0))))
                .into_any_element(),
            _ => self.widget_el(id, r, cx).unwrap_or_else(|| div().into_any_element()),
        };
        let bar_icon = match &t.kind {
            Kind::Window { icon_key, .. } => self.icon(icon_key),
            _ => None,
        };

        let bar = div()
            .id(("bar", id as usize))
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(BAR_H))
            .flex()
            .items_center()
            .gap(px(8.0))
            .pl(px(16.0))
            .pr(px(8.0))
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.set_focus(id, window, cx);
                    cx.stop_propagation();
                    if ev.click_count >= 2 {
                        // Double click: fill the screen, double click again to go back.
                        this.zoom = if this.zoom == Some(id) { None } else { Some(id) };
                        this.drag = None;
                        cx.notify();
                        return;
                    }
                    this.begin_drag(id, ev.position, cx);
                }),
            )
            .children(bar_icon.map(|i| img(ImageSource::Render(i)).size(px(16.0))))
            .child(match &t.kind {
                Kind::Term(tm) => self.tab_strip(id, tm, cx),
                _ => div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .flex_1()
                    .child(t.title.clone())
                    .into_any_element(),
            })
            .when(matches!(t.kind, Kind::Term(_)), |d| d.child(self.tab_add(id, cx)))
            .child(self.tile_controls(id, r, focused, group.clone(), cx));

        let flashing = self.flashes.get(&id).is_some_and(|t| t.elapsed() < Duration::from_millis(700));
        let mut el = div()
            .id(("tile", id as usize))
            .group(group)
            .absolute()
            .left(px(r.x.round()))
            .top(px(r.y.round()))
            .w(px(r.w.round()))
            .h(px(r.h.round()))
            .rounded(px(RADIUS))
            .child(crate::glass::pane(RADIUS - 1.0, glass))
            .border_1()
            .border_color(if focused || flashing { accent } else if waiting { amber.opacity(0.6) } else { rgba(0xffffff18).into() })
            .when(dragging, |d| d.opacity(0.35))
            .capture_any_mouse_down(cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                if this.focus != Some(id) {
                    this.set_focus(id, window, cx);
                }
                if ev.modifiers.alt && ev.button == MouseButton::Left {
                    this.begin_drag(id, ev.position, cx);
                    cx.stop_propagation();
                }
            }))
            // Inset the content so its square background never pokes past the rounded corners.
            .child(div().absolute().inset(px(6.0)).overflow_hidden().child(body))
            .child(bar)
            .when(self.tab_menu == Some(id), |d| d.child(self.tab_menu_el(id, (r.w - 300.0).max(8.0), BAR_H, cx)));
        if focused || flashing || waiting {
            let glow = if flashing { accent.opacity(0.6) } else if waiting { amber.opacity(0.42) } else { accent.opacity(0.28) };
            el = el.shadow(vec![BoxShadow {
                color: glow,
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(40.0),
                spread_radius: px(-10.0),
            }]);
        }
        el.into_any_element()
    }

    fn zone_rect(&self, t: Target) -> (Rect, &'static str) {
        let b = self.bounds;
        match t {
            Target::Edge { left: true } => (Rect { x: b.x, y: b.y, w: 140.0, h: b.h }, "New column"),
            Target::Edge { left: false } => (Rect { x: b.x + b.w - 140.0, y: b.y, w: 140.0, h: b.h }, "New column"),
            Target::Swap(id) => {
                let q = self.layout.rect(id).unwrap_or_default();
                (Rect { x: q.x + q.w * 0.2, y: q.y + q.h * 0.2, w: q.w * 0.6, h: q.h * 0.6 }, "Swap")
            }
            Target::Split(id, side) => {
                let q = self.layout.rect(id).unwrap_or_default();
                let r = match side {
                    Side::Left => Rect { w: q.w / 2.0, ..q },
                    Side::Right => Rect { x: q.x + q.w / 2.0, w: q.w / 2.0, ..q },
                    Side::Top => Rect { h: q.h / 2.0, ..q },
                    Side::Bottom => Rect { y: q.y + q.h / 2.0, h: q.h / 2.0, ..q },
                };
                (r, "Split")
            }
        }
    }
}

fn pill(text: SharedString) -> Div {
    div()
        .px(px(14.0))
        .py(px(7.0))
        .rounded(px(999.0))
        .relative()
        .child(crate::glass::pane(999.0, crate::glass::Pane::Menu))
        .border_1()
        .border_color(rgba(0xffffff1c))
        .text_size(px(13.0))
        .text_color(rgb(INK))
        .whitespace_nowrap()
        .child(text)
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let b = self.viewport_bounds(window);
        if b != self.bounds {
            self.bounds = b;
        }
        self.relayout();

        if self.focus_dirty {
            self.focus_dirty = false;
            match self.focus.and_then(|f| self.tiles.get(&f)).and_then(|t| t.focus_handle(cx)) {
                Some(h) => window.focus(&h),
                None => window.focus(&self.root_focus),
            }
        }

        // Deliver queued terminal input (needs an app context).
        for (view, bytes) in std::mem::take(&mut self.pending_input) {
            view.update(cx, |v, _| v.send_input(&bytes));
        }
        self.refresh_backdrop(window, cx);
        self.waiting = {
            let list = self.visible_agents();
            list.iter().filter(|a| a.state == crate::agents::State::YourTurn).filter_map(|a| self.agent_tile(a)).collect()
        };
        let covered = self.overlay_open() || self.ov.showing() || self.drag.is_some() || self.ext_drag.is_some() || self.tab_menu.is_some();
        crate::sprites::begin(!covered, self.anim_tick);
        crate::widgets::SPRITE_PACE.store(0, std::sync::atomic::Ordering::Relaxed);
        self.flashes.retain(|_, t| t.elapsed() < Duration::from_millis(800));
        if self.animate() || !self.flashes.is_empty() {
            window.request_animation_frame();
        }

        let accent: Hsla = rgb(ACCENT).into();
        let mut root = div()
            .id("shell")
            .size_full()
            .relative()
            .child(crate::glass::backdrop())
            .font_family("Segoe UI Variable Text")
            .track_focus(&self.root_focus)
            .capture_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_overlays(cx)),
            );

        if self.tree.is_empty() {
            root = root.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(15.0))
                    .text_color(rgb(DIM))
                    .pb(px(DOCK_H))
                    .child(if self.space == 0 { "Press Alt+Enter for a terminal, or drag any window here" } else { "An empty space. Alt+Enter for a terminal, Alt+K to find anything, Alt+1 to go back" }),
            );
        }

        // The overview takes the place of the tiles and the dock.
        let overview = self.ov.showing();
        if !overview {
            if let Some(t) = self.ov.closed_at.take() {
                eprintln!("overview: desktop drawn again after {} ms", t.elapsed().as_millis());
            }
        }
        let ids: Vec<TileId> = if overview { vec![] } else { self.layout.rects.iter().map(|(id, _)| *id).collect() };
        for id in ids {
            if self.zoom.is_some() && self.zoom != Some(id) {
                continue;
            }
            let r = self.disp.get(&id).copied().unwrap_or_default();
            root = root.child(self.tile_el(id, r, cx));
        }

        if self.zoom.is_none() && self.drag.is_none() && !overview {
            for (i, d) in self.layout.dividers.iter().enumerate() {
                let r = d.rect;
                let (path, index, horiz, fluid_span, sum_w) =
                    (d.path.clone(), d.index, d.horiz, d.fluid_span, d.sum_w);
                let dv = d.clone();
                let el = div()
                    .id(("divider", i))
                    .absolute()
                    .left(px(r.x - 3.0))
                    .top(px(r.y))
                    .w(px(r.w + 6.0))
                    .h(px(r.h))
                    .when(!horiz, |e| e.left(px(r.x)).top(px(r.y - 3.0)).w(px(r.w)).h(px(r.h + 6.0)))
                    .rounded(px(4.0))
                    .when(horiz, |e| e.cursor_col_resize())
                    .when(!horiz, |e| e.cursor_row_resize())
                    .hover(|s| s.bg(accent.opacity(0.35)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            let Some(ch) = this.tree.split_at_mut(&path) else { return };
                            let (Some(ca), Some(cb)) = (ch.get(index), ch.get(index + 1)) else { return };
                            let (wa, wb) = (ca.weight(), cb.weight());
                            let start: f32 = if horiz { ev.position.x.into() } else { ev.position.y.into() };
                            this.div_drag = Some(DivDrag {
                                path: path.clone(),
                                index,
                                horiz,
                                start,
                                wa,
                                wb,
                                fluid_span,
                                sum_w,
                                d: dv.clone(),
                            });
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    );
                root = root.child(el);
            }
        }

        if let Some(d) = &self.drag {
            if let Some(t) = d.target.filter(|_| d.on) {
                let (r, label) = self.zone_rect(t);
                root = root.child(
                    div()
                        .absolute()
                        .left(px(r.x))
                        .top(px(r.y))
                        .w(px(r.w))
                        .h(px(r.h))
                        .rounded(px(12.0))
                        .border_2()
                        .border_color(accent)
                        .bg(accent.opacity(0.14))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(pill(label.into())),
                );
            }
            if d.on {
                let title = self.tiles.get(&d.id).map(|t| t.title.clone()).unwrap_or_default();
                root = root.child(
                    div().absolute().left(px(d.pos.0 + 14.0)).top(px(d.pos.1 + 14.0)).child(pill(title)),
                );
            }
        }

        if self.ext_drag.is_some() {
            if let Some(t) = self.ext_target {
                let (r, label) = self.zone_rect(t);
                let label = if matches!(t, Target::Swap(_)) { "Drop to tile here" } else { label };
                root = root.child(
                    div()
                        .absolute()
                        .left(px(r.x))
                        .top(px(r.y))
                        .w(px(r.w))
                        .h(px(r.h))
                        .rounded(px(12.0))
                        .border_2()
                        .border_color(accent)
                        .bg(accent.opacity(0.14))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(pill(label.into())),
                );
            }
        }

        if overview {
            root = root.child(self.overview_el(window, cx));
        } else if self.dock_visible() {
            root = root.child(self.dock_el(window, cx));
            if let Some(m) = self.dock_menu_el(window, cx) {
                root = root.child(m);
            }
        } else {
            root = root.child(self.dock_handle_el(cx));
        }
        root = root.child(self.topbar_el(cx));
        if let Some(p) = self.panel {
            root = root.child(self.panel_el(p, cx));
        }
        root = root.children(self.palette_el(window, cx));
        if self.launcher.open {
            root = root.child(self.launcher_el(window, cx));
        }

        // While dragging, a full-screen layer owns the mouse so terminals can't swallow events.
        if self.drag.is_some() || self.div_drag.is_some() {
            let cursor = match &self.div_drag {
                Some(d) if d.horiz => CursorStyle::ResizeLeftRight,
                Some(_) => CursorStyle::ResizeUpDown,
                None => CursorStyle::ClosedHand,
            };
            root = root.child(
                div()
                    .id("drag-layer")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .cursor(cursor)
                    .on_mouse_move(cx.listener(Self::on_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_up)),
            );
        }

        if let Some((msg, _)) = &self.toast {
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(0.0))
                    .left(px(20.0))
                    .h(px(DOCK_H))
                    .flex()
                    .items_center()
                    .child(pill(msg.clone())),
            );
        }

        self.scale = window.scale_factor();
        // Where the shell sits in the window stack: under its tiled apps, except while it
        // has to draw over them.
        let layer = match self.ext_drag {
            Some(h) => sys::Layer::Below(h),
            None if (self.overlay_open() && !self.only_launcher()) || self.drag.as_ref().is_some_and(|d| d.on) || self.ov.showing() => sys::Layer::Top,
            None => sys::Layer::Bottom,
        };
        self.set_layer(layer);
        self.sync_windows();
        root
    }
}

/// A pre-started terminal turned into a real tile: tell the host it's kept.
fn claim_tile(t: &Tile) {
    if let Kind::Term(tm) = &t.kind {
        tm.tabs.iter().for_each(crate::terms::claim);
    }
}

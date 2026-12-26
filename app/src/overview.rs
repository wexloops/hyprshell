//! The overview: every window in one navigable 3D space, with the agents and the apps
//! they are connected to.
//!
//! Three depth layers seen through one perspective camera:
//!   back   windows that aren't tiled (other monitors, minimized tiles)
//!   plane  the tiles, laid out exactly as on the desktop
//!   front  the agents, each wired to the tile it runs in and the apps it drives
//!
//! Opening pulls the camera back from the desktop (the plane starts pixel-aligned with the
//! real tiles), so it reads as the desktop itself receding. Cards always face the camera:
//! gpui draws axis-aligned images only, so depth comes from perspective scale, parallax
//! between the layers and foreshortening as the view turns.

use crate::agents::{self, State};
use crate::capture::{self, Capture};
use crate::layout::{Rect, TileId};
use crate::shell::{ACCENT, DIM, INK, Kind, Shell, TILE_BG};
use crate::topbar::TOP_H;
use crate::widgets::{AMBER, FAINT, agent_name, hash, invader, short_name, sprite_canvas};
use crate::winmgr::{self, Hwnd};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How much of its desktop size the tile plane keeps in the overview.
const PLANE_SCALE: f32 = 0.6;
/// Depth of the back and front layers, in focal lengths.
const BACK_Z: f32 = 0.5;
const FRONT_Z: f32 = -0.25;
const OPEN_MS: f32 = 220.0;
const CLOSE_MS: f32 = 170.0;
const MAX_YAW: f32 = 0.5;
const MAX_PITCH: f32 = 0.3;
const AGENT_W: f32 = 244.0;
const AGENT_H: f32 = 58.0;
const MAX_WATCH: usize = 28;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Node {
    Tile(TileId),
    Win(Hwnd),
    /// Hash of the session id.
    Agent(u64),
}

struct Thumb {
    img: Arc<RenderImage>,
    w: u32,
    h: u32,
}

struct Orbit {
    start: (f32, f32),
    yaw: f32,
    pitch: f32,
}

pub struct Overview {
    /// Where the animation is heading: true = overview, false = desktop.
    pub open: bool,
    /// 0 = desktop, 1 = overview.
    t: f32,
    /// Waiting for the picture of the shell's own tiles before showing anything.
    pending: Option<(u64, Instant)>,
    seq: u64,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    orbit: Option<Orbit>,
    pub hover: Option<Node>,
    pub sel: Option<Node>,
    /// Where to go once the camera is back on the desktop.
    after: Option<Node>,
    thumbs: HashMap<Node, Thumb>,
    cap: Option<Capture>,
    watched: Vec<(Hwnd, u32)>,
    hot: Option<Hwnd>,
    last_tick: Instant,
    last_watch: Instant,
    pub(crate) vp: (f32, f32),
    /// Counts space changes; a picture taken in passing is for one visit.
    visit: u64,
    shot: Option<(u64, u64)>,
    /// Live pictures received per window since the overview opened (shown by the test run).
    frames: HashMap<Hwnd, u32>,
    /// When the camera landed back on the desktop (test runs report how soon the real
    /// tiles were drawn again).
    pub(crate) closed_at: Option<Instant>,
}

impl Default for Overview {
    fn default() -> Self {
        Overview {
            open: false,
            t: 0.0,
            pending: None,
            seq: 0,
            yaw: 0.0,
            pitch: 0.0,
            zoom: 1.0,
            orbit: None,
            hover: None,
            sel: None,
            after: None,
            thumbs: HashMap::new(),
            cap: None,
            watched: Vec::new(),
            hot: None,
            last_tick: Instant::now(),
            last_watch: Instant::now(),
            vp: (1600.0, 900.0),
            visit: 0,
            shot: None,
            frames: HashMap::new(),
            closed_at: None,
        }
    }
}

impl Overview {
    /// Open, opening or closing: the shell is doing overview work.
    pub fn active(&self) -> bool {
        self.open || self.t > 0.0 || self.pending.is_some()
    }

    /// Drawn instead of the tiles.
    pub fn showing(&self) -> bool {
        self.open || self.t > 0.0
    }

    /// The user asked for the overview (it may still be a few frames from showing).
    pub fn wanted(&self) -> bool {
        self.open || self.pending.is_some()
    }
}

// ---------------------------------------------------------------- camera

fn ease(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Cam {
    vw: f32,
    vh: f32,
    f: f32,
    d: f32,
    yaw: f32,
    pitch: f32,
}

impl Cam {
    pub(crate) fn new(vw: f32, vh: f32, t: f32, yaw: f32, pitch: f32, zoom: f32) -> Cam {
        let e = ease(t);
        let f = vh * 1.4;
        let scale = lerp(1.0, PLANE_SCALE * zoom, e);
        Cam { vw, vh, f, d: f / scale, yaw: yaw * e, pitch: pitch * e }
    }

    /// World point (origin at the middle of the screen, z into it) to screen position, scale
    /// and depth.
    pub(crate) fn project(&self, x: f32, y: f32, z: f32) -> (f32, f32, f32, f32) {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let x1 = x * cy + z * sy;
        let z1 = -x * sy + z * cy;
        let y2 = y * cp - z1 * sp;
        let z2 = y * sp + z1 * cp;
        let depth = (self.d + z2).max(self.f * 0.05);
        let s = self.f / depth;
        (self.vw / 2.0 + x1 * s, self.vh / 2.0 + y2 * s, s, depth)
    }

    /// The screen rect of a camera-facing card, foreshortened by the turn of the view.
    fn rect(&self, x: f32, y: f32, z: f32, w: f32, h: f32) -> (Rect, f32, f32) {
        let (sx, sy, s, depth) = self.project(x, y, z);
        let (rw, rh) = (w * s * self.yaw.cos(), h * s * self.pitch.cos());
        (Rect { x: sx - rw / 2.0, y: sy - rh / 2.0, w: rw, h: rh }, s, depth)
    }
}

// ---------------------------------------------------------------- scene

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    Back,
    Plane,
}

struct Card {
    node: Node,
    /// Which picture to show (a tile holding an app shows that app's window).
    thumb: Node,
    layer: Layer,
    x: f32,
    y: f32,
    z: f32,
    w: f32,
    h: f32,
    title: SharedString,
    icon: Option<String>,
    /// An app in a tile: the picture sits inside the tile's frame, under its bar.
    framed: bool,
    note: Option<SharedString>,
}

struct AgentNode {
    node: Node,
    agent: agents::Agent,
    x: f32,
    y: f32,
    z: f32,
    w: f32,
    h: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum EdgeKind {
    /// The tile or window the session runs in.
    Home,
    /// An app the session is driving.
    Uses,
}

struct Edge {
    agent: usize,
    card: usize,
    kind: EdgeKind,
    /// Used in the last minute or so.
    live: bool,
}

#[derive(Default)]
struct Scene {
    cards: Vec<Card>,
    agents: Vec<AgentNode>,
    edges: Vec<Edge>,
}

struct EdgeDraw {
    a: (f32, f32),
    b: (f32, f32),
    color: Hsla,
    width: f32,
    dashed: bool,
    /// A dot travelling along the line (0..1), for agents at work.
    dot: Option<f32>,
}

fn bezier(a: (f32, f32), b: (f32, f32)) -> ((f32, f32), (f32, f32)) {
    let dy = (a.1 - b.1).abs().max(40.0) * 0.5;
    ((a.0, a.1 - dy), (b.0, b.1 + dy))
}

fn edges_canvas(list: Vec<EdgeDraw>) -> impl IntoElement {
    canvas(
        move |_, _, _| (),
        move |bounds, _, window, _| {
            let o = bounds.origin;
            let pt = |p: (f32, f32)| point(o.x + px(p.0), o.y + px(p.1));
            for e in &list {
                let (c0, c1) = bezier(e.a, e.b);
                let mut pb = PathBuilder::stroke(px(e.width));
                if e.dashed {
                    pb = pb.dash_array(&[px(5.0), px(6.0)]);
                }
                pb.move_to(pt(e.a));
                pb.cubic_bezier_to(pt(e.b), pt(c0), pt(c1));
                if let Ok(path) = pb.build() {
                    window.paint_path(path, e.color);
                }
                let dot = |p: (f32, f32), r: f32, c: Hsla, window: &mut Window| {
                    let b = Bounds { origin: pt((p.0 - r, p.1 - r)), size: size(px(r * 2.0), px(r * 2.0)) };
                    window.paint_quad(fill(b, c).corner_radii(px(r)));
                };
                dot(e.b, 3.0, e.color, window);
                if let Some(u) = e.dot {
                    let v = 1.0 - u;
                    let mix = |p0: f32, p1: f32, p2: f32, p3: f32| {
                        v * v * v * p0 + 3.0 * v * v * u * p1 + 3.0 * v * u * u * p2 + u * u * u * p3
                    };
                    let p = (mix(e.a.0, c0.0, c1.0, e.b.0), mix(e.a.1, c0.1, c1.1, e.b.1));
                    dot(p, 3.5, e.color.opacity(1.0), window);
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn clip_chars(s: &str, width: f32, per_char: f32) -> String {
    let n = (width / per_char).floor().max(0.0) as usize;
    if n < 3 {
        return String::new();
    }
    short_name(&s.split_whitespace().collect::<Vec<_>>().join(" "), n)
}

fn state_color(s: State) -> Hsla {
    match s {
        State::Working => rgb(ACCENT).into(),
        State::YourTurn => rgb(AMBER).into(),
        State::Idle => rgb(FAINT).into(),
    }
}

fn debug() -> bool {
    std::env::var_os("HG_DEBUG").is_some()
}

impl Shell {
    // ---------------------------------------------------------------- open / close

    /// Start the capture thread and its device shortly after launch, off the UI thread, so
    /// the first overview opens as fast as every later one.
    pub(crate) fn overview_warm(&mut self, cx: &mut Context<Self>) {
        self.ov_remember(cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            this.update(cx, |s, _| {
                let hwnd = s.hwnd;
                let cap = s.ov.cap.get_or_insert_with(Capture::start);
                cap.send(capture::Req::Warm(hwnd));
            })
            .ok();
        })
        .detach();
    }

    pub fn toggle_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ov.open || self.ov.pending.is_some() {
            self.close_overview(None, cx);
        } else {
            self.open_overview(window, cx);
        }
    }

    pub(crate) fn open_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Asked for again while it was still closing: turn the camera around. (A fresh
        // picture of the shell now would be a picture of the overview itself.)
        if self.ov.t > 0.0 {
            self.ov.open = true;
            self.ov.after = None;
            self.ov.last_tick = Instant::now();
            self.ov_watch(true);
            window.focus(&self.root_focus);
            cx.notify();
            return;
        }
        if self.desktop_mode {
            self.enter_shell_mode(false, cx);
        }
        self.close_overlays(cx);
        self.finish(cx);
        let vp = window.viewport_size();
        self.ov.vp = (vp.width.into(), vp.height.into());
        self.ov.yaw = 0.0;
        self.ov.pitch = 0.0;
        self.ov.zoom = 1.0;
        self.ov.orbit = None;
        self.ov.hover = None;
        self.ov.after = None;
        self.ov.sel = self.focus.filter(|f| self.tiles.contains_key(f)).map(Node::Tile);
        self.ov.frames.clear();
        // Keys have to reach the shell even when an app in a tile had the keyboard.
        if let (Some(h), false) = (self.hwnd, self.test) {
            crate::sys::show(h);
        }
        self.ov_prune();
        if self.ov.cap.is_none() {
            self.ov.cap = Some(Capture::start());
        }
        if self.ov_snapshot() {
            self.ov.pending = Some((self.ov.seq, Instant::now()));
        } else {
            self.ov_begin(window);
        }
        // Then the app windows; their pictures land while the camera is already moving
        // (or are still there from the last visit).
        self.ov_watch(true);
        cx.notify();
    }

    /// Take one picture of the shell itself, cut up per tile: terminals and widgets have no window
    /// of their own to capture. False when there is nothing to take.
    fn ov_snapshot(&mut self) -> bool {
        let (vw, vh): (f32, f32) = self.ov.vp;
        let crops: Vec<(u64, [f32; 4])> = self
            .layout
            .rects
            .iter()
            .filter(|(id, _)| self.zoom.is_none_or(|z| z == *id))
            .filter(|(id, _)| !matches!(self.tiles.get(id).map(|t| &t.kind), Some(Kind::Window { .. }) | None))
            .filter_map(|(id, _)| self.disp.get(id).map(|r| (*id, [r.x / vw, r.y / vh, r.w / vw, r.h / vh])))
            .collect();
        let (Some(h), Some(cap), false) = (self.hwnd, &self.ov.cap, crops.is_empty()) else { return false };
        self.ov.seq += 1;
        cap.send(capture::Req::Snapshot { hwnd: h, seq: self.ov.seq, crops, max: 1280 });
        true
    }

    /// While this space is up, keep a fairly fresh picture of it, so the overview can show its
    /// tiles later from another space. Ends when the space changes.
    pub(crate) fn ov_remember(&mut self, cx: &mut Context<Self>) {
        self.ov.visit += 1;
        let visit = self.ov.visit;
        cx.spawn(async move |this, cx| {
            // The first one once the tiles have settled.
            let mut wait = Duration::from_millis(900);
            loop {
                cx.background_executor().timer(wait).await;
                wait = Duration::from_secs(20);
                let here = this.update(cx, |s, cx| {
                    if s.ov.visit != visit {
                        return false;
                    }
                    // With something drawn over the tiles, or nobody using spaces, skip a turn.
                    let clear = !s.ov.active() && !s.overlay_open() && !s.desktop_mode;
                    if clear && s.stowed.iter().any(|x| !x.ids().is_empty()) && s.ov_snapshot() {
                        s.ov.shot = Some((s.ov.seq, visit));
                        // The capture takes the next frame, so there has to be one.
                        cx.notify();
                    }
                    true
                });
                if !matches!(here, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Start the camera move (the pictures are in, or we stopped waiting for them).
    fn ov_begin(&mut self, window: &mut Window) {
        self.ov.pending = None;
        self.ov.open = true;
        self.ov.last_tick = Instant::now();
        window.focus(&self.root_focus);
        if debug() {
            eprintln!("overview: open");
        }
    }

    /// Leave the overview. With `go`, land on that tile, window or agent.
    pub(crate) fn close_overview(&mut self, go: Option<Node>, cx: &mut Context<Self>) {
        if !self.ov.active() {
            return;
        }
        self.ov.open = false;
        self.ov.pending = None;
        self.ov.orbit = None;
        self.ov.hover = None;
        self.ov.after = go;
        self.ov.last_tick = Instant::now();
        cx.notify();
    }

    /// Drop the overview at once, with no camera move (the shell is being hidden, or
    /// something else needs the screen now).
    pub(crate) fn cancel_overview(&mut self) {
        if !self.ov.active() {
            return;
        }
        self.ov.open = false;
        self.ov.pending = None;
        self.ov.orbit = None;
        self.ov.hover = None;
        self.ov.after = None;
        self.ov.t = 0.0;
        self.ov.watched.clear();
        self.ov.hot = None;
        if let Some(cap) = &self.ov.cap {
            cap.send(capture::Req::Watch(vec![]));
        }
        self.focus_dirty = true;
    }

    /// The camera is back on the desktop: stop capturing and go where the user pointed.
    fn ov_finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ov.t = 0.0;
        self.ov.watched.clear();
        self.ov.hot = None;
        if let Some(cap) = &self.ov.cap {
            cap.send(capture::Req::Watch(vec![]));
        }
        self.focus_dirty = true;
        match self.ov.after.take() {
            Some(Node::Tile(id)) => self.ov_go_tile(id, window, cx),
            Some(Node::Win(h)) => match self.managed_tile(h) {
                Some(id) => self.ov_go_tile(id, window, cx),
                None if !self.test => {
                    self.adopt(h, None, cx);
                    if let Some(id) = self.managed_tile(h) {
                        self.set_focus(id, window, cx);
                        self.flash(id);
                    }
                }
                // Test runs never touch windows they didn't open.
                None => {
                    if debug() {
                        eprintln!("overview: would tile window {h:#x}");
                    }
                }
            },
            Some(Node::Agent(key)) => {
                if let Some(a) = self.visible_agents().into_iter().find(|a| hash(&a.session) == key) {
                    self.agent_click(&a, window, cx);
                }
            }
            None => {
                // Back where you were: an app in a tile gets the keyboard again.
                if let (Some(Kind::Window { hwnd, .. }), false) = (self.focus.and_then(|f| self.tiles.get(&f)).map(|t| &t.kind), self.test) {
                    winmgr::activate(*hwnd);
                }
            }
        }
        if debug() {
            self.ov.closed_at = Some(Instant::now());
            eprintln!("overview: closed, focus={:?} zoom={:?}", self.focus, self.zoom);
        }
    }

    fn ov_go_tile(&mut self, id: TileId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tiles.contains_key(&id) {
            return;
        }
        self.reveal(id, window, cx);
    }

    // ---------------------------------------------------------------- pictures

    /// Forget pictures of tiles and windows that are gone.
    fn ov_prune(&mut self) {
        let tiles = &self.tiles;
        let windows = &self.windows;
        self.ov.thumbs.retain(|k, _| match k {
            Node::Tile(id) => tiles.contains_key(id),
            Node::Win(h) => windows.iter().any(|w| w.hwnd == *h) || winmgr::is_window(*h),
            Node::Agent(_) => false,
        });
    }

    /// Tell the capture thread which windows to keep live.
    fn ov_watch(&mut self, force: bool) {
        let mut list: Vec<(Hwnd, u32)> = Vec::new();
        for t in self.tiles.values() {
            if let Kind::Window { hwnd, shown: true, .. } = &t.kind {
                list.push((*hwnd, 1280));
            }
        }
        for w in &self.windows {
            if list.len() >= MAX_WATCH {
                break;
            }
            if Some(w.hwnd) == self.hwnd || list.iter().any(|(h, _)| *h == w.hwnd) || winmgr::is_minimized(w.hwnd) {
                continue;
            }
            if self.managed_tile(w.hwnd).is_none() {
                list.push((w.hwnd, 640));
            }
        }
        self.ov.last_watch = Instant::now();
        if force || list != self.ov.watched {
            self.ov.watched = list.clone();
            if let Some(cap) = &self.ov.cap {
                cap.send(capture::Req::Watch(list));
            }
        }
    }

    /// Called from the 20 ms poll. True when something changed on screen.
    pub(crate) fn overview_poll(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> bool {
        let mut dirty = false;
        let mut got: Vec<capture::Out> = Vec::new();
        let vp = window.viewport_size();
        self.ov.vp = (vp.width.into(), vp.height.into());
        if let Some(cap) = &self.ov.cap {
            got.extend(cap.rx.try_iter());
        }
        let mut begin = false;
        for out in got {
            let put = |ov: &mut Overview, key: Node, px: capture::Pixels, window: &mut Window| {
                let Some(buf) = image::RgbaImage::from_raw(px.w, px.h, px.bgra) else { return };
                let img = Arc::new(RenderImage::new(vec![image::Frame::new(buf)]));
                if let Some(old) = ov.thumbs.insert(key, Thumb { img, w: px.w, h: px.h }) {
                    // Take the old picture out of the GPU atlas, or it stays there for good.
                    let _ = window.drop_image(old.img);
                }
            };
            match out {
                capture::Out::Frame { hwnd, px } => {
                    if self.ov.active() {
                        *self.ov.frames.entry(hwnd).or_insert(0) += 1;
                        put(&mut self.ov, Node::Win(hwnd), px, window);
                        dirty = true;
                    }
                }
                capture::Out::Snapshot { seq, pieces } => {
                    let wanted = self.ov.pending.is_some_and(|(s, _)| s == seq);
                    // One taken in passing counts only if its space is still the one showing.
                    let kept = self.ov.shot.take_if(|(s, _)| *s == seq).is_some_and(|(_, v)| v == self.ov.visit);
                    if wanted || kept {
                        for (id, px) in pieces {
                            put(&mut self.ov, Node::Tile(id), px, window);
                        }
                        begin |= wanted;
                    }
                }
            }
        }
        // While waiting, keep the window drawing: the capture takes the next frame it presents.
        if self.ov.pending.is_some() {
            window.refresh();
            dirty = true;
        }
        // Don't hold the user up if the picture is slow to come.
        if self.ov.pending.is_some_and(|(_, t)| t.elapsed() > Duration::from_millis(260)) {
            begin = true;
        }
        if begin && self.ov.pending.is_some() {
            self.ov_begin(window);
            dirty = true;
        }
        if self.ov.open && self.ov.last_watch.elapsed() > Duration::from_millis(1000) {
            self.ov_watch(false);
        }
        dirty
    }

    /// Advance the camera. True while it is still moving.
    fn ov_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let dt = (now - self.ov.last_tick).as_secs_f32().min(0.05) * 1000.0;
        self.ov.last_tick = now;
        if self.ov.open {
            if self.ov.t < 1.0 {
                self.ov.t = (self.ov.t + dt / OPEN_MS).min(1.0);
                return true;
            }
            return false;
        }
        if self.ov.t > 0.0 {
            self.ov.t = (self.ov.t - dt / CLOSE_MS).max(0.0);
            if self.ov.t > 0.0 {
                return true;
            }
            self.ov_finish(window, cx);
            // One more frame: this one still drew the cards, the next draws the real tiles.
            return true;
        }
        false
    }

    // ---------------------------------------------------------------- scene

    fn ov_cam(&self) -> Cam {
        Cam::new(self.ov.vp.0, self.ov.vp.1, self.ov.t, self.ov.yaw, self.ov.pitch, self.ov.zoom)
    }

    fn ov_scene(&self) -> Scene {
        let (vw, vh) = self.ov.vp;
        let mut sc = Scene::default();
        let f = vh * 1.4;
        let d1 = f / PLANE_SCALE;
        let s_back = f / (d1 + BACK_Z * f);
        let s_front = f / (d1 + FRONT_Z * f);

        // The tiles, as laid out.
        for (id, r) in &self.layout.rects {
            let Some(t) = self.tiles.get(id) else { continue };
            let (cx_, cy_) = r.center();
            let (thumb, icon, framed) = match &t.kind {
                Kind::Window { hwnd, icon_key, .. } => (Node::Win(*hwnd), Some(icon_key.clone()), true),
                _ => (Node::Tile(*id), None, false),
            };
            sc.cards.push(Card {
                node: Node::Tile(*id),
                thumb,
                layer: Layer::Plane,
                x: cx_ - vw / 2.0,
                y: cy_ - vh / 2.0,
                z: 0.0,
                w: r.w,
                h: r.h,
                title: t.title.clone(),
                icon,
                framed,
                note: None,
            });
        }

        // Behind them: minimized tiles and every window that isn't tiled.
        struct BackItem {
            node: Node,
            thumb: Node,
            aspect: f32,
            title: SharedString,
            icon: Option<String>,
            note: Option<SharedString>,
        }
        let mut back: Vec<BackItem> = Vec::new();
        let stowed = self.stowed.iter().enumerate().flat_map(|(n, s)| s.ids().into_iter().map(move |id| (id, format!("Space {}", n + 1))));
        for (id, note) in self.minimized.iter().map(|id| (*id, "Minimized".to_string())).chain(stowed) {
            let id = &id;
            let Some(t) = self.tiles.get(id) else { continue };
            let (thumb, icon) = match &t.kind {
                Kind::Window { hwnd, icon_key, .. } => (Node::Win(*hwnd), Some(icon_key.clone())),
                _ => (Node::Tile(*id), None),
            };
            let aspect = self.ov.thumbs.get(&thumb).map(|t| t.w as f32 / t.h.max(1) as f32).unwrap_or(16.0 / 9.0);
            back.push(BackItem { node: Node::Tile(*id), thumb, aspect, title: t.title.clone(), icon, note: Some(note.into()) });
        }
        for w in &self.windows {
            if Some(w.hwnd) == self.hwnd || self.managed_tile(w.hwnd).is_some() {
                continue;
            }
            let node = Node::Win(w.hwnd);
            let aspect = match self.ov.thumbs.get(&node) {
                Some(t) => t.w as f32 / t.h.max(1) as f32,
                None => {
                    let (_, _, ww, wh) = winmgr::visible_rect(w.hwnd);
                    if ww > 40 && wh > 40 && !winmgr::is_minimized(w.hwnd) { ww as f32 / wh as f32 } else { 16.0 / 9.0 }
                }
            };
            let note = winmgr::is_minimized(w.hwnd).then(|| "Minimized".into());
            back.push(BackItem { node, thumb: node, aspect, title: w.title.clone().into(), icon: Some(w.icon_key.clone()), note });
        }
        back.truncate(36);
        let b = self.ov_bounds();
        let plane_top = vh / 2.0 + (b.y - vh / 2.0) * PLANE_SCALE;
        let plane_bottom = vh / 2.0 + (b.y + b.h - vh / 2.0) * PLANE_SCALE;
        if !back.is_empty() {
            let room = (plane_top - TOP_H).max(80.0);
            let gap = 18.0;
            let mut h = (room - 36.0).clamp(56.0, 230.0);
            let width = |h: f32| back.iter().map(|i| h * i.aspect.clamp(0.6, 2.4)).sum::<f32>() + gap * (back.len() as f32 - 1.0);
            let avail = vw * 0.94;
            if width(h) > avail {
                h = ((avail - gap * (back.len() as f32 - 1.0)) / back.iter().map(|i| i.aspect.clamp(0.6, 2.4)).sum::<f32>()).max(28.0);
            }
            let y_scr = TOP_H + room / 2.0;
            let mut x_scr = vw / 2.0 - width(h) / 2.0;
            for i in back {
                let w = h * i.aspect.clamp(0.6, 2.4);
                sc.cards.push(Card {
                    node: i.node,
                    thumb: i.thumb,
                    layer: Layer::Back,
                    x: (x_scr + w / 2.0 - vw / 2.0) / s_back,
                    y: (y_scr - vh / 2.0) / s_back,
                    z: BACK_Z * f,
                    w: w / s_back,
                    h: h / s_back,
                    title: i.title,
                    icon: i.icon,
                    framed: false,
                    note: i.note,
                });
                x_scr += w + gap;
            }
        }

        // In front: the agents, each under the first thing it is wired to.
        let list: Vec<agents::Agent> = self
            .visible_agents()
            .into_iter()
            .filter(|a| a.state != State::Idle || a.age_secs < 30 * 60)
            .take(12)
            .collect();
        let card_of = |sc: &Scene, n: Node| sc.cards.iter().position(|c| c.node == n);
        let mut wired: Vec<(agents::Agent, Vec<(usize, EdgeKind, bool)>)> = Vec::new();
        for a in list {
            let mut links: Vec<(usize, EdgeKind, bool)> = Vec::new();
            let home = self
                .agent_tile(&a)
                .and_then(|id| card_of(&sc, Node::Tile(id)))
                .or_else(|| self.agent_window(&a).and_then(|h| self.ov_card_of_window(&sc, h)));
            if let Some(c) = home {
                links.push((c, EdgeKind::Home, a.state == State::Working));
            }
            for (key, secs) in &a.uses {
                let Some(app) = agents::app_link(key) else { continue };
                for w in &self.windows {
                    let exe = std::path::Path::new(&w.icon_key)
                        .file_stem()
                        .map(|n| n.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    let title = w.title.to_lowercase();
                    let hit = app.exe.iter().any(|e| exe.contains(e)) || app.title.iter().any(|t| title.contains(t));
                    if !hit {
                        continue;
                    }
                    if let Some(c) = self.ov_card_of_window(&sc, w.hwnd) {
                        if !links.iter().any(|(i, _, _)| *i == c) {
                            links.push((c, EdgeKind::Uses, *secs < 90 && a.state == State::Working));
                        }
                    }
                }
            }
            wired.push((a, links));
        }
        if !wired.is_empty() {
            let n = wired.len() as f32;
            let room = (vh - plane_bottom).max(90.0);
            let y_scr = plane_bottom + (room - 34.0) / 2.0;
            let k = ((vw * 0.94) / (n * (AGENT_W + 20.0))).min(1.0);
            let (aw, ah, pitch) = (AGENT_W * k, AGENT_H * k.max(0.8), (AGENT_W + 20.0) * k);
            // Wanted position: under the card it is wired to; unwired ones keep their order.
            let mut want: Vec<(usize, f32)> = wired
                .iter()
                .enumerate()
                .map(|(i, (_, links))| {
                    let x = links.first().map(|(c, _, _)| {
                        let c = &sc.cards[*c];
                        let s = if c.layer == Layer::Back { s_back } else { PLANE_SCALE };
                        vw / 2.0 + c.x * s
                    });
                    (i, x.unwrap_or(vw / 2.0 + (i as f32 - (n - 1.0) / 2.0) * pitch))
                })
                .collect();
            want.sort_by(|a, b| a.1.total_cmp(&b.1));
            let mut xs: Vec<f32> = Vec::with_capacity(want.len());
            for (i, (_, x)) in want.iter().enumerate() {
                xs.push(if i == 0 { *x } else { x.max(xs[i - 1] + pitch) });
            }
            // Push back in from the right edge, then the left.
            let over = xs.last().copied().unwrap_or(0.0) + aw / 2.0 - (vw - 16.0);
            if over > 0.0 {
                for i in (0..xs.len()).rev() {
                    let cap = if i + 1 < xs.len() { xs[i + 1] - pitch } else { vw - 16.0 - aw / 2.0 };
                    xs[i] = xs[i].min(cap);
                }
            }
            for i in 0..xs.len() {
                let floor = if i == 0 { 16.0 + aw / 2.0 } else { xs[i - 1] + pitch };
                xs[i] = xs[i].max(floor);
            }
            let mut placed: Vec<(usize, f32)> = want.iter().zip(xs).map(|((i, _), x)| (*i, x)).collect();
            placed.sort_by_key(|p| p.0);
            for ((a, links), (_, x)) in wired.into_iter().zip(placed) {
                let idx = sc.agents.len();
                for (card, kind, live) in links {
                    sc.edges.push(Edge { agent: idx, card, kind, live });
                }
                sc.agents.push(AgentNode {
                    node: Node::Agent(hash(&a.session)),
                    agent: a,
                    x: (x - vw / 2.0) / s_front,
                    y: (y_scr - vh / 2.0) / s_front,
                    z: FRONT_Z * f,
                    w: aw / s_front,
                    h: ah / s_front,
                });
            }
        }
        sc
    }

    fn ov_card_of_window(&self, sc: &Scene, h: Hwnd) -> Option<usize> {
        let node = match self.managed_tile(h) {
            Some(id) => Node::Tile(id),
            None => Node::Win(h),
        };
        sc.cards.iter().position(|c| c.node == node)
    }

    /// The tile area as the overview sees it (same as the desktop's).
    fn ov_bounds(&self) -> Rect {
        self.bounds
    }

    // ---------------------------------------------------------------- input

    /// Keys while the overview is up. True = handled.
    pub(crate) fn overview_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.ov.showing() {
            // Still waiting for the first picture: Esc cancels, everything else passes.
            if ev.keystroke.key == "escape" && self.ov.pending.is_some() {
                self.close_overview(None, cx);
                return true;
            }
            return false;
        }
        let k = &ev.keystroke;
        if k.modifiers.control && k.modifiers.alt {
            return false;
        }
        match k.key.as_str() {
            "escape" => self.close_overview(None, cx),
            "o" if k.modifiers.alt => self.close_overview(None, cx),
            "enter" | "space" => {
                if let Some(n) = self.ov.sel.or(self.ov.hover) {
                    self.close_overview(Some(n), cx);
                }
            }
            "left" | "right" | "up" | "down" | "tab" => {
                self.ov_move_sel(k.key.as_str(), k.modifiers.shift);
                if debug() {
                    eprintln!("overview: key {} selects {:?}", k.key, self.ov.sel);
                }
                cx.notify();
            }
            "0" | "home" => {
                self.ov.yaw = 0.0;
                self.ov.pitch = 0.0;
                self.ov.zoom = 1.0;
                cx.notify();
            }
            _ => {}
        }
        let _ = window;
        true
    }

    fn ov_move_sel(&mut self, dir: &str, back: bool) {
        let sc = self.ov_scene();
        let cam = Cam::new(self.ov.vp.0, self.ov.vp.1, 1.0, self.ov.yaw, self.ov.pitch, self.ov.zoom);
        let mut pts: Vec<(Node, f32, f32)> = sc.cards.iter().map(|c| {
            let (x, y, _, _) = cam.project(c.x, c.y, c.z);
            (c.node, x, y)
        }).collect();
        pts.extend(sc.agents.iter().map(|a| {
            let (x, y, _, _) = cam.project(a.x, a.y, a.z);
            (a.node, x, y)
        }));
        if pts.is_empty() {
            return;
        }
        let cur = self.ov.sel.and_then(|s| pts.iter().position(|p| p.0 == s));
        let Some(cur) = cur else {
            self.ov.sel = Some(pts[0].0);
            return;
        };
        if dir == "tab" {
            let n = pts.len();
            self.ov.sel = Some(pts[if back { (cur + n - 1) % n } else { (cur + 1) % n }].0);
            return;
        }
        let (_, cx_, cy_) = pts[cur];
        let mut best: Option<(f32, Node)> = None;
        for (node, x, y) in &pts {
            let (dx, dy) = (x - cx_, y - cy_);
            let (along, across) = match dir {
                "left" => (-dx, dy.abs()),
                "right" => (dx, dy.abs()),
                "up" => (-dy, dx.abs()),
                _ => (dy, dx.abs()),
            };
            if along <= 4.0 {
                continue;
            }
            let score = along + across * 2.0;
            if best.is_none_or(|(b, _)| score < b) {
                best = Some((score, *node));
            }
        }
        if let Some((_, n)) = best {
            self.ov.sel = Some(n);
        }
    }

    fn ov_set_hover(&mut self, node: Node, on: bool, cx: &mut Context<Self>) {
        if !self.ov.open {
            return;
        }
        let next = if on { Some(node) } else if self.ov.hover == Some(node) { None } else { self.ov.hover };
        if next == self.ov.hover {
            return;
        }
        self.ov.hover = next;
        if debug() {
            eprintln!("overview: hover {next:?}");
        }
        // The window under the cursor refreshes faster.
        let hot = match next {
            Some(Node::Win(h)) => Some(h),
            Some(Node::Tile(id)) => match self.tiles.get(&id).map(|t| &t.kind) {
                Some(Kind::Window { hwnd, .. }) => Some(*hwnd),
                _ => None,
            },
            _ => None,
        };
        if hot != self.ov.hot {
            self.ov.hot = hot;
            if let Some(cap) = &self.ov.cap {
                cap.send(capture::Req::Hot(hot));
            }
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- drawing

    pub(crate) fn overview_el(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let vp = window.viewport_size();
        self.ov.vp = (vp.width.into(), vp.height.into());
        if self.ov_tick(window, cx) {
            window.request_animation_frame();
        }
        let (vw, vh) = self.ov.vp;
        let cam = self.ov_cam();
        let e = ease(self.ov.t);
        let sc = self.ov_scene();
        let accent: Hsla = rgb(ACCENT).into();
        let hover = self.ov.hover;
        let sel = self.ov.sel;

        // What the pointer or the selection is on, and everything wired to it.
        let focus_node = hover.or(sel);
        let mut lit_cards = vec![false; sc.cards.len()];
        let mut lit_agents = vec![false; sc.agents.len()];
        let mut lit_edges = vec![false; sc.edges.len()];
        if let Some(n) = hover {
            for (i, ed) in sc.edges.iter().enumerate() {
                if sc.agents[ed.agent].node == n || sc.cards[ed.card].node == n {
                    lit_edges[i] = true;
                    lit_cards[ed.card] = true;
                    lit_agents[ed.agent] = true;
                }
            }
        }
        let any_lit = lit_edges.iter().any(|l| *l);

        let mut root = div()
            .id("overview")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(crate::glass::backdrop())
            .child(div().absolute().top_0().left_0().size_full().bg(hsla(0.0, 0.0, 0.0, 0.45 * e)))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    if !this.ov.open {
                        return;
                    }
                    if ev.click_count >= 2 {
                        this.ov.yaw = 0.0;
                        this.ov.pitch = 0.0;
                        this.ov.zoom = 1.0;
                        this.ov.orbit = None;
                    } else {
                        this.ov.orbit = Some(Orbit { start: (ev.position.x.into(), ev.position.y.into()), yaw: this.ov.yaw, pitch: this.ov.pitch });
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let Some(o) = &this.ov.orbit else { return };
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.ov.orbit = None;
                    return;
                }
                let (x, y): (f32, f32) = (ev.position.x.into(), ev.position.y.into());
                this.ov.yaw = (o.yaw + (x - o.start.0) * 0.0016).clamp(-MAX_YAW, MAX_YAW);
                this.ov.pitch = (o.pitch - (y - o.start.1) * 0.0016).clamp(-MAX_PITCH, MAX_PITCH);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.ov.orbit.take().is_some() && debug() {
                        eprintln!("overview: view yaw {:.2} pitch {:.2}", this.ov.yaw, this.ov.pitch);
                    }
                    cx.notify();
                }),
            )
            .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _, cx| {
                if !this.ov.open {
                    return;
                }
                let dy: f32 = ev.delta.pixel_delta(px(40.0)).y.into();
                this.ov.zoom = (this.ov.zoom * (dy * 0.0015).exp()).clamp(0.6, 1.7);
                if debug() {
                    eprintln!("overview: zoom {:.2}", this.ov.zoom);
                }
                cx.stop_propagation();
                cx.notify();
            }));

        // Screen rects, once.
        let card_rects: Vec<(Rect, f32, f32)> = sc.cards.iter().map(|c| cam.rect(c.x, c.y, c.z, c.w, c.h)).collect();
        let agent_rects: Vec<(Rect, f32, f32)> = sc.agents.iter().map(|a| cam.rect(a.x, a.y, a.z, a.w, a.h)).collect();

        let mut order: Vec<usize> = (0..sc.cards.len()).collect();
        order.sort_by(|a, b| card_rects[*b].2.total_cmp(&card_rects[*a].2));

        let card_el = |i: usize, this: &Shell, cx: &mut Context<Shell>| -> AnyElement {
            let c = &sc.cards[i];
            let (r, s, _) = card_rects[i];
            let is_hover = hover == Some(c.node);
            let is_sel = sel == Some(c.node);
            let lit = lit_cards[i];
            let grow = if is_hover { 1.025 } else { 1.0 };
            let r = Rect { x: r.x - r.w * (grow - 1.0) / 2.0, y: r.y - r.h * (grow - 1.0) / 2.0, w: r.w * grow, h: r.h * grow };
            let radius = (14.0 * s).clamp(5.0, 14.0);
            let alpha = if c.layer == Layer::Back { e } else { 1.0 };
            let dim = any_lit && !lit && !is_hover;

            // Picture area: the whole card, or inside the tile frame for a tiled app.
            let (ix, iy, iw, ih) = if c.framed {
                let (pad, bar) = (6.0 * s, crate::shell::BAR_H * s);
                (pad, bar, (r.w - 2.0 * pad).max(1.0), (r.h - bar - pad).max(1.0))
            } else {
                (0.0, 0.0, r.w, r.h)
            };
            let picture: AnyElement = match this.ov.thumbs.get(&c.thumb) {
                Some(t) => {
                    let a = t.w as f32 / t.h.max(1) as f32;
                    // Close enough in shape: fill the area. Otherwise fit inside it.
                    let (fx, fy, fw, fh) = if ((iw / ih) / a - 1.0).abs() < 0.04 {
                        (0.0, 0.0, iw, ih)
                    } else if iw / ih > a {
                        ((iw - ih * a) / 2.0, 0.0, ih * a, ih)
                    } else {
                        (0.0, (ih - iw / a) / 2.0, iw, iw / a)
                    };
                    img(ImageSource::Render(t.img.clone()))
                        .absolute()
                        .left(px((ix + fx).round()))
                        .top(px((iy + fy).round()))
                        .w(px(fw.round()))
                        .h(px(fh.round()))
                        .rounded(px(if c.framed { (radius - 5.0).max(2.0) } else { radius }))
                        .object_fit(ObjectFit::Fill)
                        .into_any_element()
                }
                None => {
                    // No picture (hidden behind a filled tile, minimized, or refused capture):
                    // the app's icon, or what kind of tile it is.
                    let sz = (r.h * 0.3).clamp(16.0, 56.0);
                    let icon = c.icon.as_ref().and_then(|k| this.icon(k));
                    let kind = match (&icon, c.node) {
                        (None, Node::Tile(id)) => this.tiles.get(&id).map(|t| match &t.kind {
                            Kind::Term(_) => "Terminal",
                            Kind::Window { .. } => "App",
                            Kind::Monitor => "Monitor",
                            Kind::Agents => "Agents",
                            Kind::Viewfinder => "Viewfinder",
                            Kind::Media => "Files",
                        }),
                        _ => None,
                    };
                    div()
                        .absolute()
                        .left(px(ix))
                        .top(px(iy))
                        .w(px(iw))
                        .h(px(ih))
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.55)
                        .children(icon.map(|i| img(ImageSource::Render(i)).size(px(sz))))
                        .children(kind.filter(|_| iw > 90.0).map(|k| div().text_size(px(12.5)).text_color(rgb(DIM)).child(k)))
                        .into_any_element()
                }
            };

            // Name chip, always the same size so it stays readable at any depth.
            let chip_w = (r.w - 12.0).max(0.0);
            let icon = c.icon.as_ref().and_then(|k| this.icon(k));
            let has_icon = icon.is_some();
            let text_w = chip_w - 16.0 - if has_icon { 20.0 } else { 0.0 };
            let name = clip_chars(&c.title, text_w, 6.6);
            let note = c.note.clone().filter(|_| text_w > 150.0 && !name.is_empty());
            let chip = (e > 0.02 && chip_w > 34.0).then(|| {
                div()
                    .absolute()
                    .left(px(6.0))
                    .top(px(6.0))
                    .h(px(22.0))
                    .max_w(px(chip_w))
                    .px(px(7.0))
                    .rounded(px(7.0))
                    .bg(rgb(0x0a0b0e))
                    .border_1()
                    .border_color(rgba(0xffffff12))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .opacity(e)
                    .children(icon.map(|i| img(ImageSource::Render(i)).size(px(14.0)).flex_none()))
                    .when(!name.is_empty(), |d| {
                        d.child(div().text_size(px(12.0)).text_color(rgb(INK)).whitespace_nowrap().child(name.clone()))
                    })
                    .when_some(note, |d, n| d.child(div().text_size(px(11.0)).text_color(rgb(DIM)).whitespace_nowrap().child(n)))
            });

            let node = c.node;
            let border: Hsla = if is_hover || is_sel {
                accent
            } else if lit {
                accent.opacity(0.6)
            } else {
                rgba(0xffffff16).into()
            };
            let mut el = div()
                .id(("ov-card", i))
                .absolute()
                .left(px(r.x.round()))
                .top(px(r.y.round()))
                .w(px(r.w.round().max(1.0)))
                .h(px(r.h.round().max(1.0)))
                .rounded(px(radius))
                .bg(rgb(TILE_BG))
                .border_1()
                .border_color(border)
                .opacity(alpha)
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_hover(cx.listener(move |this, on: &bool, _, cx| this.ov_set_hover(node, *on, cx)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.ov.open {
                        this.close_overview(Some(node), cx);
                    }
                }))
                .child(picture)
                .children(chip)
                // Stepping back while something else is pointed at: a veil, so the card still
                // hides the lines that pass behind it.
                .when(dim, |d| d.child(div().absolute().top_0().left_0().size_full().rounded(px(radius)).bg(hsla(0.0, 0.0, 0.0, 0.6))));
            if is_hover || is_sel {
                el = el.shadow(vec![BoxShadow {
                    color: accent.opacity(0.3),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(34.0),
                    spread_radius: px(-8.0),
                }]);
            }
            el.into_any_element()
        };

        // Lines: from the top of an agent to the bottom of what it is wired to.
        let tick = self.anim_tick;
        let edge_draw = |i: usize, strong: bool| -> EdgeDraw {
            let ed = &sc.edges[i];
            let (ar, _, _) = agent_rects[ed.agent];
            let (cr, _, _) = card_rects[ed.card];
            let a = (ar.x + ar.w / 2.0, ar.y);
            let inset = (cr.w * 0.5).min(18.0);
            let bx = if sc.cards[ed.card].layer == Layer::Plane {
                a.0.max(cr.x + inset).min((cr.x + cr.w - inset).max(cr.x + inset))
            } else {
                cr.x + cr.w / 2.0
            };
            let b = (bx, cr.y + cr.h);
            let state = sc.agents[ed.agent].agent.state;
            let base: Hsla = match ed.kind {
                EdgeKind::Home => state_color(state),
                EdgeKind::Uses => rgb(INK).into(),
            };
            let quiet = any_lit && !lit_edges[i];
            let alpha = e * match (strong, quiet, ed.kind) {
                (true, _, _) => 0.95,
                (_, true, _) => 0.14,
                (_, _, EdgeKind::Home) => 0.7,
                (_, _, EdgeKind::Uses) => 0.42,
            };
            EdgeDraw {
                a,
                b,
                color: base.opacity(alpha),
                width: if strong { 2.2 } else { 1.5 },
                dashed: ed.kind == EdgeKind::Uses,
                dot: ed.live.then(|| ((tick.wrapping_add(i as u64 * 5)) % 20) as f32 / 20.0),
            }
        };

        // Back layer, lines, then the tile plane: lines to the back pass behind the tiles.
        for &i in order.iter().filter(|i| sc.cards[**i].layer == Layer::Back) {
            root = root.child(card_el(i, self, cx));
        }
        if !sc.edges.is_empty() && e > 0.02 {
            root = root.child(edges_canvas((0..sc.edges.len()).map(|i| edge_draw(i, false)).collect()));
        }
        for &i in order.iter().filter(|i| sc.cards[**i].layer == Layer::Plane) {
            root = root.child(card_el(i, self, cx));
        }
        // The lines of whatever is pointed at are drawn again over everything, whole.
        if any_lit && e > 0.02 {
            root = root.child(edges_canvas((0..sc.edges.len()).filter(|i| lit_edges[*i]).map(|i| edge_draw(i, true)).collect()));
        }

        for (i, a) in sc.agents.iter().enumerate() {
            let (r, _, _) = agent_rects[i];
            let ag = &a.agent;
            let color = state_color(ag.state);
            let is_hover = hover == Some(a.node);
            let is_sel = sel == Some(a.node);
            let dim = any_lit && !lit_agents[i] && !is_hover;
            let (bits, seed) = (invader(&ag.session), hash(&ag.session));
            let text_w = r.w - 44.0 - 26.0;
            let uses: Vec<&str> = ag.uses.iter().filter_map(|(k, _)| agents::app_link(k).map(|a| a.name)).collect();
            let status = match ag.state {
                State::Working if !ag.activity.is_empty() => ag.activity.clone(),
                State::Working => "Working".into(),
                State::YourTurn => "Your turn".into(),
                State::Idle if !uses.is_empty() => format!("Resting. Used {}", uses.join(", ")),
                State::Idle => "Resting".into(),
            };
            let node = a.node;
            let sprite_h = (r.h - 20.0).clamp(18.0, 36.0);
            root = root.child(
                div()
                    .id(("ov-agent", i))
                    .absolute()
                    .left(px(r.x.round()))
                    .top(px(r.y.round()))
                    .w(px(r.w.round()))
                    .h(px(r.h.round()))
                    .px(px(10.0))
                    .rounded(px(16.0))
                    .child(crate::glass::pane(15.0, if is_hover { crate::glass::Pane::Tile } else { crate::glass::Pane::Menu }))
                    .border_1()
                    .border_color(if is_hover || is_sel { color } else if lit_agents[i] { color.opacity(0.6) } else { rgba(0xffffff16).into() })
                    .opacity(e * if dim { 0.45 } else { 1.0 })
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_hover(cx.listener(move |this, on: &bool, _, cx| this.ov_set_hover(node, *on, cx)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.ov.open {
                            this.close_overview(Some(node), cx);
                        }
                    }))
                    .child(div().flex_none().w(px(44.0)).h(px(sprite_h)).child(sprite_canvas(bits, ag.state, tick, seed, color, sprite_h)))
                    .when(text_w > 40.0, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(INK))
                                        .whitespace_nowrap()
                                        .child(clip_chars(&agent_name(ag), text_w, 7.0)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(if ag.state == State::YourTurn { rgb(AMBER) } else { rgb(DIM) })
                                        .whitespace_nowrap()
                                        .child(clip_chars(&status, text_w, 6.1)),
                                ),
                        )
                    }),
            );
        }

        // What the pointer is on, spelled out, and how to get around.
        let caption: Option<String> = focus_node.and_then(|n| match n {
            Node::Agent(_) => sc.agents.iter().enumerate().find(|(_, a)| a.node == n).map(|(i, a)| {
                let mut home = None;
                let mut uses = Vec::new();
                for ed in sc.edges.iter().filter(|ed| ed.agent == i) {
                    let t = sc.cards[ed.card].title.to_string();
                    match ed.kind {
                        EdgeKind::Home => home = Some(t),
                        EdgeKind::Uses => uses.push(t),
                    }
                }
                let mut s = agent_name(&a.agent);
                if let Some(h) = home {
                    s.push_str(&format!("   runs in {}", short_name(&h, 40)));
                }
                if !uses.is_empty() {
                    s.push_str(&format!("   using {}", uses.iter().map(|u| short_name(u, 28)).collect::<Vec<_>>().join(", ")));
                }
                s
            }),
            _ => sc.cards.iter().enumerate().find(|(_, c)| c.node == n).map(|(i, c)| {
                let who: Vec<String> = sc.edges.iter().filter(|ed| ed.card == i).map(|ed| agent_name(&sc.agents[ed.agent].agent)).collect();
                let mut s = short_name(&c.title, 70);
                if !who.is_empty() {
                    s.push_str(&format!("   agents: {}", who.iter().map(|w| short_name(w, 28)).collect::<Vec<_>>().join(", ")));
                }
                s
            }),
        });
        let hint = if sc.agents.is_empty() {
            "Click a window to go there  \u{00b7}  Drag to look around  \u{00b7}  Scroll to zoom  \u{00b7}  Esc to return"
        } else {
            "Click a window or an agent to go there  \u{00b7}  Solid line: where an agent runs  \u{00b7}  Dashed line: an app it is using  \u{00b7}  Drag to look around  \u{00b7}  Esc to return"
        };
        root = root.child(
            div()
                .absolute()
                .left_0()
                .bottom(px(10.0))
                .w(px(vw))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .opacity(e)
                .children(caption.map(|c| div().text_size(px(12.5)).text_color(rgb(INK)).whitespace_nowrap().child(c)))
                .child(div().text_size(px(12.0)).text_color(rgb(DIM)).whitespace_nowrap().child(if vw > 1100.0 || sc.agents.is_empty() { hint } else { "Click to go there  \u{00b7}  Esc to return" })),
        );
        // Nothing shows through the menu bar when the view is tilted up.
        root = root.child(div().absolute().top_0().left_0().w(px(vw)).h(px(TOP_H)).overflow_hidden().child(crate::glass::backdrop()).child(div().absolute().top_0().left_0().size_full().bg(hsla(0.0, 0.0, 0.0, 0.45 * e))));
        let _ = vh;
        root.into_any_element()
    }

    // ---------------------------------------------------------------- tests

    /// Turn the view, as dragging does.
    pub(crate) fn ov_look(&mut self, yaw: f32, pitch: f32) {
        self.ov.yaw = yaw.clamp(-MAX_YAW, MAX_YAW);
        self.ov.pitch = pitch.clamp(-MAX_PITCH, MAX_PITCH);
    }

    /// `--overview-test`: open the overview a few seconds in; `--ov-orbit` turns the view,
    /// `--ov-go` then picks the first terminal and returns to the desktop.
    pub(crate) fn overview_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.focus;
        self.add_widget(crate::widgets::Widget::Agents);
        self.add_widget(crate::widgets::Widget::Monitor);
        self.new_terminal(window, cx);
        let orbit = crate::dev_flag("--ov-orbit");
        if crate::dev_flag("--ov-dummy") {
            // A real window in a tile, to check its live picture.
            let exe = std::env::current_exe().unwrap_or_default().to_string_lossy().to_string();
            if winmgr::launch_args(&exe, "--dummy-window") {
                self.pending_launch = Some(Instant::now() + Duration::from_secs(10));
                self.pending_title = Some("hg-dummy".into());
            }
        }
        let go = crate::dev_flag("--ov-go");
        cx.spawn_in(window, async move |this, cx| {
            // Something typed just before opening: the tile pictures must show it, which
            // proves they are taken at that moment and aren't an older frame.
            cx.background_executor().timer(Duration::from_millis(2500)).await;
            this.update(cx, |s, cx| {
                if let Some(id) = first {
                    s.send_to_term(id, b"echo FRESH-MARKER-7781\r");
                    cx.notify();
                }
            })
            .ok();
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let t0 = Instant::now();
            this.update_in(cx, |s, window, cx| s.toggle_overview(window, cx)).ok();
            // Report how long the wait for the first picture took.
            loop {
                cx.background_executor().timer(Duration::from_millis(5)).await;
                let open = this.update(cx, |s, _| s.ov.open).unwrap_or(true);
                if open {
                    eprintln!("overview: showing after {} ms", t0.elapsed().as_millis());
                    break;
                }
            }
            if orbit {
                cx.background_executor().timer(Duration::from_millis(600)).await;
                this.update(cx, |s, cx| {
                    s.ov.yaw = 0.34;
                    s.ov.pitch = 0.12;
                    cx.notify();
                })
                .ok();
            }
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            this.update(cx, |s, _| {
                let sc = s.ov_scene();
                eprintln!(
                    "overview: {} cards ({} with a picture), {} agents, {} lines",
                    sc.cards.len(),
                    sc.cards.iter().filter(|c| s.ov.thumbs.contains_key(&c.thumb)).count(),
                    sc.agents.len(),
                    sc.edges.len()
                );
                for c in sc.cards.iter().filter(|c| c.framed) {
                    eprintln!("overview: tiled app '{}' picture={}", c.title, s.ov.thumbs.get(&c.thumb).map(|t| format!("{}x{}", t.w, t.h)).unwrap_or("none".into()));
                }
                let mut counts: Vec<u32> = s.ov.frames.values().copied().collect();
                counts.sort_unstable_by(|a, b| b.cmp(a));
                eprintln!("overview: live pictures per window so far {counts:?}");
            })
            .ok();
            if crate::dev_flag("--ov-hover") {
                // As if the pointer were on the first agent that is wired to something.
                this.update(cx, |s, cx| {
                    let sc = s.ov_scene();
                    s.ov.hover = sc.edges.first().map(|e| sc.agents[e.agent].node);
                    eprintln!("overview: test hover {:?}", s.ov.hover);
                    cx.notify();
                })
                .ok();
            }
            if go {
                cx.background_executor().timer(Duration::from_millis(2500)).await;
                this.update(cx, |s, cx| {
                    if let Some(id) = first {
                        eprintln!("overview: going to tile {id}");
                        s.close_overview(Some(Node::Tile(id)), cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that would pull in gpui's own `test` attribute.
    use super::{BACK_Z, Cam, FRONT_Z, PLANE_SCALE, clip_chars};

    #[test]
    fn desktop_pose_is_pixel_aligned() {
        // At t = 0 the plane maps 1:1 onto the screen, so the first frame matches the desktop.
        let cam = Cam::new(1600.0, 900.0, 0.0, 0.4, 0.2, 1.3);
        let (x, y, s, _) = cam.project(-300.0, 120.0, 0.0);
        assert!((x - 500.0).abs() < 0.01 && (y - 570.0).abs() < 0.01 && (s - 1.0).abs() < 0.0001);
    }

    #[test]
    fn overview_pose_scales_the_plane_and_orders_depth() {
        let cam = Cam::new(1600.0, 900.0, 1.0, 0.0, 0.0, 1.0);
        let (_, _, s, d_plane) = cam.project(0.0, 0.0, 0.0);
        assert!((s - PLANE_SCALE).abs() < 0.0001);
        let f = 900.0 * 1.4;
        let (_, _, s_back, d_back) = cam.project(0.0, 0.0, BACK_Z * f);
        let (_, _, s_front, d_front) = cam.project(0.0, 0.0, FRONT_Z * f);
        assert!(s_back < s && s < s_front);
        assert!(d_front < d_plane && d_plane < d_back);
    }

    #[test]
    fn turning_moves_layers_apart() {
        // Parallax: with the view turned, a point behind the plane shifts one way and a point
        // in front the other.
        let cam = Cam::new(1600.0, 900.0, 1.0, 0.3, 0.0, 1.0);
        let f = 900.0 * 1.4;
        let (xb, _, _, _) = cam.project(0.0, 0.0, BACK_Z * f);
        let (xf, _, _, _) = cam.project(0.0, 0.0, FRONT_Z * f);
        assert!(xb > 800.0 && xf < 800.0);
    }

    #[test]
    fn clip_chars_fits_width() {
        assert_eq!(clip_chars("hello   world", 200.0, 6.0), "hello world");
        assert!(clip_chars("a very long window title indeed", 60.0, 6.0).chars().count() <= 10);
        assert_eq!(clip_chars("x", 10.0, 6.0), "");
    }
}

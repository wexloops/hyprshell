//! Widget tiles: Agents, Viewfinder, Media Browser, Monitor.

use crate::agents::{self, State};
use crate::layout::{Rect, TileId};
use crate::media::{self, MediaKind, Size, STRIP_FRAMES};
use crate::prof::{HISTORY, ProcRow, Series};
use crate::shell::{ACCENT, BAR_H, DIM, INK, Kind, Shell, Tile};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

pub(crate) const AMBER: u32 = 0xffc46b;
pub(crate) const FAINT: u32 = 0x545963;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Widget {
    Agents,
    Viewfinder,
    Media,
    Monitor,
}

impl Widget {
    pub fn title(self) -> &'static str {
        match self {
            Widget::Agents => "Agents",
            Widget::Viewfinder => "Viewfinder",
            Widget::Media => "Files",
            Widget::Monitor => "Monitor",
        }
    }
    pub(crate) fn of(k: &Kind) -> Option<Widget> {
        match k {
            Kind::Agents => Some(Widget::Agents),
            Kind::Viewfinder => Some(Widget::Viewfinder),
            Kind::Media => Some(Widget::Media),
            Kind::Monitor => Some(Widget::Monitor),
            _ => None,
        }
    }
    pub(crate) fn kind(self) -> Kind {
        match self {
            Widget::Agents => Kind::Agents,
            Widget::Viewfinder => Kind::Viewfinder,
            Widget::Media => Kind::Media,
            Widget::Monitor => Kind::Monitor,
        }
    }
    pub(crate) fn aspect(self) -> Option<f32> {
        match self {
            Widget::Viewfinder => Some(16.0 / 9.0),
            _ => None,
        }
    }
}

/// Viewfinder state: follows the newest thing agents make unless you pick something.
#[derive(Default)]
pub struct VfState {
    pub pinned: Option<PathBuf>,
    pub scrub: Option<f32>,
}

// ---------------------------------------------------------------- small pieces

fn spark(hist: Vec<f32>, max: f32, color: Hsla) -> impl IntoElement {
    canvas(
        move |_, _, _| (),
        move |b, _, window, _| {
            let w: f32 = b.size.width.into();
            let h: f32 = b.size.height.into();
            let bw = w / HISTORY as f32;
            let start = HISTORY.saturating_sub(hist.len());
            window.paint_quad(fill(b, hsla(0.0, 0.0, 1.0, 0.03)));
            for (i, v) in hist.iter().enumerate() {
                let bh = (v / max.max(0.001)).clamp(0.0, 1.0) * h;
                if bh < 0.5 {
                    continue;
                }
                let x = b.origin.x + px((start + i) as f32 * bw);
                let y = b.origin.y + px(h - bh);
                window.paint_quad(fill(
                    Bounds { origin: point(x, y), size: size(px((bw - 1.0).max(1.0)), px(bh)) },
                    color,
                ));
            }
        },
    )
    .flex_1()
    .h(px(24.0))
}

fn row(s: &Series, hot: bool, accent: Hsla) -> Div {
    let value = if s.unit == "%" {
        format!("{:.0}%", s.now)
    } else if s.unit.contains("/s") {
        format!("{:.1}{}", s.now, s.unit)
    } else {
        format!("{:.1} / {:.0}{}", s.now, s.max, s.unit)
    };
    div()
        .h(px(36.0))
        .flex()
        .items_center()
        .gap(px(14.0))
        .child(
            div()
                .w(px(56.0))
                .text_size(px(12.5))
                .font_weight(if hot { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(if hot { rgb(INK) } else { rgb(DIM) })
                .child(s.label),
        )
        .child(spark(s.hist.iter().copied().collect(), s.max, if hot { accent } else { rgb(0x3a3f4a).into() }))
        .child(div().w(px(108.0)).flex().justify_end().text_size(px(12.5)).text_color(rgb(INK)).child(value))
}

fn label(t: impl Into<SharedString>) -> Div {
    div().text_size(px(12.0)).text_color(rgb(DIM)).child(t.into())
}

fn body() -> Div {
    div().size_full().pt(px(BAR_H + 2.0)).px(px(16.0)).pb(px(12.0)).flex().flex_col().overflow_hidden()
}

fn fit(aspect: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
    let (fw, fh) = if w / h > aspect { (h * aspect, h) } else { (w, w / aspect) };
    ((w - fw) / 2.0, (h - fh) / 2.0, fw, fh)
}

/// A frame from a horizontal strip, shown like a CSS sprite.
pub(crate) fn strip_frame(path: PathBuf, frame: u32, w: f32, h: f32) -> Div {
    div().w(px(w)).h(px(h)).overflow_hidden().relative().child(
        img(path)
            .absolute()
            .left(px(-(frame as f32) * w))
            .top_0()
            .w(px(w * STRIP_FRAMES as f32))
            .h(px(h))
            .object_fit(ObjectFit::Fill),
    )
}

// ---------------------------------------------------------------- invaders

pub(crate) fn hash(s: &str) -> u64 {
    // FNV-1a: stable across runs, so a session keeps its face.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

const INV_W: usize = 11;
const INV_H: usize = 8;

/// Six original half-sprites (6 columns, the last is the center line), mirrored to 11 wide.
const TEMPLATES: [[&str; INV_H]; 6] = [
    ["..#...", "...#..", "..####", ".##.##", "######", "#.####", "#.#...", "...##."],
    ["....##", "...###", "..####", ".##.##", ".#####", "...#.#", "..#.#.", ".#.#.."],
    ["...###", ".#####", "######", "##..##", "######", "..##..", ".##..#", "##...."],
    ["#.....", ".#..##", ".#####", "##.#.#", "######", ".#####", ".#...#", "#....."],
    ["...###", ".#####", "######", "#..#.#", "######", "######", "##.##.", "#...#."],
    ["..#..#", "...#.#", "..####", ".#.###", "######", "#.##.#", "#.#...", "..#..."],
];

/// An 11x8 invader with two leg frames: one of the templates, nudged by the session id so
/// every session has its own face.
pub(crate) fn invader(session: &str) -> [[u16; INV_H]; 2] {
    let mut x = hash(session) | 1;
    let mut rnd = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let t = &TEMPLATES[(rnd() % TEMPLATES.len() as u64) as usize];
    let mut half = [[false; 6]; INV_H];
    for (r, row) in t.iter().enumerate() {
        for (c, ch) in row.chars().enumerate() {
            half[r][c] = ch == '#';
        }
    }
    // A couple of small mutations along the edges (never touching the eyes on row 3).
    for _ in 0..2 {
        let r = [1usize, 2, 4, 5][(rnd() % 4) as usize];
        let c = (rnd() % 3) as usize;
        half[r][c] = !half[r][c];
    }
    let mut frames = [[0u16; INV_H]; 2];
    for (f, frame) in frames.iter_mut().enumerate() {
        let mut h = half;
        if f == 1 {
            // Second frame: the legs step (outer columns of the leg rows swap sides).
            for row in h.iter_mut().skip(6) {
                row[..5].reverse();
            }
        }
        for (r, row) in h.iter().enumerate() {
            let mut bits = 0u16;
            for c in 0..6 {
                if row[c] {
                    bits |= 1 << c;
                    bits |= 1 << (INV_W - 1 - c);
                }
            }
            frame[r] = bits;
        }
    }
    frames
}

/// Draws an invader in its state: working ones march, bob and fire; waiting ones blink an
/// exclamation mark; idle ones sleep.
/// The liveliest invader drawn in the last frame (0 none, 1 asleep, 2 waiting, 3 working). The
/// animation clock follows it, so a window with no invader on it is never redrawn for them.
pub(crate) static SPRITE_PACE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub(crate) fn sprite_canvas(bits: [[u16; INV_H]; 2], state: State, tick: u64, seed: u64, color: Hsla, height: f32) -> impl IntoElement {
    let pace = match state {
        State::Working => 3,
        State::YourTurn => 2,
        _ => 1,
    };
    SPRITE_PACE.fetch_max(pace, std::sync::atomic::Ordering::Relaxed);
    canvas(
        move |_, _, _| (),
        move |b, _, window, _| {
            let sprite = crate::sprites::Sprite { bounds: b, mask: window.content_mask(), bits, state, seed, color };
            if let Some(sprite) = crate::sprites::take(sprite) {
                paint_invader(&sprite, tick, window);
            }
        },
    )
    .w_full()
    .h(px(height))
}

pub(crate) fn paint_invader(sprite: &crate::sprites::Sprite, tick: u64, window: &mut Window) {
    let crate::sprites::Sprite { bounds: b, bits, state, seed, color, .. } = *sprite;
    let w: f32 = b.size.width.into();
    let h: f32 = b.size.height.into();
    let ps = ((h / (INV_H as f32 + 6.0)).min(w / (INV_W as f32 + 4.0))).floor().max(1.0);
    let t = tick.wrapping_add(seed % 13);
    let (frame, bob) = match state {
        State::Working => (((t / 3) % 2) as usize, if (t / 4) % 2 == 0 { 0.0 } else { ps }),
        State::YourTurn => (0, if (t / 8) % 2 == 0 { 0.0 } else { ps * 0.5 }),
        State::Idle => (0, 0.0),
    };
    let sw = INV_W as f32 * ps;
    let sh = INV_H as f32 * ps;
    let ox = b.origin.x + px(((w - sw) / 2.0).floor());
    let oy = b.origin.y + px((h - sh - ps * 2.0).floor() + bob);
    let px_at = |x: f32, y: f32, s: f32, c: Hsla, window: &mut Window| {
        window.paint_quad(fill(Bounds { origin: point(x.into(), y.into()), size: size(px(s), px(s)) }, c));
    };
    let _ = px_at;
    for (r, row) in bits[frame].iter().enumerate() {
        for c in 0..INV_W {
            if row & (1 << c) == 0 {
                continue;
            }
            let x = ox + px(c as f32 * ps);
            let y = oy + px(r as f32 * ps);
            // Soft bloom behind each lit pixel, then the pixel.
            if state != State::Idle {
                window.paint_quad(fill(
                    Bounds { origin: point(x - px(ps), y - px(ps)), size: size(px(ps * 3.0), px(ps * 3.0)) },
                    color.opacity(0.07),
                ));
            }
            window.paint_quad(fill(
                Bounds { origin: point(x, y), size: size(px(ps - 1.0), px(ps - 1.0)) },
                color,
            ));
        }
    }
    let cx_ = ox + px(sw / 2.0 - ps / 2.0);
    match state {
        State::Working => {
            // A shot rising from the head every few ticks.
            let travel = (t % 10) as f32;
            if travel < 7.0 {
                let y = oy - px(ps * (1.0 + travel * 1.2));
                if f32::from(y) > f32::from(b.origin.y) {
                    window.paint_quad(fill(
                        Bounds { origin: point(cx_, y), size: size(px(ps), px(ps * 2.0)) },
                        color.opacity(1.0 - travel / 8.0),
                    ));
                }
            }
        }
        State::YourTurn => {
            if (t / 5) % 2 == 0 {
                let y = oy - px(ps * 5.0);
                window.paint_quad(fill(Bounds { origin: point(cx_, y), size: size(px(ps), px(ps * 2.0)) }, color));
                window.paint_quad(fill(
                    Bounds { origin: point(cx_, y + px(ps * 3.0)), size: size(px(ps), px(ps)) },
                    color,
                ));
            }
        }
        State::Idle => {
            // Two small z's drifting up and fading.
            for k in 0..2u64 {
                let phase = ((t + k * 9) % 18) as f32 / 18.0;
                let zx = ox + px(sw + ps * (1.0 + phase * 2.0));
                let zy = oy - px(ps * phase * 6.0);
                let a = (1.0 - phase) * 0.8;
                let z = ps.max(2.0) * 0.6;
                for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (2.0, 0.0), (1.0, 1.0), (0.0, 2.0), (1.0, 2.0), (2.0, 2.0)] {
                    window.paint_quad(fill(
                        Bounds { origin: point(zx + px(dx * z), zy + px(dy * z)), size: size(px(z), px(z)) },
                        color.opacity(a),
                    ));
                }
            }
        }
    }
}

impl Shell {
    // ---------------------------------------------------------------- tiles

    pub(crate) fn widget_tile(&self, w: Widget) -> Option<TileId> {
        self.tiles.iter().find_map(|(id, t)| (Widget::of(&t.kind) == Some(w)).then_some(*id))
    }

    pub(crate) fn toggle_widget(&mut self, w: Widget, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.widget_tile(w) {
            self.reveal(id, window, cx);
            return;
        }
        let id = self.add_widget(w);
        if w == Widget::Media {
            self.files_go(crate::files::Place::Recent, false, cx);
        }
        self.set_focus(id, window, cx);
    }

    pub(crate) fn add_widget(&mut self, w: Widget) -> TileId {
        let id = self.next_id;
        self.next_id += 1;
        self.tiles.insert(id, Tile { title: w.title().into(), aspect: w.aspect(), kind: w.kind() });
        self.place_new(id);
        self.zoom = None;
        id
    }

    pub(crate) fn widget_el(&self, id: TileId, r: Rect, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.tiles.get(&id)?;
        Some(match t.kind {
            Kind::Monitor => self.monitor_el(),
            Kind::Agents if r.w < 560.0 => self.agents_compact_el(cx),
            Kind::Agents => self.agents_el(cx),
            Kind::Viewfinder => self.viewfinder_el(r, cx),
            Kind::Media => self.files_el(r, cx),
            _ => return None,
        })
    }

    // ---------------------------------------------------------------- monitor

    fn monitor_el(&self) -> AnyElement {
        let accent: Hsla = rgb(ACCENT).into();
        let s = self.stats.lock().clone();
        let mut b = body();
        if s.has_gpu {
            b = b
                .child(label(format!("{}   {:.0}\u{00B0}C", s.gpu_name, s.gpu_temp)).pb(px(2.0)))
                .child(row(&s.gpu, true, accent))
                .child(row(&s.vram, true, accent));
        }
        b = b.child(row(&s.cpu, false, accent));

        if !s.cores.is_empty() {
            let cores = s.cores.clone();
            b = b.child(
                div()
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .child(div().w(px(56.0)))
                    .child(
                        canvas(
                            move |_, _, _| (),
                            move |bd, _, window, _| {
                                let w: f32 = bd.size.width.into();
                                let h: f32 = bd.size.height.into();
                                let n = cores.len().max(1) as f32;
                                let cw = w / n;
                                for (i, c) in cores.iter().enumerate() {
                                    let x = bd.origin.x + px(i as f32 * cw);
                                    let cwp = px((cw - 2.0).max(1.0));
                                    window.paint_quad(fill(
                                        Bounds { origin: point(x, bd.origin.y), size: size(cwp, px(h)) },
                                        hsla(0.0, 0.0, 1.0, 0.04),
                                    ));
                                    let bh = (c / 100.0).clamp(0.0, 1.0) * h;
                                    window.paint_quad(fill(
                                        Bounds { origin: point(x, bd.origin.y + px(h - bh)), size: size(cwp, px(bh)) },
                                        rgb(0x5a606c),
                                    ));
                                }
                            },
                        )
                        .flex_1()
                        .h(px(18.0)),
                    )
                    .child(
                        div()
                            .w(px(108.0))
                            .flex()
                            .justify_end()
                            .text_size(px(12.0))
                            .text_color(rgb(DIM))
                            .child(format!("{} cores", s.cores.len())),
                    ),
            );
        }
        b = b
            .child(row(&s.ram, false, accent))
            .child(row(&s.net_down, false, accent))
            .child(row(&s.net_up, false, accent))
            .child(row(&s.disk_read, false, accent))
            .child(row(&s.disk_write, false, accent));

        // Drive space: name, how full, what's free.
        if !s.drives.is_empty() {
            b = b.child(div().pt(px(12.0)).pb(px(2.0)).text_size(px(12.0)).text_color(rgb(DIM)).child("Drives"));
            for d in &s.drives {
                let used = 1.0 - d.free as f32 / d.total as f32;
                let tone: Hsla = if used > 0.95 {
                    hsla(0.0, 0.75, 0.62, 1.0)
                } else if used > 0.85 {
                    rgb(AMBER).into()
                } else {
                    accent.opacity(0.85)
                };
                b = b.child(
                    div()
                        .h(px(24.0))
                        .flex()
                        .items_center()
                        .gap(px(14.0))
                        .child(
                            div()
                                .w(px(150.0))
                                .text_size(px(12.5))
                                .text_color(rgb(INK))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(d.label.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h(px(8.0))
                                .rounded(px(4.0))
                                .bg(hsla(0.0, 0.0, 1.0, 0.06))
                                .child(div().h_full().w(relative(used.clamp(0.0, 1.0))).rounded(px(4.0)).bg(tone)),
                        )
                        .child(
                            div()
                                .w(px(150.0))
                                .flex()
                                .justify_end()
                                .text_size(px(12.0))
                                .text_color(if used > 0.85 { tone } else { rgb(DIM).into() })
                                .child(format!("{} free of {}", media::human_size(d.free), media::human_size(d.total))),
                        ),
                );
            }
        }

        let has_vram = s.table.iter().any(|r| r.vram_gb.is_some());
        let head = |t: &'static str, w: f32| {
            div().w(px(w)).flex().justify_end().text_size(px(12.0)).text_color(rgb(DIM)).child(t)
        };
        b = b.child(
            div()
                .pt(px(12.0))
                .pb(px(4.0))
                .flex()
                .items_center()
                .child(div().flex_1().text_size(px(12.0)).text_color(rgb(DIM)).child("Busiest processes"))
                .child(head("CPU", 56.0))
                .child(head("RAM", 76.0))
                .when(has_vram, |d| d.child(head("VRAM", 76.0))),
        );
        let cell = |t: String, w: f32| {
            div().w(px(w)).flex().justify_end().text_size(px(12.5)).text_color(rgb(INK)).child(t)
        };
        for ProcRow { name, cpu, ram_gb, vram_gb } in s.table.iter() {
            b = b.child(
                div()
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(80.0))
                            .text_size(px(12.5))
                            .text_color(rgb(INK))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(SharedString::from(name.clone())),
                    )
                    .child(cell(format!("{cpu:.0}%"), 56.0))
                    .child(cell(format!("{ram_gb:.1} GB"), 76.0))
                    .when(has_vram, |d| {
                        d.child(cell(vram_gb.map(|v| format!("{v:.1} GB")).unwrap_or_default(), 76.0))
                    }),
            );
        }
        b.into_any_element()
    }

    // ---------------------------------------------------------------- agents

    /// The terminal tile a session is running in, if it's one of ours.
    pub(crate) fn agent_tile(&self, a: &agents::Agent) -> Option<TileId> {
        if crate::showcase::on() {
            let end = format!("/{}", a.project);
            return self.tiles.iter().find(|(_, t)| t.title.ends_with(&end)).map(|(id, _)| *id);
        }
        let mut best: Option<(TileId, SystemTime)> = None;
        for (id, t) in &self.tiles {
            let Kind::Term(tm) = &t.kind else { continue };
            for tab in &tm.tabs {
                let (Some(p), born) = (&tab.path, &tab.born) else { continue };
                if p != &a.cwd {
                    continue;
                }
                // Prefer the newest terminal opened before the session began.
                let ok = *born <= a.started + Duration::from_secs(5);
                if ok && best.is_none_or(|(_, b)| *born > b) {
                    best = Some((*id, *born));
                }
            }
        }
        best.map(|b| b.0).or_else(|| {
            let hits: Vec<TileId> = self
                .tiles
                .iter()
                .filter_map(|(id, t)| match &t.kind {
                    Kind::Term(tm) if tm.tabs.iter().any(|x| x.path.as_ref() == Some(&a.cwd)) => Some(*id),
                    _ => None,
                })
                .collect();
            (hits.len() == 1).then(|| hits[0])
        })
    }

    /// A fresh terminal with Claude Code starting in it.
    pub(crate) fn new_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.new_terminal_id(window, cx) else { return };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            this.update(cx, |s, _| s.send_to_term(id, b"claude\r")).ok();
        })
        .detach();
    }

    /// Sessions minus the ones you dismissed (they come back once their log grows).
    pub(crate) fn visible_agents(&self) -> Vec<agents::Agent> {
        let list = self.agents.lock().1.clone();
        list.into_iter().filter(|a| self.dismissed.get(&a.session) != Some(&a.len)).collect()
    }

    /// ✕ on an agent: close its tile (ending the session), or hide an outside one.
    pub(crate) fn agent_close(&mut self, agent: &agents::Agent, cx: &mut Context<Self>) {
        if let Some(id) = self.agent_tile(agent) {
            self.close_tile(id, cx);
            return;
        }
        self.dismissed.insert(agent.session.clone(), agent.len);
        self.show_toast(format!("Hid {}. It comes back when it does something new.", agent_name(agent)), cx);
        cx.notify();
    }

    /// Show where an agent lives: its tile, the window it runs in, or (when it's resting and
    /// nowhere to be found) a fresh terminal resuming that session.
    pub(crate) fn agent_click(&mut self, agent: &agents::Agent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.agent_tile(agent) {
            self.reveal(id, window, cx);
            return;
        }
        if let Some(h) = self.agent_window(agent) {
            match self.managed_tile(h) {
                Some(id) => self.reveal(id, window, cx),
                None if !self.desktop_mode && !self.test => self.adopt(h, None, cx),
                None => crate::winmgr::activate(h),
            }
            return;
        }
        if agent.state == State::Working {
            self.show_toast(format!("{} is working in a window the shell can't see", agent.project), cx);
            return;
        }
        // Resume it here.
        let dir = linux_path(&agent.cwd);
        // Both values come from transcript files: only a UUID-shaped id and a plain path get typed.
        let id_ok = !agent.session.is_empty() && agent.session.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
        if !id_ok || dir.chars().any(|c| c.is_control()) {
            self.show_toast(format!("Can't resume {}: unexpected session details", agent.project), cx);
            return;
        }
        let cmd = format!("cd '{}' && claude --resume {}\r", dir.replace('\'', "'\\''"), agent.session);
        let Some(id) = self.new_terminal_id(window, cx) else { return };
        self.show_toast(format!("Resuming {}", agent.project), cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            this.update(cx, |s, _| s.send_to_term(id, cmd.as_bytes())).ok();
        })
        .detach();
    }

    /// The desktop window most likely hosting a session: a terminal or Claude window whose title
    /// shows Claude's status mark or the project name.
    pub(crate) fn agent_window(&self, agent: &agents::Agent) -> Option<crate::winmgr::Hwnd> {
        let project = agent.project.to_lowercase();
        let mut best: Option<(i32, crate::winmgr::Hwnd)> = None;
        for w in &self.windows {
            let title = w.title.to_lowercase();
            let exe = std::path::Path::new(&w.icon_key)
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let terminal = matches!(
                exe.as_str(),
                "windowsterminal.exe" | "wezterm-gui.exe" | "alacritty.exe" | "code.exe" | "cursor.exe" | "conhost.exe" | "openconsole.exe" | "warp.exe" | "claude.exe"
            );
            let marked = w.title.starts_with('\u{2733}') || w.title.chars().next().is_some_and(|c| ('\u{2800}'..='\u{28ff}').contains(&c));
            let mut score = 0;
            if !project.is_empty() && title.contains(&project) {
                score += 3;
            }
            if marked {
                score += 2;
            }
            if title.contains("claude") {
                score += 2;
            }
            if terminal {
                score += 1;
            } else {
                score -= 2;
            }
            if score >= 3 && best.is_none_or(|(b, _)| score > b) {
                best = Some((score, w.hwnd));
            }
        }
        best.map(|b| b.1)
    }

    /// The dock's agent strip: one invader per live session, clickable.
    pub(crate) fn agents_dock_el(&self, max: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let list = self.visible_agents();
        let shown: Vec<_> = list
            .into_iter()
            .filter(|a| a.state != State::Idle || a.age_secs < 30 * 60)
            .take(max.min(8))
            .collect();
        if shown.is_empty() {
            return None;
        }
        let tick = self.anim_tick;
        let mut strip = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .px(px(8.0))
            .h(px(56.0))
            .rounded(px(18.0))
            .child(crate::glass::pane(17.0, crate::glass::Pane::Dock))
            .border_1()
            .border_color(rgba(0xffffff18));
        for (i, a) in shown.into_iter().enumerate() {
            let color: Hsla = match a.state {
                State::Working => rgb(ACCENT).into(),
                State::YourTurn => rgb(AMBER).into(),
                State::Idle => rgb(FAINT).into(),
            };
            let (bits, state, seed) = (invader(&a.session), a.state, hash(&a.session));
            let name = agent_name(&a);
            let agent = a.clone();
            strip = strip.child(
                div()
                    .id(("dock-agent", i))
                    .w(px(52.0))
                    .h(px(50.0))
                    .rounded(px(12.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff12)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| this.agent_click(&agent, window, cx)))
                    .child(div().w(px(44.0)).h(px(34.0)).child(sprite_canvas(bits, state, tick, seed, color, 34.0)))
                    .child(
                        div()
                            .w(px(50.0))
                            .overflow_hidden()
                            .flex()
                            .justify_center()
                            .text_size(px(9.0))
                            .text_color(if state == State::Idle { rgb(FAINT) } else { rgb(DIM) })
                            .child(short_name(&name, 9)),
                    ),
            );
        }
        Some(strip.into_any_element())
    }

    /// Narrow tiles: one row per session, a small invader beside what it's doing.
    fn agents_compact_el(&self, cx: &mut Context<Self>) -> AnyElement {
        let list = self.visible_agents();
        let tick = self.anim_tick;
        let working = list.iter().filter(|a| a.state == State::Working).count();
        let mut rows = div().id("agents-rows").flex_1().overflow_y_scroll().flex().flex_col().gap(px(2.0));
        if list.is_empty() {
            rows = rows.child(label("No sessions in the last 3 hours"));
        }
        for (i, a) in list.iter().enumerate() {
            let color: Hsla = match a.state {
                State::Working => rgb(ACCENT).into(),
                State::YourTurn => rgb(AMBER).into(),
                State::Idle => rgb(0x5a606c).into(),
            };
            let status = match a.state {
                State::Working => a.activity.clone(),
                State::YourTurn => format!("Your turn: {}", a.activity),
                State::Idle => if a.age_secs < 3600 { format!("Resting, {} min", a.age_secs / 60) } else { format!("Resting, {} h", a.age_secs / 3600) },
            };
            let agent = a.clone();
            let agent_x = a.clone();
            let (bits, state, seed) = (invader(&a.session), a.state, hash(&a.session));
            rows = rows.child(
                div()
                    .id(("agent-row", i))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .p(px(6.0))
                    .rounded(px(10.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff0a)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| this.agent_click(&agent, window, cx)))
                    .child(div().flex_none().w(px(46.0)).h(px(38.0)).child(sprite_canvas(bits, state, tick, seed, color, 38.0)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if state == State::Idle { rgb(DIM) } else { rgb(INK) })
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(SharedString::from(agent_name(a))),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(match state {
                                        State::Working => rgb(INK),
                                        State::YourTurn => rgb(AMBER),
                                        State::Idle => rgb(FAINT),
                                    })
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(SharedString::from(status)),
                            ),
                    )
                    .child(close_x(("agent-row-x", i)).on_click(cx.listener(move |this, _, _, cx| this.agent_close(&agent_x, cx)))),
            );
        }
        body()
            .gap(px(4.0))
            .child(label(format!("{} sessions, {} working", list.len(), working)))
            .child(rows)
            .into_any_element()
    }

    fn agents_el(&self, cx: &mut Context<Self>) -> AnyElement {
        let list = self.visible_agents();
        let tick = self.anim_tick;
        let working = list.iter().filter(|a| a.state == State::Working).count();
        let header = div()
            .flex()
            .items_center()
            .pb(px(8.0))
            .child(label(if list.is_empty() {
                "No Claude Code sessions in the last 3 hours".to_string()
            } else {
                format!("{} sessions, {} working", list.len(), working)
            }))
            .child(div().flex_1())
            .child(
                div()
                    .id("new-agent")
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(8.0))
                    .text_size(px(12.5))
                    .text_color(rgb(INK))
                    .bg(rgba(0xffffff0c))
                    .hover(|s| s.bg(rgba(0xffffff18)))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| this.new_agent(window, cx)))
                    .child("New agent"),
            );

        // Active sessions: big invader cards.
        let mut field = div().flex().flex_wrap().gap(px(10.0));
        let (active, idle): (Vec<_>, Vec<_>) = list.iter().cloned().partition(|a| a.state != State::Idle);
        for (i, a) in active.iter().enumerate() {
            let linked = self.agent_tile(a).is_some();
            let color: Hsla = match a.state {
                State::Working => rgb(ACCENT).into(),
                _ => rgb(AMBER).into(),
            };
            let status = match a.state {
                State::Working => a.activity.clone(),
                _ => format!("Your turn: {}", a.activity),
            };
            let ctx = if a.context_tokens > 0 { format!("{}k context", a.context_tokens / 1000) } else { String::new() };
            let agent = a.clone();
            let agent_x = a.clone();
            let (bits, state, seed) = (invader(&a.session), a.state, hash(&a.session));
            let foot = [a.model.clone(), ctx, turn_label(a)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
            field = field.child(
                div()
                    .id(("invader", i))
                    .relative()
                    .w(px(300.0))
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(if state == State::Working { hsla(0.64, 0.6, 0.6, 0.06) } else { hsla(0.11, 0.9, 0.6, 0.05) })
                    .border_1()
                    .border_color(color.opacity(0.25))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff0c)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| this.agent_click(&agent, window, cx)))
                    .child(
                        div().absolute().top(px(8.0)).right(px(8.0)).child(
                            close_x(("agent-x", i)).on_click(cx.listener(move |this, _, _, cx| this.agent_close(&agent_x, cx))),
                        ),
                    )
                    .child(sprite_canvas(bits, state, tick, seed, color, 84.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(INK))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(SharedString::from(agent_name(a))),
                            )
                            .when(linked, |d| d.child(div().text_size(px(11.0)).text_color(rgb(ACCENT)).child("in a tile"))),
                    )
                    .child(div().text_size(px(11.5)).text_color(rgb(DIM)).child(SharedString::from(a.project.clone())))
                    .child(
                        div()
                            .h(px(34.0))
                            .text_size(px(12.5))
                            .line_height(px(17.0))
                            .text_color(if state == State::Working { rgb(INK) } else { rgb(AMBER) })
                            .overflow_hidden()
                            .child(SharedString::from(status)),
                    )
                    .when(!a.prompt.is_empty(), |d| {
                        d.child(
                            div()
                                .h(px(32.0))
                                .text_size(px(11.5))
                                .line_height(px(16.0))
                                .text_color(rgb(DIM))
                                .overflow_hidden()
                                .child(SharedString::from(format!("You asked: {}", a.prompt))),
                        )
                    })
                    .child(div().text_size(px(11.0)).text_color(rgb(FAINT)).child(foot)),
            );
        }

        // Idle sessions: a quiet row of small sleeping invaders.
        let mut sleepers = div().flex().flex_wrap().gap(px(6.0));
        for (i, a) in idle.iter().enumerate() {
            let agent = a.clone();
            let (bits, seed) = (invader(&a.session), hash(&a.session));
            sleepers = sleepers.child(
                div()
                    .id(("sleeper", i))
                    .w(px(96.0))
                    .p(px(6.0))
                    .rounded(px(9.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(2.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff0a)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| this.agent_click(&agent, window, cx)))
                    .child(sprite_canvas(bits, State::Idle, tick, seed, rgb(0x5a606c).into(), 44.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .text_size(px(11.0))
                            .text_color(rgb(FAINT))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(SharedString::from(a.project.clone())),
                    ),
            );
        }

        let mut scroll = div().id("agents-field").flex_1().overflow_y_scroll().flex().flex_col().gap(px(14.0));
        if !active.is_empty() {
            scroll = scroll.child(field);
        } else if !list.is_empty() {
            scroll = scroll.child(label("Everyone's resting. Start one with New agent."));
        }
        if !idle.is_empty() {
            scroll = scroll.child(label("Idle")).child(sleepers);
        }
        body().gap(px(2.0)).child(header).child(scroll).into_any_element()
    }

    // ---------------------------------------------------------------- viewfinder

    pub(crate) fn vf_current(&self) -> Option<media::Made> {
        let feed = self.feed.lock();
        match &self.vf.pinned {
            Some(p) => feed.1.iter().find(|m| &m.path == p).cloned().or_else(|| {
                Some(media::Made {
                    path: p.clone(),
                    name: p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                    project: String::new(),
                    agent: String::new(),
                    ts: 0.0,
                })
            }),
            None => feed.1.first().cloned(),
        }
    }

    /// Show a file in the Viewfinder (opening the tile if needed).
    pub(crate) fn show_in_viewfinder(&mut self, p: PathBuf, cx: &mut Context<Self>) {
        self.vf.pinned = Some(p);
        self.vf.scrub = None;
        let id = match self.widget_tile(Widget::Viewfinder) {
            Some(id) => id,
            None => self.add_widget(Widget::Viewfinder),
        };
        self.flash(id);
        cx.notify();
    }

    fn viewfinder_el(&self, r: Rect, cx: &mut Context<Self>) -> AnyElement {
        let accent: Hsla = rgb(ACCENT).into();
        let (w, h) = ((r.w - 12.0).max(10.0), (r.h - 12.0).max(10.0));
        let cur = self.vf_current();
        let show_strip = h > 380.0;
        let strip_h = if show_strip { 96.0 } else { 0.0 };
        let main_h = h - strip_h;

        let mut root = div().size_full().relative();
        let Some(cur) = cur else {
            return root
                .flex()
                .items_center()
                .justify_center()
                .child(label("Media your agents make shows up here."))
                .into_any_element();
        };

        let kind = media::kind_of(&cur.path);
        let thumb = self.thumbs.get(&cur.path, Size::Large);
        let open_path = cur.path.clone();
        let mut main = div()
            .id("vf-main")
            .absolute()
            .left_0()
            .top_0()
            .w(px(w))
            .h(px(main_h))
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                let x: f32 = ev.position.x.into();
                let f = ((x - r.x - 6.0) / w).clamp(0.0, 0.999);
                if this.vf.scrub != Some(f) {
                    this.vf.scrub = Some(f);
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered {
                    this.vf.scrub = None;
                    cx.notify();
                }
            }))
            .on_click(move |ev: &ClickEvent, _, _| {
                if ev.click_count() >= 2 {
                    crate::winmgr::launch(&open_path.to_string_lossy());
                }
            });
        match (&thumb, kind) {
            (Some(t), _) => {
                let (x, y, fw, fh) = fit(t.aspect, w, main_h - BAR_H);
                let y = y + BAR_H;
                let inner: AnyElement = match (&t.strip, self.vf.scrub) {
                    (Some(strip), Some(f)) if kind == MediaKind::Video => {
                        let frame = (f * STRIP_FRAMES as f32) as u32;
                        strip_frame(strip.clone(), frame, fw, fh).into_any_element()
                    }
                    _ => img(t.poster.clone()).w(px(fw)).h(px(fh)).object_fit(ObjectFit::Contain).into_any_element(),
                };
                main = main.child(div().absolute().left(px(x)).top(px(y)).child(inner));
                if kind == MediaKind::Video && self.vf.scrub.is_none() {
                    main = main.child(
                        div()
                            .absolute()
                            .left(px(x + 14.0))
                            .top(px(y + fh - 34.0))
                            .px(px(9.0))
                            .py(px(3.0))
                            .rounded(px(6.0))
                            .bg(hsla(0.0, 0.0, 0.0, 0.6))
                            .text_size(px(11.5))
                            .text_color(rgb(INK))
                            .child("Hover to scrub, double click to play"),
                    );
                }
            }
            (None, MediaKind::Image | MediaKind::Video) => {
                let text = if self.thumbs.failed(&cur.path, Size::Large) {
                    format!("No preview for {}. Double click to open it.", cur.name)
                } else {
                    "Loading\u{2026}".to_string()
                };
                main = main.flex().items_center().justify_center().child(label(text));
            }
            _ => {
                main = main.flex().items_center().justify_center().child(label(cur.name.clone()));
            }
        }
        root = root.child(main);

        if show_strip {
            let feed = self.feed.lock().1.clone();
            let n = (((w - 24.0) / 100.0) as usize).max(1);
            let mut thumbs = div().flex().gap(px(6.0));
            for (i, m) in feed.iter().take(n).enumerate() {
                let on = m.path == cur.path;
                let p = m.path.clone();
                let th = self.thumbs.get(&m.path, Size::Small);
                thumbs = thumbs.child(
                    div()
                        .id(("vf-th", i))
                        .w(px(94.0))
                        .h(px(53.0))
                        .rounded(px(7.0))
                        .overflow_hidden()
                        .bg(rgb(0x15171c))
                        .border_1()
                        .border_color(if on { accent } else { rgba(0xffffff10).into() })
                        .opacity(if on { 1.0 } else { 0.7 })
                        .hover(|s| s.opacity(1.0))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.vf.pinned = Some(p.clone());
                            cx.notify();
                        }))
                        .children(th.map(|t| img(t.poster).size_full().object_fit(ObjectFit::Cover))),
                );
            }
            let caption = if cur.project.is_empty() {
                div().flex().gap(px(6.0)).child(div().text_color(rgb(INK)).child(cur.name.clone()))
            } else {
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(div().text_color(rgb(INK)).font_weight(FontWeight::SEMIBOLD).child(cur.agent.clone()))
                    .child(div().text_color(rgb(DIM)).child(format!("in {} made", cur.project)))
                    .child(div().text_color(rgb(INK)).font_weight(FontWeight::SEMIBOLD).child(cur.name.clone()))
            };
            root = root.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(strip_h))
                    .px(px(12.0))
                    .pb(px(10.0))
                    .flex()
                    .flex_col()
                    .justify_end()
                    .gap(px(7.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(12.5))
                            .child(div().size(px(7.0)).rounded(px(4.0)).bg(accent))
                            .child(caption)
                            .child(div().flex_1())
                            .when(self.vf.pinned.is_some(), |d| {
                                d.child(
                                    div()
                                        .id("vf-latest")
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded(px(6.0))
                                        .bg(rgba(0xffffff10))
                                        .text_color(rgb(INK))
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.vf.pinned = None;
                                            cx.notify();
                                        }))
                                        .child("Follow latest"),
                                )
                            })
                            .when(cur.ts > 0.0, |d| d.child(div().text_color(rgb(DIM)).child(media::ago(cur.ts)))),
                    )
                    .child(thumbs),
            );
        }
        root.into_any_element()
    }

}

/// A session's cwd in the form a WSL shell can cd into.
fn linux_path(cwd: &str) -> String {
    let b = cwd.as_bytes();
    if b.len() >= 2 && b[1] == b':' {
        let drive = (b[0] as char).to_ascii_lowercase();
        format!("/mnt/{drive}{}", cwd[2..].replace('\\', "/"))
    } else {
        cwd.to_string()
    }
}

pub(crate) fn short_name(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}\u{2026}", s.chars().take(n - 1).collect::<String>())
    } else {
        s.to_string()
    }
}

/// The session's title, or its folder.
pub(crate) fn agent_name(a: &agents::Agent) -> String {
    if a.title.is_empty() { a.project.clone() } else { a.title.clone() }
}

fn turn_label(a: &agents::Agent) -> String {
    match (a.state, a.turn_secs) {
        (State::Working, Some(s)) if s < 60 => "just started".into(),
        (State::Working, Some(s)) if s < 3600 => format!("{} min on this", s / 60),
        (State::Working, Some(s)) => format!("{} h {} min on this", s / 3600, (s % 3600) / 60),
        _ => String::new(),
    }
}

/// A small ✕ that doesn't trigger the card under it.
fn close_x(id: (&'static str, usize)) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(22.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.0))
        .text_color(rgb(DIM))
        .cursor_pointer()
        .hover(|s| s.bg(hsla(0.0, 0.7, 0.55, 0.35)).text_color(rgb(INK)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child("\u{2715}")
}

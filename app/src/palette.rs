//! The command bar (Alt+K): one field that finds tiles, agents, apps, spaces, layouts and every
//! command in the menus.

use crate::agents::{Agent, State};
use crate::apps::AppEntry;
use crate::glass::{self, Pane};
use crate::layout::TileId;
use crate::shell::{ACCENT, DIM, INK, Shell};
use crate::topbar::Cmd;
use crate::widgets::{AMBER, agent_name};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::time::Duration;

const ROWS: usize = 9;

#[derive(Default)]
pub struct Palette {
    pub query: String,
    pub sel: usize,
    /// Names of saved layouts, read once when the bar opens.
    layouts: Vec<String>,
}

#[derive(Clone)]
enum Go {
    Tile(TileId),
    Agent(Box<Agent>),
    App(AppEntry),
    Cmd(Cmd),
    Space(usize),
    Send(usize),
    Layout(usize),
    Backdrop(&'static str),
    Glass(&'static str),
}

struct Hit {
    score: i32,
    name: String,
    /// What it is, on the right.
    kind: String,
    /// An icon from the shell's cache, or a letter.
    icon: Option<String>,
    mark: &'static str,
    hot: bool,
    go: Go,
}

/// How well `q` matches `name`: letters in order, better when they start words or sit together.
/// None when some letter is missing. An empty query matches everything equally.
pub fn score(q: &str, name: &str) -> Option<i32> {
    let q: Vec<char> = q.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return Some(0);
    }
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let start = |i: usize| i == 0 || !n[i - 1].is_alphanumeric();
    // last[i]: the best score with the letters so far matched and the latest one at i.
    let mut last: Vec<Option<i32>> = vec![None; n.len()];
    for (k, c) in q.iter().enumerate() {
        let mut now = vec![None; n.len()];
        let mut before: Option<i32> = None; // the best of last[..i]
        for i in 0..n.len() {
            if n[i] == *c {
                let own = 4 + if start(i) { 32 } else { 0 };
                let joined = i.checked_sub(1).and_then(|p| last[p]).map(|s| s + 34);
                now[i] = if k == 0 { Some(own - i.min(12) as i32) } else { joined.max(before).map(|s| s + own) };
            }
            before = before.max(last[i]);
        }
        last = now;
    }
    // Shorter names win ties.
    last.into_iter().flatten().max().map(|s| s - n.len() as i32 / 6)
}

const COMMANDS: [(&str, &str, Cmd); 20] = [
    ("New terminal", "Alt+Enter", Cmd::NewTerminal),
    ("New agent", "", Cmd::NewAgent),
    ("3D overview of all windows", "Alt+O", Cmd::Overview),
    ("Fill the screen", "Alt+Z", Cmd::FillScreen),
    ("Minimize tile", "Alt+H", Cmd::Minimize),
    ("Side rail", "Alt+R", Cmd::Rail),
    ("Change shape", "Alt+S", Cmd::Shape),
    ("Close tile", "Alt+W", Cmd::CloseTile),
    ("Send app back to Windows", "Alt+B", Cmd::Release),
    ("Save layout", "Alt+L", Cmd::SaveLayout),
    ("Saved layouts", "Alt+Shift+L", Cmd::Layouts),
    ("Agents", "Alt+G", Cmd::Widget(crate::widgets::Widget::Agents)),
    ("Viewfinder", "Alt+V", Cmd::Widget(crate::widgets::Widget::Viewfinder)),
    ("Files", "Alt+M", Cmd::Widget(crate::widgets::Widget::Media)),
    ("Monitor", "Alt+P", Cmd::Widget(crate::widgets::Widget::Monitor)),
    ("Hide or keep the dock", "Alt+D", Cmd::DockAutohide),
    ("Settings", "Ctrl+,", Cmd::Settings),
    ("Keyboard shortcuts", "", Cmd::Shortcuts),
    ("Switch to the Windows desktop", "Alt+Q", Cmd::Desktop),
    ("Day panel in the dock", "", Cmd::DayWidget),
];

impl Shell {
    pub(crate) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(cx);
            return;
        }
        self.cancel_overview();
        self.close_overlays(cx);
        self.palette = Some(Palette { layouts: crate::layouts::load().into_iter().map(|l| l.name).collect(), ..Default::default() });
        window.focus(&self.root_focus);
        cx.notify();
    }

    pub(crate) fn close_palette(&mut self, cx: &mut Context<Self>) {
        if self.palette.take().is_some() {
            self.focus_dirty = true;
            self.wake_focus = true;
            cx.notify();
        }
    }

    fn palette_hits(&self, p: &Palette) -> Vec<Hit> {
        let q = p.query.trim();
        let mut out: Vec<Hit> = Vec::new();
        // `lift` decides ties and what an empty field offers first.
        let mut add = |text: &str, lift: i32, hit: Hit| {
            if let Some(s) = score(q, text) {
                out.push(Hit { score: s + lift, ..hit });
            }
        };
        let hit = |name: String, kind: String, go: Go| Hit { score: 0, name, kind, icon: None, mark: "", hot: false, go };

        for a in self.visible_agents().iter() {
            let (lift, kind) = match a.state {
                State::YourTurn => (30, "Your turn"),
                State::Working => (12, "Agent, working"),
                State::Idle => (2, "Agent, resting"),
            };
            if q.is_empty() && a.state == State::Idle {
                continue;
            }
            let name = agent_name(a);
            let text = format!("{name} {}", a.project);
            add(&text, lift, Hit { mark: "\u{2726}", hot: a.state == State::YourTurn, ..hit(name, kind.into(), Go::Agent(Box::new(a.clone()))) });
        }
        let mut ids: Vec<TileId> = self.tiles.keys().copied().collect();
        ids.sort();
        for id in ids {
            let t = &self.tiles[&id];
            let place = match (self.minimized.contains(&id), self.space_of(id)) {
                (true, _) => "In the dock".to_string(),
                (_, Some(n)) => format!("Space {}", n + 1),
                _ => "Tile".into(),
            };
            let icon = match &t.kind {
                crate::shell::Kind::Window { icon_key, .. } => Some(icon_key.clone()),
                _ => None,
            };
            let lift = if self.focus == Some(id) { 4 } else { 8 };
            add(&t.title, lift, Hit { icon, mark: "\u{25a2}", ..hit(t.title.to_string(), place, Go::Tile(id)) });
        }
        for (name, keys, c) in COMMANDS {
            add(name, 6, Hit { mark: "\u{203a}", ..hit(name.into(), keys.into(), Go::Cmd(c)) });
        }
        if !q.is_empty() {
            for n in 0..crate::spaces::SPACES {
                if n != self.space {
                    add(&format!("Go to space {}", n + 1), 4, Hit { mark: "\u{25a4}", ..hit(format!("Go to space {}", n + 1), format!("Alt+{}", n + 1), Go::Space(n)) });
                    if self.focus.is_some() {
                        let name = format!("Move tile to space {}", n + 1);
                        add(&name, 0, Hit { mark: "\u{25a4}", ..hit(name.clone(), format!("Alt+Shift+{}", n + 1), Go::Send(n)) });
                    }
                }
            }
            for (i, name) in p.layouts.iter().enumerate() {
                add(&format!("Restore layout {name}"), 1, Hit { mark: "\u{25a6}", ..hit(name.clone(), "Layout".into(), Go::Layout(i)) });
            }
            for (key, name) in glass::BACKDROPS {
                add(&format!("Backdrop {name}"), 1, Hit { mark: "\u{25d0}", ..hit(format!("Backdrop: {name}"), "Look".into(), Go::Backdrop(key)) });
            }
            for (key, name) in glass::LEVELS {
                add(&format!("Glass {name}"), 1, Hit { mark: "\u{25d0}", ..hit(format!("Glass: {name}"), "Look".into(), Go::Glass(key)) });
            }
            for a in &self.apps {
                add(&a.name, 2, Hit { icon: Some(a.path.clone()), ..hit(a.name.clone(), "Open app".into(), Go::App(a.clone())) });
            }
        }
        // Stable: equal scores keep the order above.
        out.sort_by_key(|h| -h.score);
        out.truncate(ROWS);
        out
    }

    fn palette_go(&mut self, go: Go, window: &mut Window, cx: &mut Context<Self>) {
        self.close_palette(cx);
        match go {
            Go::Tile(id) => self.reveal(id, window, cx),
            Go::Agent(a) => self.agent_click(&a, window, cx),
            Go::App(a) => self.launch_path(a.path, a.name, cx),
            Go::Cmd(c) => self.run(c, window, cx),
            Go::Space(n) => self.go_space(n, cx),
            Go::Send(n) => {
                if let Some(f) = self.focus {
                    self.send_to_space(f, n, cx);
                }
            }
            Go::Layout(i) => self.restore_layout(i, window, cx),
            Go::Backdrop(k) => self.set_backdrop(k, window, cx),
            Go::Glass(k) => self.set_glass(k, cx),
        }
    }

    /// Icons for whatever is listed, fetched once each.
    fn palette_icons(&mut self) {
        let Some(p) = &self.palette else { return };
        let want: Vec<String> = self.palette_hits(p).into_iter().filter_map(|h| h.icon).filter(|k| !k.starts_with("hwnd:")).collect();
        for k in want {
            self.request_icon(crate::desktop::IconReq::File(k));
        }
    }

    pub(crate) fn palette_type(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.palette {
            if p.query.len() < 80 {
                p.query.push_str(text);
            }
            p.sel = 0;
        }
        self.palette_icons();
        cx.notify();
    }

    /// Keys while the bar is open. Returns true when handled.
    pub(crate) fn palette_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(p) = &self.palette else { return false };
        let k = &ev.keystroke;
        let m = &k.modifiers;
        match k.key.as_str() {
            "escape" => self.close_palette(cx),
            "k" if m.alt => self.close_palette(cx),
            "up" | "down" => {
                let n = self.palette_hits(p).len().max(1);
                if let Some(p) = &mut self.palette {
                    p.sel = if k.key == "up" { (p.sel + n - 1) % n } else { (p.sel + 1) % n };
                }
            }
            "enter" => {
                let (sel, mut hits) = (p.sel, self.palette_hits(p));
                if sel < hits.len() {
                    let go = hits.swap_remove(sel).go;
                    self.palette_go(go, window, cx);
                }
            }
            "backspace" => {
                if let Some(p) = &mut self.palette {
                    if m.control {
                        p.query.clear();
                    } else {
                        p.query.pop();
                    }
                    p.sel = 0;
                }
                self.palette_icons();
            }
            _ => {
                if !(m.control || m.alt || m.platform) {
                    if let Some(ch) = k.key_char.clone().filter(|c| !c.chars().any(|c| c.is_control())) {
                        self.palette_type(&ch, cx);
                    }
                }
            }
        }
        cx.notify();
        true
    }

    pub(crate) fn palette_el(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette.as_ref()?;
        let accent: Hsla = rgb(ACCENT).into();
        let (vw, vh): (f32, f32) = (window.viewport_size().width.into(), window.viewport_size().height.into());
        let w = 640f32.min(vw - 40.0);
        let hits = self.palette_hits(p);
        let sel = p.sel.min(hits.len().saturating_sub(1));

        let field = div()
            .h(px(58.0))
            .px(px(20.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .text_size(px(18.0))
            .when(!p.query.is_empty(), |d| d.child(div().text_color(rgb(INK)).whitespace_nowrap().child(p.query.clone())))
            .child(div().w(px(2.0)).h(px(22.0)).bg(accent))
            .when(p.query.is_empty(), |d| d.child(div().pl(px(4.0)).text_color(rgb(DIM)).child("Find a tile, an agent, an app or a command")));

        let mut list = div().px(px(8.0)).py(px(8.0)).flex().flex_col().gap(px(2.0)).border_t_1().border_color(rgba(0xffffff12));
        if hits.is_empty() {
            list = list.child(div().px(px(12.0)).py(px(10.0)).text_size(px(13.0)).text_color(rgb(DIM)).child("Nothing matches. Backspace to widen the search."));
        }
        for (i, h) in hits.into_iter().enumerate() {
            let on = i == sel;
            let icon = h.icon.as_ref().and_then(|k| self.icon(k));
            let tone: Hsla = if h.hot { rgb(AMBER).into() } else if on { accent } else { rgb(DIM).into() };
            let go = h.go.clone();
            list = list.child(
                div()
                    .id(("palette", i))
                    .h(px(40.0))
                    .px(px(12.0))
                    .rounded(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .cursor_pointer()
                    .when(on, |d| d.bg(accent.opacity(0.16)).border_1().border_color(accent.opacity(0.35)))
                    .when(!on, |d| d.border_1().border_color(transparent_black()).hover(|s| s.bg(rgba(0xffffff0e))))
                    .on_click(cx.listener(move |this, _, window, cx| this.palette_go(go.clone(), window, cx)))
                    .child(div().w(px(22.0)).flex().justify_center().child(match icon {
                        Some(i) => img(ImageSource::Render(i)).size(px(20.0)).into_any_element(),
                        None => div().text_size(px(14.0)).text_color(tone).child(if h.mark.is_empty() { "\u{25cb}" } else { h.mark }).into_any_element(),
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(14.0))
                            .text_color(rgb(INK))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(h.name),
                    )
                    .child(div().flex_none().text_size(px(12.0)).text_color(if h.hot { rgb(AMBER) } else { rgb(DIM) }).child(h.kind)),
            );
        }

        let panel = div()
            .id("palette-panel")
            .absolute()
            .left(px((vw - w) / 2.0))
            .top(px((vh * 0.18).max(crate::topbar::TOP_H + 12.0)))
            .w(px(w))
            .rounded(px(18.0))
            .child(glass::pane(17.0, Pane::Menu))
            .border_1()
            .border_color(rgba(0xffffff20))
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.6),
                offset: point(px(0.0), px(24.0)),
                blur_radius: px(80.0),
                spread_radius: px(0.0),
            }])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .child(field)
            .child(list);
        Some(
            div()
                .id("palette-veil")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .bg(hsla(0.0, 0.0, 0.0, 0.38))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.close_palette(cx);
                    cx.stop_propagation();
                }))
                .child(panel)
                .with_animation("palette-in", Animation::new(Duration::from_millis(140)).with_easing(ease_out_quint()), |d, t| d.opacity(t))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::score;

    fn best<'a>(q: &str, names: &[&'a str]) -> &'a str {
        names.iter().filter_map(|n| score(q, n).map(|s| (s, *n))).max_by_key(|x| x.0).unwrap().1
    }

    #[test]
    fn letters_must_all_be_there_in_order() {
        assert!(score("vfr", "Viewfinder").is_some());
        assert!(score("rv", "Viewfinder").is_none());
        assert!(score("zz", "Viewfinder").is_none());
        assert_eq!(score("", "anything"), Some(0));
        assert_eq!(score("  ", "anything"), Some(0));
    }

    #[test]
    fn word_starts_and_runs_win() {
        assert_eq!(best("nt", &["Notepad", "New terminal", "Monitor"]), "New terminal");
        assert_eq!(best("set", &["Reset the thing", "Settings"]), "Settings");
        assert_eq!(best("space 3", &["Go to space 2", "Go to space 3"]), "Go to space 3");
        assert_eq!(best("files", &["File Explorer settings", "Files"]), "Files");
    }

    #[test]
    fn odd_text_is_safe() {
        assert!(score("é", "Café").is_some());
        assert!(score("a", "").is_none());
        assert!(score("aaa", "aa").is_none());
        assert!(score("aaa", "a a a").is_some());
    }
}

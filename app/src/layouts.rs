//! Saved layouts: the arrangement, each tile's shape and what's in it. Restoring reuses open
//! windows and widgets, starts terminals in their folders and launches missing apps. Tiles that
//! aren't part of the layout are minimized to the dock, never closed.

use crate::layout::{Dir, Node, TileId};
use crate::shell::{Kind, Shell};
use crate::widgets::Widget;
use crate::winmgr;
use gpui::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SKind {
    Term { cwd: Option<String> },
    App { exe: String, name: String },
    Widget(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Slot {
    pub kind: SKind,
    pub aspect: Option<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SNode {
    Leaf { slot: usize, w: f32 },
    Split { row: bool, w: f32, children: Vec<SNode> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedLayout {
    pub name: String,
    pub saved_at: String,
    pub tree: SNode,
    pub slots: Vec<Slot>,
    #[serde(default)]
    pub rail: Vec<Slot>,
}

fn path() -> Option<PathBuf> {
    let file = if crate::dev_flag("--test-window") { "layouts-test.json" } else { "layouts.json" };
    crate::apps::config_dir().map(|d| d.join(file))
}

pub fn load() -> Vec<SavedLayout> {
    path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn store(list: &[SavedLayout]) {
    if let Some(p) = path() {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = serde_json::to_string_pretty(list) {
            let _ = std::fs::write(p, s);
        }
    }
}

fn widget_name(w: Widget) -> &'static str {
    crate::dockmenu::widget_key(w)
}

fn widget_from(s: &str) -> Option<Widget> {
    [Widget::Agents, Widget::Viewfinder, Widget::Media, Widget::Monitor].into_iter().find(|w| widget_name(*w) == s)
}

impl Shell {
    fn slot_of(&self, id: TileId) -> Option<Slot> {
        let t = self.tiles.get(&id)?;
        let kind = match &t.kind {
            Kind::Term(tm) => SKind::Term { cwd: tm.path().cloned() },
            Kind::Window { hwnd, icon_key, .. } => {
                let exe = winmgr::exe_path(*hwnd).unwrap_or_else(|| icon_key.clone());
                if exe.starts_with("hwnd:") {
                    return None;
                }
                let name = std::path::Path::new(&exe).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                SKind::App { exe, name }
            }
            other => SKind::Widget(widget_name(Widget::of(other)?).to_string()),
        };
        Some(Slot { kind, aspect: t.aspect })
    }

    fn snap(&self, n: &Node, slots: &mut Vec<Slot>) -> Option<SNode> {
        match n {
            Node::Leaf { id, w } => {
                let s = self.slot_of(*id)?;
                slots.push(s);
                Some(SNode::Leaf { slot: slots.len() - 1, w: *w })
            }
            Node::Split { dir, w, children } => {
                let kids: Vec<SNode> = children.iter().filter_map(|c| self.snap(c, slots)).collect();
                if kids.is_empty() {
                    return None;
                }
                Some(SNode::Split { row: *dir == Dir::Row, w: *w, children: kids })
            }
        }
    }

    pub(crate) fn save_layout(&mut self, cx: &mut Context<Self>) {
        let mut slots = Vec::new();
        let Some(tree) = self.snap(&self.tree.root, &mut slots) else {
            self.show_toast("Nothing to save yet", cx);
            return;
        };
        let rail: Vec<Slot> = self.rail.iter().filter_map(|id| self.slot_of(*id)).collect();
        let mut list = load();
        let name = summary(&slots, &rail);
        let saved_at = chrono::Local::now().format("%b %-d, %-I:%M %p").to_string();
        list.insert(0, SavedLayout { name: name.clone(), saved_at, tree, slots, rail });
        list.truncate(24);
        store(&list);
        self.show_toast(format!("Saved layout: {name}"), cx);
        cx.notify();
    }

    pub(crate) fn delete_layout(&mut self, i: usize, cx: &mut Context<Self>) {
        let mut list = load();
        if i < list.len() {
            list.remove(i);
            store(&list);
        }
        cx.notify();
    }

    /// Get a tile for a slot: reuse what's open when possible, otherwise make it.
    fn tile_for(&mut self, s: &Slot, taken: &mut Vec<TileId>, window: &mut Window, cx: &mut Context<Self>) -> Option<TileId> {
        let free = |shell: &Shell, taken: &Vec<TileId>, f: &dyn Fn(&Kind) -> bool| {
            let mut ids: Vec<TileId> = shell.tiles.iter().filter(|(id, t)| !taken.contains(id) && f(&t.kind)).map(|(id, _)| *id).collect();
            ids.sort();
            ids.first().copied()
        };
        let id = match &s.kind {
            SKind::Widget(k) => {
                let w = widget_from(k)?;
                match free(self, taken, &|kd| Widget::of(kd) == Some(w)) {
                    Some(id) => id,
                    None => {
                        let id = self.next_id;
                        self.next_id += 1;
                        self.tiles.insert(id, crate::shell::Tile { title: w.title().into(), aspect: w.aspect(), kind: w.kind() });
                        id
                    }
                }
            }
            SKind::App { exe, name } => {
                let exe_l = exe.to_lowercase();
                let matches = |kd: &Kind| match kd {
                    Kind::Window { hwnd, .. } => winmgr::exe_path(*hwnd).is_some_and(|e| e.to_lowercase() == exe_l),
                    _ => false,
                };
                if let Some(id) = free(self, taken, &matches) {
                    id
                } else if let Some(h) = self.windows.iter().map(|w| w.hwnd).find(|h| {
                    self.managed_tile(*h).is_none() && winmgr::exe_path(*h).is_some_and(|e| e.to_lowercase() == exe_l)
                }) {
                    // Open but floating: take it.
                    self.adopt(h, None, cx);
                    self.managed_tile(h)?
                } else {
                    // Not running: launch it; it tiles itself when its window shows up.
                    self.launch_path(exe.clone(), name.clone(), cx);
                    return None;
                }
            }
            SKind::Term { cwd } => {
                let want = cwd.clone();
                match free(self, taken, &|kd| matches!(kd, Kind::Term(tm) if tm.path() == want.as_ref())) {
                    Some(id) => id,
                    None => {
                        let id = self.spawn_terminal_tile(window, cx)?;
                        if let Some(dir) = cwd {
                            let cmd = format!("cd '{}' && clear\r", dir.replace('\'', "'\\''"));
                            if !dir.chars().any(|c| c.is_control()) {
                                cx.spawn(async move |this, cx| {
                                    cx.background_executor().timer(std::time::Duration::from_millis(1200)).await;
                                    this.update(cx, |s, _| s.send_to_term(id, cmd.as_bytes())).ok();
                                })
                                .detach();
                            }
                        }
                        id
                    }
                }
            }
        };
        if let Some(t) = self.tiles.get_mut(&id) {
            // A hand-edited file can't hand the layout engine a broken shape.
            t.aspect = s.aspect.filter(|a| a.is_finite() && *a > 0.05 && *a < 20.0);
        }
        self.unstow(id);
        taken.push(id);
        Some(id)
    }

    fn build(&mut self, n: &SNode, slots: &[Slot], taken: &mut Vec<TileId>, window: &mut Window, cx: &mut Context<Self>) -> Option<Node> {
        match n {
            SNode::Leaf { slot, w } => {
                let id = self.tile_for(slots.get(*slot)?, taken, window, cx)?;
                Some(Node::Leaf { id, w: sane(*w) })
            }
            SNode::Split { row, w, children } => {
                let kids: Vec<Node> = children.iter().filter_map(|c| self.build(c, slots, taken, window, cx)).collect();
                match kids.len() {
                    0 => None,
                    _ => Some(Node::Split { dir: if *row { Dir::Row } else { Dir::Col }, w: sane(*w), children: kids }),
                }
            }
        }
    }

    pub(crate) fn restore_layout(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = load().into_iter().nth(i) else { return };
        let before: Vec<TileId> = self.tiles.keys().copied().collect();
        let mut taken = Vec::new();
        let root = self.build(&l.tree, &l.slots, &mut taken, window, cx);
        let mut rail = Vec::new();
        for s in &l.rail {
            if let Some(id) = self.tile_for(s, &mut taken, window, cx) {
                rail.push(id);
            }
        }
        // Everything else waits in the dock.
        for id in before {
            // Tiles on other spaces stay there.
            if !taken.contains(&id) && !self.minimized.contains(&id) && self.space_of(id).is_none() {
                self.minimized.push(id);
            }
        }
        self.minimized.retain(|id| !taken.contains(id));
        self.tree.root = root.unwrap_or(Node::Split { dir: Dir::Row, w: 1.0, children: vec![] });
        if !matches!(self.tree.root, Node::Split { .. }) {
            let leaf = std::mem::replace(&mut self.tree.root, Node::Split { dir: Dir::Row, w: 1.0, children: vec![] });
            self.tree.root = Node::Split { dir: Dir::Row, w: 1.0, children: vec![leaf] };
        }
        self.tree.normalize();
        self.rail = rail;
        self.zoom = None;
        if taken.is_empty() {
            self.focus = None;
        }
        self.panel = None;
        self.disp.clear();
        for id in taken.clone() {
            self.force_place(id);
        }
        self.relayout();
        if let Some(f) = taken.first() {
            self.set_focus(*f, window, cx);
        }
        self.show_toast(format!("Restored {}", l.name), cx);
        cx.notify();
    }

    /// The Layouts panel body.
    pub(crate) fn layouts_body(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::shell::{ACCENT, DIM, INK};
        let list = load();
        let mut col = div().flex().flex_col().gap(px(6.0));
        col = col.child(
            div()
                .id("layout-save")
                .h(px(36.0))
                .px(px(14.0))
                .rounded(px(9.0))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(ACCENT))
                .text_color(rgb(0x0b0d12))
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(|s| s.opacity(0.9))
                .on_click(cx.listener(|this, _, _, cx| this.save_layout(cx)))
                .child("Save the current layout"),
        );
        if list.is_empty() {
            col = col.child(div().pt(px(10.0)).text_size(px(13.0)).text_color(rgb(DIM)).child("Saved layouts show up here. Click one to bring it back."));
        }
        for (i, l) in list.iter().enumerate() {
            col = col.child(
                div()
                    .id(("layout", i))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(rgba(0xffffff06))
                    .hover(|s| s.bg(rgba(0xffffff10)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.restore_layout(i, window, cx)))
                    .child(mini_map(&l.tree, &l.slots))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(div().text_size(px(13.0)).text_color(rgb(INK)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(l.name.clone()))
                            .child(div().text_size(px(11.5)).text_color(rgb(DIM)).child(format!("Saved {}", l.saved_at))),
                    )
                    .child(
                        div()
                            .id(("layout-del", i))
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(7.0))
                            .text_size(px(12.0))
                            .text_color(rgb(DIM))
                            .hover(|s| s.bg(hsla(0.0, 0.7, 0.55, 0.3)).text_color(rgb(INK)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.delete_layout(i, cx)
                            }))
                            .child("Delete"),
                    ),
            );
        }
        div().id("layouts-scroll").max_h(px(520.0)).overflow_y_scroll().child(col).into_any_element()
    }
}

fn sane(w: f32) -> f32 {
    if w.is_finite() && w > 0.0 { w.min(1000.0) } else { 1.0 }
}

/// "3 terminals, Files, chrome".
fn summary(slots: &[Slot], rail: &[Slot]) -> String {
    let mut terms = 0;
    let mut parts: Vec<String> = Vec::new();
    for s in slots.iter().chain(rail) {
        match &s.kind {
            SKind::Term { .. } => terms += 1,
            SKind::App { name, .. } => parts.push(name.clone()),
            SKind::Widget(k) => parts.push(
                crate::dockmenu::WIDGET_KEYS.iter().find(|(kk, _)| kk == k).map(|(_, n)| n.to_string()).unwrap_or_else(|| k.clone()),
            ),
        }
    }
    if terms > 0 {
        parts.insert(0, if terms == 1 { "1 terminal".into() } else { format!("{terms} terminals") });
    }
    parts.dedup();
    parts.join(", ")
}

/// A tiny drawing of the arrangement.
fn mini_map(n: &SNode, slots: &[Slot]) -> AnyElement {
    fn draw(n: &SNode, slots: &[Slot]) -> Div {
        match n {
            SNode::Leaf { slot, w } => {
                let c = match slots.get(*slot).map(|s| &s.kind) {
                    Some(SKind::Term { .. }) => rgba(0x8fa2ff88),
                    Some(SKind::App { .. }) => rgba(0xffffff40),
                    _ => rgba(0xffc46b77),
                };
                div().flex_grow().flex_basis(relative(*w / 10.0)).rounded(px(2.0)).bg(c)
            }
            SNode::Split { row, w, children } => {
                let mut d = div().flex_grow().flex_basis(relative(*w / 10.0)).flex().gap(px(2.0));
                d = if *row { d.flex_row() } else { d.flex_col() };
                for c in children {
                    d = d.child(draw(c, slots));
                }
                d
            }
        }
    }
    div().flex_none().w(px(64.0)).h(px(36.0)).flex().child(draw(n, slots)).into_any_element()
}

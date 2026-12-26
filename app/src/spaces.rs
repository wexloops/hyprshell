//! Spaces: up to nine desktops of tiles. Each keeps its own arrangement, side rail, focus and
//! filled tile. The tiles themselves live in one place (`Shell::tiles`), so agents, search and the
//! dock see everything, and going to a tile switches to its space. Minimized tiles belong to no
//! space: they wait in the dock and come back wherever you are.

use crate::layout::{Rect, TileId, Tree};
use crate::shell::{ACCENT, DIM, INK, Shell};
use crate::widgets::AMBER;
use gpui::prelude::FluentBuilder;
use gpui::*;

pub const SPACES: usize = 9;

/// A space that isn't on screen.
#[derive(Default)]
pub struct Stowed {
    pub tree: Tree,
    pub rail: Vec<TileId>,
    pub focus: Option<TileId>,
    pub zoom: Option<TileId>,
}

impl Stowed {
    pub fn holds(&self, id: TileId) -> bool {
        self.tree.contains(id) || self.rail.contains(&id)
    }
    pub fn ids(&self) -> Vec<TileId> {
        self.tree.ids().into_iter().chain(self.rail.iter().copied()).collect()
    }
}

/// The digit a key stands for. With Shift down, Windows reports the shifted character ("!" for 1
/// on a US keyboard, others elsewhere), so ask the keyboard layout which key makes it.
/// Returns the digit and whether Shift was part of it.
pub fn digit(key: &str, shift: bool) -> Option<(usize, bool)> {
    let mut chars = key.chars();
    let (c, None) = (chars.next()?, chars.next()) else { return None };
    if ('1'..='9').contains(&c) {
        return Some((c as usize - '1' as usize, shift));
    }
    if c.is_alphanumeric() || c as u32 > 0xffff {
        return None;
    }
    let vk = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::VkKeyScanW(c as u16) };
    let (code, mods) = ((vk & 0xff) as u8, (vk >> 8) & 0xff);
    (vk != -1 && mods == 1 && (b'1'..=b'9').contains(&code)).then(|| ((code - b'1') as usize, true))
}

/// Which spaces the top bar shows: everything up to the last one in use, and one free one after.
pub fn shown(current: usize, used: &[bool]) -> usize {
    let last = used.iter().rposition(|u| *u).unwrap_or(0).max(current);
    (last + 2).min(SPACES)
}

impl Shell {
    /// The space a tile is stowed in. None when it's on this one, or in the dock.
    pub(crate) fn space_of(&self, id: TileId) -> Option<usize> {
        self.stowed.iter().position(|s| s.holds(id))
    }

    fn space_used(&self) -> Vec<bool> {
        (0..SPACES).map(|i| if i == self.space { !self.tree.is_empty() || !self.rail.is_empty() } else { !self.stowed[i].ids().is_empty() }).collect()
    }

    /// Take a tile out of whatever other space holds it.
    pub(crate) fn unstow(&mut self, id: TileId) {
        for s in &mut self.stowed {
            if !s.holds(id) {
                continue;
            }
            s.tree.remove(id);
            s.rail.retain(|x| *x != id);
            if s.zoom == Some(id) {
                s.zoom = None;
            }
            if s.focus == Some(id) {
                s.focus = s.ids().first().copied();
            }
        }
    }

    /// Switch to a space. Its tiles slide in from the side it lies on.
    pub(crate) fn go_space(&mut self, n: usize, cx: &mut Context<Self>) {
        if n >= SPACES || n == self.space {
            return;
        }
        self.cancel_drags();
        self.shape_menu = None;
        self.tab_menu = None;
        self.dock_menu = None;
        let from = self.space;
        self.stowed[from] = Stowed {
            tree: std::mem::take(&mut self.tree),
            rail: std::mem::take(&mut self.rail),
            focus: self.focus.take(),
            zoom: self.zoom.take(),
        };
        let to = std::mem::take(&mut self.stowed[n]);
        self.space = n;
        (self.tree, self.rail, self.focus, self.zoom) = (to.tree, to.rail, to.focus, to.zoom);
        self.focus = self.focus.filter(|f| self.tiles.contains_key(f)).or_else(|| self.tree.ids().first().copied());
        self.relayout();
        self.disp.clear();
        let dx = if n > from { 120.0 } else { -120.0 };
        for (id, r) in self.layout.rects.clone() {
            let r = if self.zoom == Some(id) { self.bounds } else { r };
            self.disp.insert(id, Rect { x: r.x + dx, ..r });
            self.force_place(id);
        }
        self.focus_dirty = true;
        self.wake_focus = true;
        self.ov_remember(cx);
        cx.notify();
    }

    /// Send a tile to another space and stay here.
    pub(crate) fn send_to_space(&mut self, id: TileId, n: usize, cx: &mut Context<Self>) {
        if n >= SPACES || !self.tiles.contains_key(&id) {
            return;
        }
        if n == self.space {
            // Coming here from elsewhere, or out of the dock.
            if !self.tree.contains(id) && !self.rail.contains(&id) {
                self.unstow(id);
                self.minimized.retain(|x| *x != id);
                self.place_new(id);
                self.force_place(id);
                self.flash(id);
                cx.notify();
            }
            return;
        }
        if self.stowed[n].holds(id) {
            return;
        }
        // Leave this space the way a minimized tile does, then settle on the other one.
        if self.minimized.contains(&id) || self.space_of(id).is_some() {
            self.minimized.retain(|x| *x != id);
            self.unstow(id);
        } else {
            self.minimize(id, cx);
            self.minimized.retain(|x| *x != id);
        }
        let s = &mut self.stowed[n];
        s.tree.push_edge(id, false);
        s.focus = Some(id);
        s.zoom = None;
        let title: String = self.tiles[&id].title.chars().take(36).collect();
        self.show_toast(format!("Moved {title} to space {}", n + 1), cx);
        cx.notify();
    }

    /// Bring a tile to the eye wherever it is: this space, another one, or the dock.
    pub(crate) fn reveal(&mut self, id: TileId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tiles.contains_key(&id) {
            return;
        }
        if self.minimized.contains(&id) {
            self.restore(id, window, cx);
            return;
        }
        if let Some(n) = self.space_of(id) {
            self.go_space(n, cx);
        }
        if self.zoom != Some(id) {
            self.zoom = None;
        }
        self.set_focus(id, window, cx);
        self.flash(id);
    }

    /// Alt+1..9 goes to a space, Alt+Shift+1..9 sends the focused tile there.
    pub(crate) fn space_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some((n, send)) = digit(&ev.keystroke.key, ev.keystroke.modifiers.shift) else { return false };
        match (send, self.focus) {
            (true, Some(f)) => self.send_to_space(f, n, cx),
            (true, None) => {}
            (false, _) => self.go_space(n, cx),
        }
        true
    }

    /// The numbered pills in the top bar.
    pub(crate) fn spaces_el(&self, cx: &mut Context<Self>) -> AnyElement {
        let accent: Hsla = rgb(ACCENT).into();
        let used = self.space_used();
        let mut row = div().flex().items_center().gap(px(3.0)).p(px(2.0)).rounded(px(9.0)).bg(rgba(0xffffff0a));
        for n in 0..shown(self.space, &used) {
            let on = n == self.space;
            let waiting = !on && self.waiting.iter().any(|id| self.stowed[n].holds(*id));
            row = row.child(
                div()
                    .id(("space", n))
                    .relative()
                    .h(px(18.0))
                    .min_w(px(if on { 26.0 } else { 20.0 }))
                    .rounded(px(7.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .text_color(if on {
                        rgb(0x0f1115)
                    } else if used[n] {
                        rgb(INK)
                    } else {
                        rgb(DIM)
                    })
                    .when(on, |d| d.bg(accent))
                    .when(!on, |d| d.hover(|s| s.bg(rgba(0xffffff18))))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cancel_overview();
                        this.go_space(n, cx);
                    }))
                    .child(if used[n] || on { (n + 1).to_string() } else { "+".to_string() })
                    // An agent on that space is waiting for you.
                    .when(waiting, |d| d.child(div().absolute().top(px(1.0)).right(px(1.0)).size(px(5.0)).rounded(px(3.0)).bg(rgb(AMBER)))),
            );
        }
        row.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{SPACES, Stowed, digit, shown};

    #[test]
    fn digits_from_keys() {
        assert_eq!(digit("1", false), Some((0, false)));
        assert_eq!(digit("9", true), Some((8, true)));
        assert_eq!(digit("0", false), None);
        assert_eq!(digit("k", false), None);
        assert_eq!(digit("enter", false), None);
    }

    #[test]
    fn one_free_space_is_offered() {
        let mut used = [false; SPACES];
        assert_eq!(shown(0, &used), 2);
        used[0] = true;
        used[3] = true;
        assert_eq!(shown(0, &used), 5);
        used[8] = true;
        assert_eq!(shown(0, &used), SPACES);
        assert_eq!(shown(6, &[true, false, false, false, false, false, false, false, false]), 8);
    }

    #[test]
    fn a_stowed_space_knows_its_tiles() {
        let mut s = Stowed::default();
        s.tree.push_edge(4, false);
        s.tree.push_edge(7, false);
        s.rail.push(9);
        assert!(s.holds(4) && s.holds(9) && !s.holds(5));
        assert_eq!(s.ids(), vec![4, 7, 9]);
    }
}

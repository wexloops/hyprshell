//! Per-tile window controls: shape menu, side rail, minimize, fill screen, close.

use crate::layout::{Rect, TileId};
use crate::shell::{ACCENT, DIM, INK, Kind, Shell};
use gpui::prelude::FluentBuilder;
use gpui::*;

/// Width of the side rail of small live tiles.
pub const RAIL_W: f32 = 380.0;

pub const SHAPE_CHOICES: [(&str, Option<f32>); 6] = [
    ("16:9", Some(16.0 / 9.0)),
    ("4:3", Some(4.0 / 3.0)),
    ("1:1", Some(1.0)),
    ("4:5", Some(4.0 / 5.0)),
    ("9:16", Some(9.0 / 16.0)),
    ("Fit", None),
];

pub fn shape_label(a: Option<f32>) -> &'static str {
    SHAPE_CHOICES
        .iter()
        .find(|(_, s)| match (s, a) {
            (None, None) => true,
            (Some(x), Some(y)) => (x - y).abs() < 0.01,
            _ => false,
        })
        .map(|(n, _)| *n)
        .unwrap_or("Custom")
}

impl Shell {
    // ---------------------------------------------------------------- state changes

    pub(crate) fn minimize(&mut self, id: TileId, cx: &mut Context<Self>) {
        if !self.tiles.contains_key(&id) || self.minimized.contains(&id) {
            return;
        }
        let old = self.layout.rect(id);
        self.unstow(id);
        self.tree.remove(id);
        self.rail.retain(|x| *x != id);
        self.minimized.push(id);
        if self.zoom == Some(id) {
            self.zoom = None;
        }
        self.disp.remove(&id);
        self.relayout();
        if self.focus == Some(id) {
            self.focus = old.and_then(|r| self.nearest_visible(r));
            self.focus_dirty = true;
        }
        cx.notify();
    }

    pub(crate) fn restore(&mut self, id: TileId, window: &mut Window, cx: &mut Context<Self>) {
        self.minimized.retain(|x| *x != id);
        if !self.tiles.contains_key(&id) {
            // Its app or terminal ended while the menu was open.
            return;
        }
        if let Some(n) = self.space_of(id) {
            self.go_space(n, cx);
        } else if !self.tree.contains(id) && !self.rail.contains(&id) {
            self.place_new(id);
        }
        self.force_place(id);
        self.zoom = None;
        self.set_focus(id, window, cx);
        self.flash(id);
    }

    pub(crate) fn toggle_rail(&mut self, id: TileId, cx: &mut Context<Self>) {
        if !self.tiles.contains_key(&id) {
            return;
        }
        self.unstow(id);
        if self.rail.contains(&id) {
            self.rail.retain(|x| *x != id);
            self.place_new(id);
        } else {
            self.tree.remove(id);
            self.minimized.retain(|x| *x != id);
            self.rail.push(id);
            if self.zoom == Some(id) {
                self.zoom = None;
            }
        }
        self.relayout();
        self.force_place(id);
        self.flash(id);
        cx.notify();
    }

    pub(crate) fn set_shape(&mut self, id: TileId, a: Option<f32>, cx: &mut Context<Self>) {
        if let Some(t) = self.tiles.get_mut(&id) {
            t.aspect = a;
        }
        self.shape_menu = None;
        self.relayout();
        cx.notify();
    }

    fn nearest_visible(&self, r: Rect) -> Option<TileId> {
        let (cx, cy) = r.center();
        self.layout
            .rects
            .iter()
            .min_by(|a, b| {
                let da = (a.1.center().0 - cx).hypot(a.1.center().1 - cy);
                let db = (b.1.center().0 - cx).hypot(b.1.center().1 - cy);
                da.total_cmp(&db)
            })
            .map(|(id, _)| *id)
    }

    /// The rail's slots: equal shares of the rail height, stacked.
    pub(crate) fn rail_rects(&self, bounds: Rect) -> Vec<(TileId, Rect)> {
        let n = self.rail.len();
        if n == 0 {
            return vec![];
        }
        let g = 8.0;
        let x = bounds.x + bounds.w - RAIL_W;
        let h = (bounds.h - g * (n as f32 - 1.0)) / n as f32;
        self.rail
            .iter()
            .enumerate()
            .map(|(i, id)| (*id, Rect { x, y: bounds.y + i as f32 * (h + g), w: RAIL_W, h }))
            .collect()
    }

    // ---------------------------------------------------------------- controls

    pub(crate) fn tile_controls(&self, id: TileId, r: Rect, focused: bool, group: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let accent: Hsla = rgb(ACCENT).into();
        let ink: Hsla = rgb(INK).into();
        let t = &self.tiles[&id];
        let in_rail = self.rail.contains(&id);
        let zoomed = self.zoom == Some(id);
        let base_op = if focused { 0.9 } else { 0.45 };

        // gpui allows one hover style per element, so each control sets its own.
        let plain = |name: &'static str| {
            div()
                .id((name, id as usize))
                .h(px(24.0))
                .min_w(px(26.0))
                .px(px(5.0))
                .rounded(px(7.0))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(DIM))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let ctl = |name: &'static str| plain(name).hover(|s| s.bg(rgba(0xffffff14)).text_color(rgb(INK)));

        // Shape: label + menu
        let shape_open = self.shape_menu == Some(id);
        let mut shape = ctl("ctl-shape")
            .relative()
            .text_size(px(11.5))
            .when(shape_open, |d| d.bg(rgba(0xffffff14)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.shape_menu = if this.shape_menu == Some(id) { None } else { Some(id) };
                cx.notify();
            }))
            .child(shape_label(t.aspect));
        if shape_open {
            let mut menu = div()
                .id(("shape-menu", id as usize))
                .absolute()
                .top(px(28.0))
                // Open toward whichever side has room.
                .when(r.x + r.w - 290.0 > 0.0, |d| d.right_0())
                .when(r.x + r.w - 290.0 <= 0.0, |d| d.left_0())
                .w(px(150.0))
                .p(px(5.0))
                .rounded(px(10.0))
                .child(crate::glass::pane(9.0, crate::glass::Pane::Menu))
                .border_1()
                .border_color(rgba(0xffffff1c))
                .shadow(vec![BoxShadow {
                    color: hsla(0.0, 0.0, 0.0, 0.55),
                    offset: point(px(0.0), px(12.0)),
                    blur_radius: px(30.0),
                    spread_radius: px(0.0),
                }])
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            for (i, (name, a)) in SHAPE_CHOICES.into_iter().enumerate() {
                let on = shape_label(t.aspect) == name;
                // A tiny swatch drawn at the shape's proportions.
                let (sw, sh) = match a {
                    Some(a) if a >= 1.0 => (16.0, 16.0 / a),
                    Some(a) => (16.0 * a, 16.0),
                    None => (16.0, 10.0),
                };
                menu = menu.child(
                    div()
                        .id(("shape-opt", i))
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .text_size(px(12.5))
                        .text_color(rgb(INK))
                        .when(on, |d| d.bg(rgba(0xffffff12)))
                        .hover(|s| s.bg(rgba(0xffffff0e)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.set_shape(id, a, cx)))
                        .child(
                            div().w(px(18.0)).flex().justify_center().child(
                                div()
                                    .w(px(sw))
                                    .h(px(sh))
                                    .rounded(px(2.0))
                                    .border_1()
                                    .border_color(if on { accent } else { ink.opacity(0.6) })
                                    .when(a.is_none(), |d| d.border_dashed()),
                            ),
                        )
                        .child(div().flex_1().child(if name == "Fit" { "Fit the space" } else { name })),
                );
            }
            shape = shape.child(menu);
        }

        // Side rail: a little window docked on the right.
        let rail = ctl("ctl-rail")
            .when(in_rail, |d| d.bg(accent.opacity(0.18)))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_rail(id, cx)))
            .child(
                div()
                    .w(px(13.0))
                    .h(px(10.0))
                    .rounded(px(2.0))
                    .border_1()
                    .border_color(if in_rail { accent } else { ink.opacity(0.7) })
                    .flex()
                    .justify_end()
                    .child(div().w(px(4.0)).h_full().bg(if in_rail { accent } else { ink.opacity(0.7) })),
            );

        let minimize = ctl("ctl-min")
            .on_click(cx.listener(move |this, _, _, cx| this.minimize(id, cx)))
            .child(div().w(px(10.0)).h(px(1.5)).mt(px(6.0)).bg(ink.opacity(0.75)));

        let fill = ctl("ctl-fill")
            .when(zoomed, |d| d.bg(accent.opacity(0.18)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.zoom = if this.zoom == Some(id) { None } else { Some(id) };
                cx.notify();
            }))
            .child(
                div()
                    .size(px(10.0))
                    .rounded(px(2.0))
                    .border_1()
                    .border_color(if zoomed { accent } else { ink.opacity(0.75) }),
            );

        let close = plain("ctl-close")
            .text_size(px(13.0))
            .hover(|s| s.bg(hsla(0.0, 0.7, 0.55, 0.35)).text_color(rgb(INK)))
            .on_click(cx.listener(move |this, _, _, cx| this.close_tile(id, cx)))
            .child("\u{2715}");

        div()
            .flex()
            .items_center()
            .gap(px(1.0))
            .opacity(base_op)
            .group_hover(group, |s| s.opacity(1.0))
            .child(shape)
            .child(rail)
            .child(minimize)
            .child(fill)
            .child(close)
            .into_any_element()
    }

    /// Dock chips for minimized tiles.
    pub(crate) fn minimized_icon(&self, id: TileId) -> AnyElement {
        let t = &self.tiles[&id];
        match &t.kind {
            Kind::Window { icon_key, .. } => match self.icon(icon_key) {
                Some(i) => img(ImageSource::Render(i)).size(px(26.0)).into_any_element(),
                None => letter(&t.title),
            },
            Kind::Term(_) => letter(">_"),
            _ => letter(&t.title),
        }
    }
}

fn letter(s: &str) -> AnyElement {
    let txt: String = if s.starts_with('>') { s.to_string() } else { s.chars().next().unwrap_or('?').to_uppercase().collect() };
    div()
        .size(px(26.0))
        .rounded(px(8.0))
        .bg(rgba(0xffffff17))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(INK))
        .child(txt)
        .into_any_element()
}

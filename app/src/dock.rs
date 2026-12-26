//! The dock along the bottom and the app launcher that rises from it.

use crate::apps::AppEntry;
use crate::shell::{ACCENT, DIM, GUTTER, INK, Shell};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::sync::Arc;

pub const DOCK_H: f32 = 68.0;
/// Height of the strip kept free at the bottom while the dock is hidden.
pub const HANDLE_H: f32 = 12.0;
const ITEM: f32 = 46.0;
const ICON: f32 = 30.0;

#[derive(Default)]
pub struct Launcher {
    pub open: bool,
    pub query: String,
    pub sel: usize,
}

fn glyph_tile(text: &str, size: f32) -> Div {
    div()
        .size(px(ICON))
        .rounded(px(9.0))
        .bg(rgba(0xffffff17))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(INK))
        .child(text.to_string())
}

fn icon_or_letter(icon: Option<Arc<RenderImage>>, name: &str) -> AnyElement {
    match icon {
        Some(img_src) => img(ImageSource::Render(img_src)).size(px(ICON)).into_any_element(),
        None => glyph_tile(&name.chars().next().unwrap_or('?').to_uppercase().to_string(), 14.0).into_any_element(),
    }
}

fn sep() -> Div {
    div().w(px(1.0)).h(px(26.0)).mx(px(6.0)).bg(rgba(0xffffff14))
}

impl Shell {
    /// What the panel lists, in order: recents first when there's no search.
    pub(crate) fn launcher_items(&self) -> (usize, Vec<AppEntry>) {
        if !self.launcher.query.is_empty() {
            return (0, self.filtered_apps());
        }
        let recent: Vec<AppEntry> = self
            .config
            .recent_apps
            .iter()
            .filter_map(|p| self.apps.iter().find(|a| &a.path == p).cloned())
            .collect();
        let n = recent.len();
        (n, recent.into_iter().chain(self.apps.iter().cloned()).collect())
    }

    pub(crate) fn filtered_apps(&self) -> Vec<AppEntry> {
        let q = self.launcher.query.to_lowercase();
        if q.is_empty() {
            return self.apps.clone();
        }
        let mut hits: Vec<(usize, AppEntry)> = self
            .apps
            .iter()
            .filter_map(|a| {
                let n = a.name.to_lowercase();
                if n.starts_with(&q) {
                    Some((0, a.clone()))
                } else if n.split_whitespace().any(|w| w.starts_with(&q)) {
                    Some((1, a.clone()))
                } else if n.contains(&q) {
                    Some((2, a.clone()))
                } else {
                    None
                }
            })
            .collect();
        hits.sort_by_key(|(rank, a)| (*rank, a.name.to_lowercase()));
        hits.into_iter().map(|(_, a)| a).collect()
    }

    pub(crate) fn open_launcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.launcher.open = true;
        self.zoom = None;
        self.relayout();
        self.launcher.query.clear();
        self.launcher.sel = 0;
        if let Some(h) = self.hwnd {
            crate::sys::show(h);
        }
        window.focus(&self.root_focus);
        let paths: Vec<String> = self.apps.iter().map(|a| a.path.clone()).collect();
        for p in paths {
            self.request_icon(crate::desktop::IconReq::File(p));
        }
        cx.notify();
    }

    pub(crate) fn close_launcher(&mut self, cx: &mut Context<Self>) {
        if self.launcher.open {
            self.launcher.open = false;
            self.relayout();
            self.focus_dirty = true;
            cx.notify();
        }
    }

    fn launch_entry(&mut self, a: AppEntry, cx: &mut Context<Self>) {
        self.close_launcher(cx);
        self.launch_path(a.path, a.name, cx);
    }

    pub(crate) fn toggle_pin(&mut self, path: &str, name: &str, cx: &mut Context<Self>) {
        let pinned = self.config.toggle_pin(path);
        self.request_icon(crate::desktop::IconReq::File(path.to_string()));
        self.show_toast(if pinned { format!("Pinned {name}") } else { format!("Unpinned {name}") }, cx);
    }

    /// Keys while the launcher is open. Returns true when handled.
    pub(crate) fn launcher_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if !self.launcher.open {
            return false;
        }
        let k = &ev.keystroke;
        match k.key.as_str() {
            "escape" => self.close_launcher(cx),
            "backspace" => {
                self.launcher.query.pop();
                self.launcher.sel = 0;
            }
            "up" => self.launcher.sel = self.launcher.sel.saturating_sub(1),
            "down" => {
                let n = self.launcher_items().1.len();
                self.launcher.sel = (self.launcher.sel + 1).min(n.saturating_sub(1));
            }
            "enter" => {
                let list = self.launcher_items().1;
                if let Some(a) = list.get(self.launcher.sel.min(list.len().saturating_sub(1))).cloned() {
                    self.launch_entry(a, cx);
                }
            }
            _ => {
                if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
                    return true;
                }
                if let Some(ch) = k.key_char.as_ref().filter(|c| !c.chars().any(|c| c.is_control())) {
                    self.launcher.query.push_str(ch);
                    self.launcher.sel = 0;
                }
            }
        }
        cx.notify();
        true
    }

    /// Right-click on a dock item opens its menu.
    fn with_menu(d: Stateful<Div>, target: crate::dockmenu::Target, cx: &mut Context<Self>) -> Stateful<Div> {
        d.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                this.open_dock_menu(ev.position.x.into(), target.clone(), cx);
                cx.stop_propagation();
            }),
        )
    }

    fn dock_item(
        &self,
        id: impl Into<ElementId>,
        content: AnyElement,
        dot: Option<bool>,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
    ) -> Stateful<Div> {
        let accent: Hsla = rgb(ACCENT).into();
        div()
            .id(id)
            .relative()
            .size(px(ITEM))
            .rounded(px(13.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgba(0xffffff12)))
            .active(|s| s.bg(rgba(0xffffff1c)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            .child(content)
            .when_some(dot, |d, tiled| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(2.0))
                        .left(px(ITEM / 2.0 - 2.5))
                        .size(px(5.0))
                        .rounded(px(3.0))
                        .bg(if tiled { accent } else { rgb(DIM).into() }),
                )
            })
    }

    pub(crate) fn dock_el(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let mut pill = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .px(px(8.0))
            .h(px(ITEM + 10.0))
            .rounded(px(18.0))
            .child(crate::glass::pane(17.0, crate::glass::Pane::Dock))
            .border_1()
            .border_color(rgba(0xffffff18));

        // Apps
        let apps_glyph = div()
            .size(px(ICON))
            .flex()
            .flex_wrap()
            .gap(px(4.0))
            .p(px(5.0))
            .children((0..4).map(|_| div().size(px(8.0)).rounded(px(2.5)).bg(rgb(INK))));
        let apps_btn = self.dock_item("dock-apps", apps_glyph.into_any_element(), None, cx, |this, window, cx| {
            if this.launcher.open {
                this.close_launcher(cx);
            } else {
                this.open_launcher(window, cx);
            }
        });
        pill = pill.child(Self::with_menu(apps_btn, crate::dockmenu::Target::Apps, cx));

        // Pinned apps
        if !self.config.pins.is_empty() {
            pill = pill.child(sep());
        }
        for (i, path) in self.config.pins.iter().enumerate() {
            let name = self
                .apps
                .iter()
                .find(|a| &a.path == path)
                .map(|a| a.name.clone())
                .unwrap_or_else(|| {
                    std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
                });
            let content = icon_or_letter(self.icon(path), &name);
            let (p, n) = (path.clone(), name.clone());
            let running = self.pin_windows(path);
            let dot = (!running.is_empty()).then(|| running.iter().any(|h| self.managed_tile(*h).is_some()));
            let item = self.dock_item(("pin", i), content, dot, cx, move |this, window, cx| this.pin_click(p.clone(), n.clone(), window, cx));
            pill = pill.child(Self::with_menu(item, crate::dockmenu::Target::Pin { path: path.clone(), name: name.clone() }, cx));
        }

        // Open windows (tiled ones get an accent dot)
        let bare = self.test && (crate::dev_flag("--wide") || crate::showcase::on());
        let wins: &[crate::desktop::WinInfo] = if bare { &[] } else { &self.windows };
        if !wins.is_empty() {
            pill = pill.child(sep());
        }
        for (i, w) in wins.iter().enumerate() {
            let content = icon_or_letter(self.icon(&w.icon_key), &w.title);
            let tiled = self.managed_tile(w.hwnd).is_some();
            let h = w.hwnd;
            let item = self.dock_item(("win", i), content, Some(tiled), cx, move |this, window, cx| {
                match this.managed_tile(h) {
                    Some(id) => this.reveal(id, window, cx),
                    None => this.adopt(h, None, cx),
                }
            });
            let exe = (!w.icon_key.starts_with("hwnd:")).then(|| w.icon_key.clone());
            let name = exe
                .as_ref()
                .and_then(|e| self.apps.iter().find(|a| &a.path == e).map(|a| a.name.clone()))
                .or_else(|| exe.as_ref().and_then(|e| std::path::Path::new(e).file_stem().map(|s| s.to_string_lossy().to_string())))
                .unwrap_or_else(|| w.title.clone());
            pill = pill.child(Self::with_menu(item, crate::dockmenu::Target::Win { hwnd: h, exe, name }, cx));
        }

        // Minimized tiles
        if !self.minimized.is_empty() {
            pill = pill.child(sep());
            for (i, id) in self.minimized.clone().into_iter().enumerate() {
                let content = self.minimized_icon(id);
                let item = self.dock_item(("min", i), content, Some(false), cx, move |this, window, cx| this.restore(id, window, cx));
                pill = pill.child(Self::with_menu(item, crate::dockmenu::Target::Min(id), cx));
            }
        }

        // Widgets
        use crate::widgets::Widget;
        pill = pill.child(sep());
        if !self.dock_hidden("terminal") {
            let item = self.dock_item("w-term", glyph_tile(">_", 13.0).into_any_element(), None, cx, |this, window, cx| {
                this.new_terminal(window, cx)
            });
            pill = pill.child(Self::with_menu(item, crate::dockmenu::Target::Term, cx));
        }
        let on = |w: Widget| self.widget_tile(w).is_some().then_some(true);
        let ink: Hsla = rgb(INK).into();
        let base = || div().size(px(ICON)).rounded(px(9.0)).bg(rgba(0xffffff17)).relative();
        // Agents: three nodes, one lit
        let agents_g = base()
            .child(div().absolute().left(px(7.0)).top(px(8.0)).size(px(6.0)).rounded(px(3.0)).bg(rgb(ACCENT)))
            .child(div().absolute().left(px(17.0)).top(px(8.0)).size(px(6.0)).rounded(px(3.0)).bg(ink))
            .child(div().absolute().left(px(12.0)).top(px(17.0)).size(px(6.0)).rounded(px(3.0)).bg(ink));
        // Viewfinder: a frame with a play mark
        let vf_g = base().flex().items_center().justify_center().child(
            div()
                .w(px(18.0))
                .h(px(12.0))
                .rounded(px(3.0))
                .border_1()
                .border_color(ink)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(7.0))
                .text_color(ink)
                .child("\u{25B6}"),
        );
        // Media: a small mosaic
        let media_g = base()
            .child(div().absolute().left(px(6.0)).top(px(7.0)).w(px(8.0)).h(px(16.0)).rounded(px(2.0)).bg(ink))
            .child(div().absolute().left(px(16.0)).top(px(7.0)).w(px(8.0)).h(px(7.0)).rounded(px(2.0)).bg(ink).opacity(0.6))
            .child(div().absolute().left(px(16.0)).top(px(16.0)).w(px(8.0)).h(px(7.0)).rounded(px(2.0)).bg(ink).opacity(0.85));
        // Monitor: bars
        let mon_g = base()
            .flex()
            .items_end()
            .justify_center()
            .gap(px(3.0))
            .pb(px(8.0))
            .children([9.0, 15.0, 6.0, 12.0].map(|h| div().w(px(3.0)).h(px(h)).rounded(px(1.0)).bg(ink)));
        for (id, glyph, w) in [
            ("w-agents", agents_g, Widget::Agents),
            ("w-vf", vf_g, Widget::Viewfinder),
            ("w-media", media_g, Widget::Media),
            ("w-mon", mon_g, Widget::Monitor),
        ] {
            if self.dock_hidden(crate::dockmenu::widget_key(w)) {
                continue;
            }
            let item = self.dock_item(id, glyph.into_any_element(), on(w), cx, move |this, window, cx| this.toggle_widget(w, window, cx));
            pill = pill.child(Self::with_menu(item, crate::dockmenu::Target::Widget(w), cx));
        }

        let right = div()
            .flex_1()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(12.0))
            .pr(px(20.0))
            .children({
                // The pill is centered, so this side gets half of what it leaves.
                let n = 1 + self.config.pins.len() + if self.test && (crate::dev_flag("--wide") || crate::showcase::on()) { 0 } else { self.windows.len() } + self.minimized.len() + 5;
                let pill_w = n as f32 * (ITEM + 2.0) + 4.0 * 14.0 + 16.0;
                let vw: f32 = window.viewport_size().width.into();
                let room = (vw - pill_w) / 2.0 - 140.0;
                let max = (room / 54.0).floor().max(0.0) as usize;
                self.agents_dock_el(max, cx)
            })
            .child(
                div()
                    .id("dock-hide")
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(rgb(DIM))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff12)).text_color(rgb(INK)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_dock_autohide(cx)))
                    .child(if self.config.dock_autohide { "Keep dock" } else { "Hide dock" }),
            );

        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(DOCK_H))
            .flex()
            .items_center()
            .child(
                div().flex_1().flex().items_center().pl(px(20.0)).gap(px(12.0)).child(self.sys_el(cx)).children({
                    let n = 1 + self.config.pins.len() + if self.test && (crate::dev_flag("--wide") || crate::showcase::on()) { 0 } else { self.windows.len() } + self.minimized.len() + 5;
                    let pill_w = n as f32 * (ITEM + 2.0) + 4.0 * 14.0 + 16.0;
                    let vw: f32 = window.viewport_size().width.into();
                    self.day_el((vw - pill_w) / 2.0 - 40.0 - 112.0, cx)
                }),
            )
            .child(pill)
            .child(right)
            .into_any_element()
    }

    /// While the dock is hidden: a thin strip no window can cover. Touch, click or scroll it.
    pub(crate) fn dock_handle_el(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("dock-handle")
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(HANDLE_H))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_hover(cx.listener(|this, h: &bool, _, cx| {
                if *h {
                    this.dock_revealed = true;
                    this.dock_leave = None;
                    cx.notify();
                }
            }))
            .on_scroll_wheel(cx.listener(|this, _, _, cx| {
                this.dock_revealed = true;
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.dock_revealed = true;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(div().w(px(140.0)).h(px(4.0)).rounded(px(2.0)).bg(rgba(0xffffff30)))
            .into_any_element()
    }

    /// The apps panel: a column on the left, the same width as the side rail. Type to search.
    pub(crate) fn launcher_el(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let vh: f32 = window.viewport_size().height.into();
        let (n_recent, list) = self.launcher_items();
        let sel = self.launcher.sel.min(list.len().saturating_sub(1));
        let accent: Hsla = rgb(ACCENT).into();
        let bottom = if self.dock_visible() { DOCK_H } else { HANDLE_H };
        let top = crate::topbar::TOP_H;

        let search = div()
            .h(px(46.0))
            .mx(px(10.0))
            .mt(px(10.0))
            .px(px(14.0))
            .rounded(px(11.0))
            .bg(rgba(0xffffff0a))
            .flex()
            .items_center()
            .gap(px(2.0))
            .text_size(px(14.0))
            .when(self.launcher.query.is_empty(), |d| d.child(div().text_color(rgb(DIM)).child("Type to find an app")))
            .when(!self.launcher.query.is_empty(), |d| {
                d.child(div().text_color(rgb(INK)).child(self.launcher.query.clone())).child(div().w(px(2.0)).h(px(17.0)).bg(accent))
            });

        let head = |t: &'static str| div().px(px(12.0)).pt(px(10.0)).pb(px(4.0)).text_size(px(11.5)).text_color(rgb(DIM)).child(t);
        let mut rows = div().id("launcher-list").flex_1().overflow_y_scroll().px(px(6.0)).pb(px(8.0)).flex().flex_col().gap(px(1.0));
        if list.is_empty() {
            rows = rows.child(div().p(px(14.0)).text_color(rgb(DIM)).child("No apps match. Backspace to widen the search."));
        }
        if n_recent > 0 {
            rows = rows.child(head("Recent"));
        }
        for (i, a) in list.iter().enumerate().take(400) {
            if i == n_recent && self.launcher.query.is_empty() {
                rows = rows.child(head("All apps"));
            }
            let pinned = self.config.pins.contains(&a.path);
            let a1 = a.clone();
            let (p2, n2) = (a.path.clone(), a.name.clone());
            rows = rows.child(
                div()
                    .id(("app", i))
                    .h(px(42.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .rounded(px(10.0))
                    .cursor_pointer()
                    .when(i == sel, |d| d.bg(rgba(0xffffff12)))
                    .hover(|s| s.bg(rgba(0xffffff0c)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| this.launch_entry(a1.clone(), cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            let target = crate::dockmenu::Target::Pin { path: p2.clone(), name: n2.clone() };
                            this.open_dock_menu(ev.position.x.into(), target, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(icon_or_letter(self.icon(&a.path), &a.name))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(13.5))
                            .text_color(rgb(INK))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(a.name.clone()),
                    )
                    .when(pinned, |d| d.child(div().text_size(px(11.5)).text_color(rgb(DIM)).child("In dock"))),
            );
        }

        div()
            .id("launcher")
            .absolute()
            .left(px(GUTTER))
            .top(px(top))
            .w(px(crate::tilectl::RAIL_W))
            .h(px(vh - top - bottom))
            .rounded(px(14.0))
            .child(crate::glass::pane(13.0, crate::glass::Pane::Tile))
            .border_1()
            .border_color(rgba(0xffffff18))
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(search)
            .child(rows)
            .child(
                div()
                    .h(px(32.0))
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .border_t_1()
                    .border_color(rgba(0xffffff10))
                    .text_size(px(11.5))
                    .text_color(rgb(DIM))
                    .child("Enter opens it in a tile. Esc closes."),
            )
            .into_any_element()
    }
}

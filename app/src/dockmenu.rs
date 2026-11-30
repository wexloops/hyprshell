//! Right-click menus for dock items: keep in dock, remove, open, close.

use crate::layout::TileId;
use crate::shell::{DIM, INK, SURFACE_2, Shell};
use crate::widgets::Widget;
use crate::winmgr::{self, Hwnd};
use gpui::*;

/// What was right-clicked.
#[derive(Clone, Debug)]
pub enum Target {
    Apps,
    Gear,
    Pin { path: String, name: String },
    Win { hwnd: Hwnd, exe: Option<String>, name: String },
    Min(TileId),
    Term,
    Widget(Widget),
}

#[derive(Clone, Debug)]
pub struct DockMenu {
    /// Window x of the click, so the menu opens over the item.
    pub x: f32,
    pub target: Target,
}

#[derive(Clone, Debug)]
enum Act {
    OpenLauncher,
    Settings,
    WindowsSettings,
    Launch(String, String),
    Pin(String, String),
    Unpin(String, String),
    Show(Hwnd),
    CloseWin(Hwnd),
    ForceQuit(Hwnd, String),
    Restore(TileId),
    CloseTile(TileId),
    NewTerm,
    ToggleWidget(Widget),
    Hide(&'static str),
    Unhide(&'static str),
}

/// Dock widget keys, in dock order, as stored in the config's hidden list.
pub const WIDGET_KEYS: [(&str, &str); 5] =
    [("terminal", "Terminal"), ("agents", "Agents"), ("viewfinder", "Viewfinder"), ("files", "Files"), ("monitor", "Monitor")];

pub fn widget_key(w: Widget) -> &'static str {
    match w {
        Widget::Agents => "agents",
        Widget::Viewfinder => "viewfinder",
        Widget::Media => "files",
        Widget::Monitor => "monitor",
    }
}

impl Shell {
    pub(crate) fn open_dock_menu(&mut self, x: f32, target: Target, cx: &mut Context<Self>) {
        self.menu = None;
        self.shape_menu = None;
        self.dock_menu = Some(DockMenu { x, target });
        cx.notify();
    }

    pub(crate) fn dock_hidden(&self, key: &str) -> bool {
        self.config.dock_hidden.iter().any(|k| k == key)
    }

    fn items(&self, t: &Target) -> Vec<(String, Act)> {
        let mut v: Vec<(String, Act)> = Vec::new();
        match t {
            Target::Apps => {
                v.push(("Open an app".into(), Act::OpenLauncher));
                for (key, name) in WIDGET_KEYS {
                    if self.dock_hidden(key) {
                        v.push((format!("Show {name} in the dock"), Act::Unhide(key)));
                    }
                }
                v.push(("Settings".into(), Act::Settings));
            }
            Target::Gear => {
                v.push(("HYPRSHELL settings".into(), Act::Settings));
                v.push(("Windows Settings".into(), Act::WindowsSettings));
            }
            Target::Pin { path, name } => {
                let running = self.pin_windows(path).first().copied();
                if running.is_some() {
                    v.push(("New window".into(), Act::Launch(path.clone(), name.clone())));
                } else {
                    v.push((format!("Open {name}"), Act::Launch(path.clone(), name.clone())));
                }
                v.push(("Remove from dock".into(), Act::Unpin(path.clone(), name.clone())));
                // Running? Offer to close it, or force it.
                if let Some(h) = running {
                    v.push(("Close window".into(), Act::CloseWin(h)));
                    v.push(("Force quit".into(), Act::ForceQuit(h, name.clone())));
                }
            }
            Target::Win { hwnd, exe, name } => {
                let tiled = self.managed_tile(*hwnd).is_some();
                v.push((if tiled { "Show it".into() } else { "Bring it into a tile".into() }, Act::Show(*hwnd)));
                if let Some(exe) = exe {
                    if self.config.pins.iter().any(|p| p == exe) {
                        v.push(("Remove from dock".into(), Act::Unpin(exe.clone(), name.clone())));
                    } else {
                        v.push(("Keep in dock".into(), Act::Pin(exe.clone(), name.clone())));
                    }
                }
                v.push(("Close window".into(), Act::CloseWin(*hwnd)));
                v.push(("Force quit".into(), Act::ForceQuit(*hwnd, name.clone())));
            }
            Target::Min(id) => {
                v.push(("Restore".into(), Act::Restore(*id)));
                v.push(("Close".into(), Act::CloseTile(*id)));
            }
            Target::Term => {
                v.push(("New terminal".into(), Act::NewTerm));
                v.push(("Remove from dock".into(), Act::Hide("terminal")));
            }
            Target::Widget(w) => {
                let open = self.widget_tile(*w).is_some();
                v.push((format!("{} {}", if open { "Close" } else { "Open" }, w.title()), Act::ToggleWidget(*w)));
                v.push(("Remove from dock".into(), Act::Hide(widget_key(*w))));
            }
        }
        v
    }

    fn dock_act(&mut self, a: Act, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_menu = None;
        match a {
            Act::OpenLauncher => self.open_launcher(window, cx),
            Act::Settings => self.run(crate::topbar::Cmd::Settings, window, cx),
            Act::WindowsSettings => {
                if !winmgr::launch_on("ms-settings:", "", self.hwnd) {
                    self.show_toast("Couldn't open Windows Settings", cx);
                }
            }
            Act::Launch(p, n) => self.launch_path(p, n, cx),
            Act::Pin(p, n) | Act::Unpin(p, n) => self.toggle_pin(&p, &n, cx),
            Act::Show(h) => match self.managed_tile(h) {
                Some(id) => {
                    self.zoom = None;
                    self.set_focus(id, window, cx);
                }
                None => self.adopt(h, None, cx),
            },
            Act::CloseWin(h) => match self.managed_tile(h) {
                Some(id) => self.close_tile(id, cx),
                None => winmgr::close(h),
            },
            Act::ForceQuit(h, name) => {
                if winmgr::force_quit(h) {
                    if let Some(id) = self.managed_tile(h) {
                        self.remove_tile(id, cx);
                    }
                    self.show_toast(format!("Force quit {name}"), cx);
                } else {
                    self.show_toast(format!("Couldn't force quit {name}"), cx);
                }
            }
            Act::Restore(id) => self.restore(id, window, cx),
            Act::CloseTile(id) => self.close_tile(id, cx),
            Act::NewTerm => self.new_terminal(window, cx),
            Act::ToggleWidget(w) => self.toggle_widget(w, window, cx),
            Act::Hide(k) => {
                if !self.dock_hidden(k) {
                    self.config.dock_hidden.push(k.to_string());
                    self.config.save();
                }
                self.show_toast("Removed from the dock. Right-click the apps button to bring it back.", cx);
            }
            Act::Unhide(k) => {
                self.config.dock_hidden.retain(|x| x != k);
                self.config.save();
            }
        }
        cx.notify();
    }

    /// The open menu, floating just above the dock.
    pub(crate) fn dock_menu_el(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.dock_menu.as_ref()?;
        let items = self.items(&m.target);
        let vw: f32 = window.viewport_size().width.into();
        let w = 230.0;
        let left = (m.x - w / 2.0).clamp(8.0, vw - w - 8.0);
        let mut list = div()
            .id("dock-menu")
            .absolute()
            .bottom(px(crate::dock::DOCK_H + 2.0))
            .left(px(left))
            .w(px(w))
            .p(px(5.0))
            .rounded(px(12.0))
            .bg(rgb(SURFACE_2))
            .border_1()
            .border_color(rgba(0xffffff14))
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.55),
                offset: point(px(0.0), px(12.0)),
                blur_radius: px(34.0),
                spread_radius: px(0.0),
            }])
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        let title = match &m.target {
            Target::Apps => "Dock".to_string(),
            Target::Gear => "Settings".to_string(),
            Target::Pin { name, .. } | Target::Win { name, .. } => name.clone(),
            Target::Min(id) => self.tiles.get(id).map(|t| t.title.to_string()).unwrap_or_default(),
            Target::Term => "Terminal".into(),
            Target::Widget(w) => w.title().to_string(),
        };
        list = list.child(
            div()
                .px(px(10.0))
                .pt(px(4.0))
                .pb(px(6.0))
                .text_size(px(11.5))
                .text_color(rgb(DIM))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(title),
        );
        for (i, (label, act)) in items.into_iter().enumerate() {
            let danger = (label.starts_with("Close") || label.starts_with("Force")) && !matches!(act, Act::ToggleWidget(_));
            list = list.child(
                div()
                    .id(("dock-menu-item", i))
                    .h(px(30.0))
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .text_size(px(13.0))
                    .text_color(if danger { hsla(0.0, 0.75, 0.68, 1.0) } else { rgb(INK).into() })
                    .hover(|s| s.bg(rgba(0xffffff12)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.dock_act(act.clone(), window, cx)))
                    .child(label),
            );
        }
        Some(list.into_any_element())
    }
}

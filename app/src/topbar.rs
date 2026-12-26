//! The top menu bar, its menus, and the Settings / Shortcuts / About panels.

use crate::agents::State;
use crate::shell::{ACCENT, DIM, INK, Shell};
use crate::widgets::Widget;
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::sync::Arc;

pub const TOP_H: f32 = 30.0;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

static ICON_PNG: &[u8] = include_bytes!("../assets/icon/hyprshell-256.png");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    App,
    Tiles,
    Widgets,
    View,
    Help,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Settings,
    Shortcuts,
    About,
    Layouts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    About,
    Settings,
    Desktop,
    Quit,
    QuitEndAll,
    NewTerminal,
    NewAgent,
    CloseTile,
    FillScreen,
    Shape,
    Widget(Widget),
    Launcher,
    DockAutohide,
    Shortcuts,
    Minimize,
    Rail,
    Release,
    DayWidget,
    SaveLayout,
    Layouts,
    Overview,
    Palette,
}

type Item = Option<(&'static str, &'static str, Cmd)>;

fn items(m: Menu, autohide: bool, day: bool) -> Vec<Item> {
    use Cmd::*;
    match m {
        Menu::App => vec![
            Some(("About HYPRSHELL", "", About)),
            Some(("Settings", "Ctrl+,", Settings)),
            None,
            Some(("Switch to the Windows desktop", "Ctrl+Alt+Esc", Desktop)),
            None,
            Some(("Quit HYPRSHELL", "Ctrl+Alt+Q", Quit)),
            Some(("Quit and end all terminals", "", QuitEndAll)),
        ],
        Menu::Tiles => vec![
            Some(("New terminal", "Alt+Enter", NewTerminal)),
            Some(("New agent", "", NewAgent)),
            Some(("Open an app", "Alt+Space", Launcher)),
            None,
            Some(("Fill the screen", "Alt+Z", FillScreen)),
            Some(("Minimize", "Alt+H", Minimize)),
            Some(("Side rail", "Alt+R", Rail)),
            Some(("Change shape", "Alt+S", Shape)),
            None,
            Some(("Save layout", "Alt+L", SaveLayout)),
            Some(("Layouts", "Alt+Shift+L", Layouts)),
            None,
            Some(("Send app back to Windows", "Alt+B", Release)),
            Some(("Close tile", "Alt+W", CloseTile)),
        ],
        Menu::Widgets => vec![
            Some(("Agents", "Alt+G", Widget(crate::widgets::Widget::Agents))),
            Some(("Viewfinder", "Alt+V", Widget(crate::widgets::Widget::Viewfinder))),
            Some(("Files", "Alt+M", Widget(crate::widgets::Widget::Media))),
            Some(("Monitor", "Alt+P", Widget(crate::widgets::Widget::Monitor))),
        ],
        Menu::View => vec![
            Some(("Command bar", "Alt+K", Palette)),
            Some(("Overview of all windows", "Ctrl+Alt+O", Overview)),
            None,
            Some((if autohide { "Keep the dock visible" } else { "Hide the dock until needed" }, "Alt+D", DockAutohide)),
            Some((if day { "Hide the day panel" } else { "Show the day panel" }, "", DayWidget)),
        ],
        Menu::Help => vec![Some(("Keyboard shortcuts", "", Shortcuts)), Some(("About HYPRSHELL", "", About))],
    }
}

const SHORTCUTS: [(&str, &str); 32] = [
    ("Alt+K", "Command bar: find a tile, agent, app or command"),
    ("Alt+1-9", "Go to a space"),
    ("Alt+Shift+1-9", "Move the tile to a space"),
    ("Ctrl+Alt+T", "New terminal, from anywhere in Windows"),
    ("Ctrl+Alt+O", "3D overview of every window and agent, from anywhere (Alt+O in the shell)"),
    ("Ctrl+Alt+Esc", "Switch between the shell and the Windows desktop"),
    ("Ctrl+Alt+Q", "Quit, handing every window and the taskbar back (terminals keep running)"),
    ("Alt+Enter", "New terminal beside the focused tile"),
    ("Alt+Space", "Open an app into a tile"),
    ("Alt+W", "Close the tile and the app in it"),
    ("Alt+B", "Send an app back to Windows, still open"),
    ("Alt+L", "Save the layout"),
    ("Alt+Shift+L", "Saved layouts"),
    ("Alt+Z", "Fill the screen with the focused tile"),
    ("Double click a top bar", "Fill the screen, and back"),
    ("Alt+S", "Change shape: 16:9, square, 9:16, stretchy"),
    ("Alt+H", "Minimize to the dock"),
    ("Alt+R", "Send to the side rail, and back"),
    ("Alt+Arrows", "Move focus"),
    ("Alt+Shift+Arrows", "Swap with the neighbor"),
    ("Drag a top bar", "Move a tile: middle swaps, edges split"),
    ("Drag any window here", "Tile it"),
    ("Alt+G / V / M / P", "Agents, Viewfinder, Files, Monitor"),
    ("Alt+D", "Hide or keep the dock"),
    ("Bottom edge", "Brings a hidden dock back"),
    ("Ctrl+C / Ctrl+V", "Copy a selection / paste in terminals"),
    ("Ctrl+Shift+T / Ctrl+Shift+W", "New tab / close tab in a terminal"),
    ("Ctrl+Tab / Ctrl+1-9", "Next tab / jump to a tab"),
    ("+ and \u{25be} in a terminal bar", "New tab: WSL, PowerShell or cmd"),
    ("Ctrl+= / Ctrl+-", "Terminal text size"),
    ("Ctrl+,", "Settings"),
    ("Esc", "Close menus and panels"),
];

fn icon_image() -> Arc<Image> {
    static ICON: std::sync::LazyLock<Arc<Image>> =
        std::sync::LazyLock::new(|| Arc::new(Image::from_bytes(ImageFormat::Png, ICON_PNG.to_vec())));
    ICON.clone()
}

fn switch(on: bool) -> Div {
    let accent: Hsla = rgb(ACCENT).into();
    div()
        .w(px(38.0))
        .h(px(22.0))
        .rounded(px(11.0))
        .p(px(3.0))
        .bg(if on { accent } else { rgb(0x2a2e37).into() })
        .flex()
        .when(on, |d| d.justify_end())
        .child(div().size(px(16.0)).rounded(px(8.0)).bg(if on { rgb(0x0f1115) } else { rgb(DIM) }))
}

impl Shell {
    pub(crate) fn overlay_open(&self) -> bool {
        self.menu.is_some() || self.panel.is_some() || self.launcher.open || self.shape_menu.is_some() || self.dock_menu.is_some() || self.palette.is_some()
    }

    /// The apps panel alone doesn't need the shell above app windows: it pushes them aside.
    pub(crate) fn only_launcher(&self) -> bool {
        self.launcher.open && self.menu.is_none() && self.panel.is_none() && self.shape_menu.is_none() && self.dock_menu.is_none() && self.palette.is_none()
    }

    /// Typing into the weather location field. Returns true when handled.
    pub(crate) fn settings_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(q) = self.place_input.as_mut() else { return false };
        let k = &ev.keystroke;
        match k.key.as_str() {
            "escape" => self.place_input = None,
            "backspace" => {
                q.pop();
            }
            "enter" => {
                let q = q.trim().to_string();
                self.place_input = None;
                if q.is_empty() {
                    self.config.weather = None;
                    self.config.save();
                } else {
                    self.show_toast(format!("Looking up {q}"), cx);
                    cx.spawn(async move |this, cx| {
                        let found = cx.background_executor().spawn(async move { crate::day::find_place(&q) }).await;
                        this.update(cx, |s, cx| {
                            match found {
                                Some(p) => {
                                    s.show_toast(format!("Weather for {}", p.name), cx);
                                    s.config.weather = Some(p);
                                    s.config.save();
                                }
                                None => s.show_toast("Couldn't find that place. Try \"City\" or \"lat, lon\".", cx),
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .detach();
                }
            }
            _ => {
                if k.modifiers.control || k.modifiers.alt {
                    return false;
                }
                if let Some(ch) = k.key_char.as_ref().filter(|c| !c.chars().any(|c| c.is_control())) {
                    if q.len() < 80 {
                        q.push_str(ch);
                    }
                }
            }
        }
        cx.notify();
        true
    }

    pub(crate) fn close_overlays(&mut self, cx: &mut Context<Self>) {
        self.place_input = None;
        let was = self.menu.is_some() || self.panel.is_some() || self.shape_menu.is_some() || self.dock_menu.is_some();
        self.dock_menu = None;
        self.shape_menu = None;
        self.menu = None;
        self.panel = None;
        self.close_launcher(cx);
        if was {
            self.focus_dirty = true;
            cx.notify();
        }
    }

    pub fn quit(&mut self) -> ! {
        self.release_all();
        std::process::exit(0);
    }

    pub(crate) fn run(&mut self, a: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        // Anything else from the menus acts on the desktop: leave the overview first.
        if a != Cmd::Overview {
            self.cancel_overview();
        }
        match a {
            Cmd::About => self.panel = Some(Panel::About),
            Cmd::Settings => self.panel = Some(Panel::Settings),
            Cmd::Shortcuts => self.panel = Some(Panel::Shortcuts),
            Cmd::Desktop => self.enter_desktop_mode(cx),
            Cmd::Quit => self.quit(),
            Cmd::QuitEndAll => {
                if let Some(c) = self.host.clone() {
                    let _ = c.kill_all();
                }
                self.quit()
            }
            Cmd::NewTerminal => self.new_terminal(window, cx),
            Cmd::NewAgent => self.new_agent(window, cx),
            Cmd::CloseTile => {
                if let Some(f) = self.focus {
                    self.close_tile(f, cx);
                }
            }
            Cmd::FillScreen => self.zoom = if self.zoom.is_some() { None } else { self.focus },
            Cmd::Shape => self.cycle_shape(cx),
            Cmd::Widget(w) => self.toggle_widget(w, window, cx),
            Cmd::Launcher => self.open_launcher(window, cx),
            Cmd::DockAutohide => self.toggle_dock_autohide(cx),
            Cmd::Minimize => {
                if let Some(f) = self.focus {
                    self.minimize(f, cx);
                }
            }
            Cmd::SaveLayout => self.save_layout(cx),
            Cmd::Layouts => self.panel = Some(Panel::Layouts),
            Cmd::Overview => self.toggle_overview(window, cx),
            Cmd::Palette => self.toggle_palette(window, cx),
            Cmd::DayWidget => {
                self.config.day_widget = !self.config.day_widget;
                self.config.save();
            }
            Cmd::Release => {
                if let Some(f) = self.focus {
                    self.release_tile(f, cx);
                }
            }
            Cmd::Rail => {
                if let Some(f) = self.focus {
                    self.toggle_rail(f, cx);
                }
            }
        }
        if self.panel.is_some() {
            window.focus(&self.root_focus);
        }
        cx.notify();
    }

    pub(crate) fn topbar_el(&self, cx: &mut Context<Self>) -> AnyElement {
        let accent: Hsla = rgb(ACCENT).into();
        let menus = [
            (Menu::App, "HYPRSHELL"),
            (Menu::Tiles, "Tiles"),
            (Menu::Widgets, "Widgets"),
            (Menu::View, "View"),
            (Menu::Help, "Help"),
        ];
        let mut left = div().flex().items_center().gap(px(2.0)).child(
            div().pl(px(4.0)).pr(px(6.0)).child(img(ImageSource::Image(icon_image())).size(px(18.0))),
        );
        for (m, name) in menus {
            let open = self.menu == Some(m);
            let mut label = div()
                .id(("menu", m as usize))
                .relative()
                .h(px(24.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .flex()
                .items_center()
                .text_size(px(12.5))
                .text_color(rgb(INK))
                .when(m == Menu::App, |d| d.font_weight(FontWeight::SEMIBOLD))
                .when(open, |d| d.bg(rgba(0xffffff14)))
                .hover(|s| s.bg(rgba(0xffffff0e)))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.menu = if this.menu == Some(m) { None } else { Some(m) };
                        this.panel = None;
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                // Moving across the bar while a menu is open switches menus, like any menu bar.
                .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                    if *h && this.menu.is_some() && this.menu != Some(m) {
                        this.menu = Some(m);
                        cx.notify();
                    }
                }))
                .child(name);
            if open {
                label = label.child(self.dropdown(m, cx));
            }
            left = left.child(label);
        }
        left = left.child(div().pl(px(8.0)).child(self.spaces_el(cx)));

        // Right side: agents working, live readout, clock
        let working = self.agents.lock().1.iter().filter(|a| a.state == crate::agents::State::Working).count();
        let s = self.stats.lock();
        let mut readout = String::new();
        if s.has_gpu {
            readout.push_str(&format!("GPU {:.0}%   ", s.gpu.now));
        }
        readout.push_str(&format!("CPU {:.0}%", s.cpu.now));
        drop(s);
        let clock = chrono::Local::now().format("%a %b %-d   %-I:%M %p").to_string();
        let right = div()
            .flex()
            .items_center()
            .gap(px(18.0))
            .pr(px(10.0))
            .when(working > 0, |d| {
                d.child(
                    div()
                        .id("agents-working")
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_widget(Widget::Agents, window, cx)))
                        .child(div().size(px(7.0)).rounded(px(4.0)).bg(accent))
                        .child(div().text_size(px(12.5)).text_color(rgb(INK)).child(if working == 1 {
                            "1 agent working".to_string()
                        } else {
                            format!("{working} agents working")
                        })),
                )
            })
            .child({
                // Always in reach: the way into the overview, and the way back out of it.
                let on = self.ov.wanted();
                div()
                    .id("overview-toggle")
                    .h(px(22.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(12.5))
                    .text_color(if on { rgb(0x0f1115) } else { rgb(INK) })
                    .bg(if on { accent } else { rgba(0xffffff0c).into() })
                    .hover(|s| s.bg(if on { accent.opacity(0.85) } else { rgba(0xffffff1a).into() }))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_overview(window, cx)))
                    .child(if on { "Back to the desktop" } else { "Overview" })
                    .when(on, |d| d.child(div().text_size(px(11.5)).child("Esc")))
            })
            .child(div().text_size(px(12.5)).text_color(rgb(DIM)).child(readout))
            .child(div().text_size(px(12.5)).text_color(rgb(INK)).child(clock));

        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(TOP_H))
            .px(px(6.0))
            .flex()
            .items_center()
            .justify_between()
            .child(left)
            .child(self.capsule_el(cx))
            .child(right)
            .into_any_element()
    }

    /// The middle of the bar: who is waiting for you, or the way into the command bar.
    fn capsule_el(&self, cx: &mut Context<Self>) -> AnyElement {
        let amber: Hsla = rgb(crate::widgets::AMBER).into();
        // The agent that has been waiting the shortest is the one you just heard about.
        let list = self.visible_agents();
        let mut waiting: Vec<_> = list.into_iter().filter(|a| a.state == State::YourTurn && a.age_secs < 30 * 60).collect();
        waiting.sort_by_key(|a| a.age_secs);
        let more = waiting.len().saturating_sub(1);
        let find = div()
            .id("palette-open")
            .h(px(22.0))
            .px(px(12.0))
            .rounded(px(11.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .bg(rgba(0xffffff0c))
            .border_1()
            .border_color(rgba(0xffffff12))
            .hover(|s| s.bg(rgba(0xffffff1a)))
            .cursor_pointer()
            .text_size(px(12.0))
            .text_color(rgb(DIM))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| this.toggle_palette(window, cx)))
            .child("Find anything")
            .child(div().text_size(px(11.0)).child("Alt+K"));
        let row = div().flex().items_center().gap(px(8.0));
        let Some(a) = waiting.into_iter().next() else { return row.child(find).into_any_element() };
        let name = crate::widgets::short_name(&crate::widgets::agent_name(&a), 34);
        row.child(
            div()
                .id("capsule")
                .h(px(22.0))
                .px(px(12.0))
                .rounded(px(11.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .bg(amber.opacity(0.14))
                .border_1()
                .border_color(amber.opacity(0.45))
                .hover(|s| s.bg(amber.opacity(0.24)))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.cancel_overview();
                    this.agent_click(&a, window, cx);
                }))
                .child(div().size(px(7.0)).rounded(px(4.0)).bg(amber))
                .child(div().text_size(px(12.0)).text_color(rgb(INK)).whitespace_nowrap().child(name))
                .child(div().text_size(px(12.0)).text_color(amber).whitespace_nowrap().child(if more == 0 { "is waiting for you".to_string() } else { format!("and {more} more waiting") })),
        )
        .child(find)
        .into_any_element()
    }

    fn dropdown(&self, m: Menu, cx: &mut Context<Self>) -> AnyElement {
        let mut list = div()
            .id(("dropdown", m as usize))
            .absolute()
            .top(px(28.0))
            .left_0()
            .w(px(320.0))
            .p(px(6.0))
            .rounded(px(12.0))
            .child(crate::glass::pane(11.0, crate::glass::Pane::Menu))
            .border_1()
            .border_color(rgba(0xffffff1c))
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.55),
                offset: point(px(0.0), px(14.0)),
                blur_radius: px(40.0),
                spread_radius: px(0.0),
            }])
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (i, it) in items(m, self.config.dock_autohide, self.config.day_widget).into_iter().enumerate() {
            match it {
                None => list = list.child(div().h(px(1.0)).mx(px(8.0)).my(px(5.0)).bg(rgba(0xffffff10))),
                Some((label, keys, action)) => {
                    list = list.child(
                        div()
                            .id(("item", i))
                            .h(px(32.0))
                            .px(px(10.0))
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .text_size(px(13.0))
                            .text_color(rgb(INK))
                            .font_weight(FontWeight::NORMAL)
                            .hover(|s| s.bg(rgba(0xffffff12)))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| this.run(action, window, cx)))
                            .child(div().flex_1().child(label))
                            .child(div().text_size(px(12.0)).text_color(rgb(DIM)).child(keys)),
                    )
                }
            }
        }
        list.into_any_element()
    }

    // ---------------------------------------------------------------- panels

    pub(crate) fn panel_el(&self, p: Panel, cx: &mut Context<Self>) -> AnyElement {
        let title = match p {
            Panel::Settings => "Settings",
            Panel::Shortcuts => "Keyboard shortcuts",
            Panel::About => "",
            Panel::Layouts => "Layouts",
        };
        let (vw, vh) = self.ov.vp;
        let wide = vw >= 1160.0;
        let body: AnyElement = match p {
            Panel::Settings => self.settings_body(cx),
            Panel::Layouts => self.layouts_body(cx),
            Panel::Shortcuts => {
                // Two columns where they fit, so the whole list shows at once.
                let columns = if wide { 2 } else { 1 };
                let mut g = div().flex().gap(px(28.0));
                for part in SHORTCUTS.chunks(SHORTCUTS.len().div_ceil(columns)) {
                    let rows = part.iter().map(|&(k, d)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.0))
                            .child(
                                div().w(px(190.0)).flex_none().flex().child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded(px(6.0))
                                        .bg(rgba(0xffffff10))
                                        .text_size(px(12.0))
                                        .text_color(rgb(INK))
                                        .child(k),
                                ),
                            )
                            .child(div().flex_1().min_w_0().text_size(px(13.0)).text_color(rgb(DIM)).child(d))
                    });
                    g = g.child(div().flex_1().min_w_0().flex().flex_col().gap(px(9.0)).children(rows));
                }
                g.into_any_element()
            }
            Panel::About => div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.0))
                .py(px(10.0))
                .child(img(ImageSource::Image(icon_image())).size(px(96.0)))
                .child(div().pt(px(6.0)).text_size(px(20.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)).child("HYPRSHELL"))
                .child(div().text_size(px(12.5)).text_color(rgb(DIM)).child(format!("Version {VERSION}")))
                .child(
                    div()
                        .max_w(px(380.0))
                        .text_center()
                        .text_size(px(13.0))
                        .text_color(rgb(DIM))
                        .child("A tiling desktop for agents, apps and media. Everything fills the screen; nothing floats."),
                )
                .into_any_element(),
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(hsla(0.0, 0.0, 0.0, 0.45))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_overlays(cx)))
            .child(
                div()
                    .id("panel")
                    .w(px(match p {
                        Panel::Shortcuts if wide => 1080.0,
                        Panel::Shortcuts => 640.0,
                        _ => 540.0,
                    }))
                    .max_w(px(vw - 32.0))
                    .max_h(px((vh - 48.0).max(200.0)))
                    .p(px(24.0))
                    .rounded(px(18.0))
                    .child(crate::glass::pane(17.0, crate::glass::Pane::Menu))
                    .border_1()
                    .border_color(rgba(0xffffff1c))
                    .shadow(vec![BoxShadow {
                        color: hsla(0.0, 0.0, 0.0, 0.6),
                        offset: point(px(0.0), px(20.0)),
                        blur_radius: px(70.0),
                        spread_radius: px(0.0),
                    }])
                    .flex()
                    .flex_col()
                    .gap(px(18.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child(div().flex_1().text_size(px(17.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)).child(title))
                            .child(
                                div()
                                    .id("panel-close")
                                    .size(px(28.0))
                                    .rounded(px(8.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(rgb(DIM))
                                    .hover(|s| s.bg(rgba(0xffffff12)).text_color(rgb(INK)))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| this.close_overlays(cx)))
                                    .child("\u{2715}"),
                            ),
                    )
                    // Taller than the window: it scrolls, with the title staying put.
                    .child(div().id(("panel-body", p as usize)).flex_1().min_h_0().overflow_y_scroll().child(body)),
            )
            .into_any_element()
    }

    fn settings_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = &self.config;
        // Read from Windows each time: Task Manager's Startup tab can change it too.
        let autostart_cmd = crate::sys::autostart_command(crate::sys::AUTOSTART_NAME);
        let autostart = autostart_cmd.is_some();
        let here = std::env::current_exe().ok().map(|e| format!("\"{}\"", e.display()).to_lowercase());
        let autostart_other = autostart && autostart_cmd.as_ref().map(|c| c.to_lowercase()) != here;
        let row = |id: &'static str, name: &'static str, note: &'static str, control: AnyElement| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(16.0))
                .py(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().text_size(px(13.5)).text_color(rgb(INK)).child(name))
                        .child(div().text_size(px(12.0)).text_color(rgb(DIM)).child(note)),
                )
                .child(control)
        };
        let toggle = |id: &'static str, on: bool, f: fn(&mut Shell, &mut Context<Shell>)| {
            div()
                .id(id)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    f(this, cx);
                    this.config.save();
                    cx.notify();
                }))
                .child(switch(on))
                .into_any_element()
        };
        let seg = |cur: &str| {
            let mut d = div().flex().p(px(3.0)).rounded(px(9.0)).bg(rgba(0xffffff0c)).gap(px(2.0));
            for (i, (key, name)) in [("wsl", "WSL"), ("pwsh", "PowerShell"), ("cmd", "cmd")].into_iter().enumerate() {
                let on = cur == key;
                d = d.child(
                    div()
                        .id(("shell-opt", i))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(7.0))
                        .text_size(px(12.5))
                        .text_color(if on { rgb(INK) } else { rgb(DIM) })
                        .when(on, |d| d.bg(rgba(0xffffff18)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.config.shell = key.to_string();
                            this.fast_exits = 0;
                            this.config.save();
                            cx.notify();
                        }))
                        .child(name),
                );
            }
            d.into_any_element()
        };
        let stepper = {
            let btn = |id: &'static str, t: &'static str, d: f32| {
                div()
                    .id(id)
                    .size(px(28.0))
                    .rounded(px(8.0))
                    .bg(rgba(0xffffff10))
                    .hover(|s| s.bg(rgba(0xffffff1c)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(INK))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.set_font_size(this.font_size + d, cx)))
                    .child(t)
            };
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(btn("font-down", "\u{2212}", -1.0))
                .child(div().w(px(36.0)).flex().justify_center().text_size(px(13.0)).text_color(rgb(INK)).child(format!("{:.0}", self.font_size)))
                .child(btn("font-up", "+", 1.0))
                .into_any_element()
        };
        // One segmented control, for any set of named choices.
        let pick = |id: &'static str, cur: &str, choices: &[(&'static str, &'static str)], f: fn(&mut Shell, &'static str, &mut Window, &mut Context<Shell>)| {
            let mut d = div().flex().p(px(3.0)).rounded(px(9.0)).bg(rgba(0xffffff0c)).gap(px(2.0));
            for (i, (key, name)) in choices.iter().copied().enumerate() {
                let on = cur == key;
                d = d.child(
                    div()
                        .id((id, i))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(7.0))
                        .text_size(px(12.0))
                        .text_color(if on { rgb(INK) } else { rgb(DIM) })
                        .when(on, |d| d.bg(rgba(0xffffff1c)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| f(this, key, window, cx)))
                        .child(name),
                );
            }
            d.into_any_element()
        };
        let backdrop = pick("backdrop", &c.backdrop, &crate::glass::BACKDROPS, |s, k, window, cx| s.set_backdrop(k, window, cx));
        let glass = pick("glass", &c.glass, &crate::glass::LEVELS, |s, k, _, cx| s.set_glass(k, cx));
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .py(px(6.0))
                    .child(div().text_size(px(13.5)).text_color(rgb(INK)).child("Backdrop"))
                    .child(div().flex().child(backdrop)),
            )
            .child(row("s-glass", "Glass", "How much of the backdrop comes through", glass))
            .child(row("s-autotile", "Tile new windows", "Apps that open on this monitor drop into the layout", toggle("t-autotile", c.auto_tile, |s, _| s.config.auto_tile = !s.config.auto_tile)))
            .child(row("s-taskbar", "Hide the Windows taskbar", "On this monitor, while the shell is active", toggle("t-taskbar", c.hide_taskbar, |s, _| {
                s.config.hide_taskbar = !s.config.hide_taskbar;
                if !s.config.hide_taskbar {
                    crate::sys::show_taskbars();
                }
            })))
            .child(row("s-dock", "Hide the dock until needed", "It comes back at the bottom edge", toggle("t-dock", c.dock_autohide, |s, _| {
                s.config.dock_autohide = !s.config.dock_autohide;
                s.dock_revealed = false;
            })))
            .child(row("s-day", "Day panel in the dock", "Weather, headlines and what's due", toggle("t-day", c.day_widget, |s, _| s.config.day_widget = !s.config.day_widget)))
            .child(row("s-place", "Weather location", "A city, or \"lat, lon\". Enter to look it up; empty hides the weather", {
                let editing = self.place_input.clone();
                let accent: Hsla = rgb(ACCENT).into();
                div()
                    .id("place-field")
                    .w(px(220.0))
                    .h(px(30.0))
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .bg(rgba(0xffffff0a))
                    .border_1()
                    .border_color(if editing.is_some() { accent } else { rgba(0xffffff10).into() })
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .text_size(px(12.5))
                    .cursor_text()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.place_input = Some(this.config.weather.as_ref().map(|p| p.name.clone()).unwrap_or_default());
                        cx.notify();
                    }))
                    .child(match &editing {
                        Some(q) => div().text_color(rgb(INK)).child(q.clone()).into_any_element(),
                        None => div()
                            .text_color(if c.weather.is_some() { rgb(INK) } else { rgb(DIM) })
                            .child(c.weather.as_ref().map(|p| p.name.clone()).unwrap_or_else(|| "Not set".into()))
                            .into_any_element(),
                    })
                    .when(editing.is_some(), |d| d.child(div().w(px(2.0)).h(px(15.0)).bg(accent)))
                    .into_any_element()
            }))
            .child(row(
                "s-autostart",
                "Start with Windows",
                if autostart_other { "On, but for a different copy of the shell. Switch off and on to use this one" } else { "Opens the shell when you sign in" },
                div()
                    .id("t-autostart")
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let exe = std::env::current_exe().ok();
                        let ok = if autostart { crate::sys::set_autostart(crate::sys::AUTOSTART_NAME, None) } else { exe.as_deref().is_some_and(|e| crate::sys::set_autostart(crate::sys::AUTOSTART_NAME, Some(e))) };
                        let msg = match (ok, autostart) {
                            (true, false) => "The shell will open when you sign in to Windows.",
                            (true, true) => "The shell no longer starts with Windows.",
                            (false, _) => "Windows refused the change to the startup list.",
                        };
                        this.show_toast_for(msg, 3000, cx);
                        cx.notify();
                    }))
                    .child(switch(autostart))
                    .into_any_element(),
            ))
            .child(row(
                "s-claude",
                "Connect to Claude",
                "Lets Claude Code and Claude Desktop drive the shell (MCP)",
                div()
                    .id("b-claude")
                    .px(px(12.0))
                    .py(px(5.0))
                    .rounded(px(8.0))
                    .bg(rgba(0xffffff10))
                    .hover(|s| s.bg(rgba(0xffffff1c)))
                    .text_size(px(12.5))
                    .text_color(rgb(INK))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_toast_for("Connecting to Claude\u{2026}", 4000, cx);
                        cx.spawn(async move |this, cx| {
                            let out = cx.background_executor().spawn(async { crate::connect::connect(false) }).await;
                            let msg = crate::connect::summary(&out, false);
                            this.update(cx, |s, cx| s.show_toast_for(msg, 6000, cx)).ok();
                        })
                        .detach();
                    }))
                    .child("Connect")
                    .into_any_element(),
            ))
            .child(row("s-shell", "New terminals run", "Takes effect for the next terminal", seg(&c.shell)))
            .child(row("s-font", "Terminal text size", "Ctrl+= and Ctrl+- also work", stepper))
            .into_any_element()
    }
}

//! Terminal tiles: tabs, where each tab's shell lives, and reattaching after a restart.
//!
//! A tab normally runs in the session host (`host.rs`), so it survives the shell window closing.
//! If the host can't be reached, the tab runs in-process as before (and says so once).

use crate::layout::TileId;
use crate::pty;
use crate::shell::{BAR_H, DIM, INK, Kind, Shell, Tile};
use gpui::prelude::FluentBuilder;
use gpui::*;
use hg_term::TerminalView;
use std::collections::HashMap;
use std::time::SystemTime;

/// Unique per tab for the life of the shell (titles and exits are routed by it).
pub(crate) type TabKey = u64;

pub(crate) enum Backend {
    /// In the session host: outlives the window.
    Session { id: u64, client: crate::host::Client },
    /// In this process: ends with the window. Used only when the host is unavailable.
    Local(#[allow(dead_code)] pty::Pty),
}

pub(crate) struct TermTab {
    pub key: TabKey,
    pub view: Entity<TerminalView>,
    pub backend: Backend,
    /// Working directory from the shell's title ("user@host: ~/path"), as a Linux path.
    pub path: Option<String>,
    pub born: SystemTime,
    pub title: SharedString,
    /// Which shell this tab runs ("wsl", "pwsh", "cmd"), for its label.
    pub shell: String,
}

pub(crate) struct Terms {
    pub tabs: Vec<TermTab>,
    pub active: usize,
}

impl Terms {
    pub fn one(t: TermTab) -> Self {
        Terms { tabs: vec![t], active: 0 }
    }
    pub fn cur(&self) -> &TermTab {
        &self.tabs[self.active.min(self.tabs.len() - 1)]
    }
    pub fn view(&self) -> &Entity<TerminalView> {
        &self.cur().view
    }
    pub fn path(&self) -> Option<&String> {
        self.cur().path.as_ref()
    }
}

/// What the "+" menu offers.
pub(crate) const SHELLS: [(&str, &str); 3] = [("wsl", "Linux (WSL)"), ("pwsh", "PowerShell"), ("cmd", "Command Prompt")];

pub(crate) fn shell_label(key: &str) -> &'static str {
    match key {
        "pwsh" => "PowerShell",
        "cmd" => "cmd",
        _ => "WSL",
    }
}

impl Shell {
    // ------------------------------------------------------------ host

    /// Connect to (or start) the session host in the background; once it's there, bring back
    /// every terminal that was running when the shell last closed.
    pub(crate) fn start_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let got = cx.background_executor().spawn(async { crate::host::Client::ensure() }).await;
            this.update_in(cx, |s, window, cx| {
                match got {
                    Ok(c) => {
                        s.host = Some(c);
                        s.reattach_now(window, cx);
                    }
                    Err(e) => {
                        s.host_failed = true;
                        s.show_toast_for(format!("Terminals will close with the shell: {e}"), 6000, cx);
                        if !s.tiles.values().any(|t| matches!(t.kind, Kind::Term(_))) {
                            s.new_terminal(window, cx);
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Bring the session host back in the background after it went away.
    fn reconnect_host(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let got = cx.background_executor().spawn(async { crate::host::Client::ensure() }).await;
            this.update(cx, |s, _| match got {
                Ok(c) => s.host = Some(c),
                Err(e) => crate::host::log(&format!("host restart failed: {e:#}")),
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn reattach_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.host.clone() else { return };
        let ours: Vec<u64> = self.session_ids();
        let list = c.list().unwrap_or_default();
        let mut back = 0;
        let mut spare_taken = false;
        for si in list {
            if ours.contains(&si.id) {
                continue;
            }
            if si.spare {
                // A pre-started terminal from last time: reuse one, end the rest.
                if !spare_taken && self.spare.is_none() && si.clients == 0 {
                    if let Some(made) = self.session_tab_tile(&c, si.id, shell_key(&si.argv), cx) {
                        self.spare = Some(made);
                        spare_taken = true;
                        continue;
                    }
                }
                let _ = c.kill(si.id);
                continue;
            }
            if let Some((id, mut tile)) = self.session_tab_tile(&c, si.id, shell_key(&si.argv), cx) {
                // Started before this window: count it as old for matching agent sessions.
                if let Kind::Term(tm) = &mut tile.kind {
                    tm.tabs[0].born = SystemTime::UNIX_EPOCH;
                }
                self.tiles.insert(id, tile);
                self.place_new(id);
                back += 1;
            }
        }
        if back > 0 {
            self.show_toast_for(format!("{back} terminal{} brought back", if back == 1 { "" } else { "s" }), 3000, cx);
            if let Some(first) = self.tree.ids().into_iter().find(|i| matches!(self.tiles.get(i).map(|t| &t.kind), Some(Kind::Term(_)))) {
                self.set_focus(first, window, cx);
            }
        } else if !self.tiles.values().any(|t| matches!(t.kind, Kind::Term(_))) && !self.test_no_first_terminal() {
            self.new_terminal(window, cx);
        }
        self.refill_spare(cx);
        cx.notify();
    }

    fn test_no_first_terminal(&self) -> bool {
        crate::dev_flag("--no-terminal")
    }

    fn session_ids(&self) -> Vec<u64> {
        let mut v = Vec::new();
        let tiles = self.tiles.values().chain(self.spare.as_ref().map(|(_, t)| t));
        for t in tiles {
            if let Kind::Term(tm) = &t.kind {
                for tab in &tm.tabs {
                    if let Backend::Session { id, .. } = tab.backend {
                        v.push(id);
                    }
                }
            }
        }
        v
    }

    // ------------------------------------------------------------ making tabs

    fn next_tab_key(&mut self) -> TabKey {
        self.next_tab += 1;
        self.next_tab
    }

    /// A new tab running `shell` (or the configured shell): in the host when it's up.
    pub(crate) fn make_tab(&mut self, shell: Option<&str>, cx: &mut Context<Self>) -> Option<TermTab> {
        let shell = shell.unwrap_or(&self.config.shell).to_string();
        let argv = pty::command_for(&shell);
        if let Some(c) = self.host.clone() {
            let env = HashMap::from([("HYPRSHELL".to_string(), "1".to_string())]);
            match c.new_session(&argv, 120, 40, true, &env) {
                Ok(sid) => match self.session_tab(&c, sid, shell.clone(), cx) {
                    Some(t) => return Some(t),
                    None => {
                        let _ = c.kill(sid);
                    }
                },
                Err(e) => {
                    // The host is gone (it idles out when the last terminal closes, or it
                    // crashed). This tab runs inside the shell; a new host starts for the next.
                    crate::host::log(&format!("new session failed: {e:#}"));
                    self.host = None;
                    self.reconnect_host(cx);
                }
            }
        }
        // No host: a terminal of our own.
        let spawned = match pty::spawn(&argv, 120, 40, &HashMap::new()) {
            Ok(s) => s,
            Err(e) => {
                self.show_toast(format!("Couldn't start {}: {e}", argv[0]), cx);
                return None;
            }
        };
        let master = spawned.pty.master.clone();
        let key = self.next_tab_key();
        let view = self.term_view(key, spawned.writer, spawned.reader, move |c, r| pty::resize(&master, c, r), None, None, cx);
        Some(TermTab { key, view, backend: Backend::Local(spawned.pty), path: None, born: SystemTime::now(), title: shell_label(&shell).into(), shell })
    }

    fn session_tab(&mut self, c: &crate::host::Client, sid: u64, shell: String, cx: &mut Context<Self>) -> Option<TermTab> {
        let att = match c.attach(sid) {
            Ok(a) => a,
            Err(e) => {
                crate::host::log(&format!("attach {sid} failed: {e:#}"));
                return None;
            }
        };
        let key = self.next_tab_key();
        let rs = att.resizer.clone();
        let replay = (!att.replay.is_empty()).then_some(att.replay);
        let view = self.term_view(key, att.input, att.reader, move |cols, rows| rs.resize(cols, rows), replay, att.size, cx);
        Some(TermTab {
            key,
            view,
            backend: Backend::Session { id: sid, client: c.clone() },
            path: None,
            born: SystemTime::now(),
            title: shell_label(&shell).into(),
            shell,
        })
    }

    fn session_tab_tile(&mut self, c: &crate::host::Client, sid: u64, shell: String, cx: &mut Context<Self>) -> Option<(TileId, Tile)> {
        let tab = self.session_tab(c, sid, shell, cx)?;
        Some(self.tile_of(tab))
    }

    pub(crate) fn tile_of(&mut self, tab: TermTab) -> (TileId, Tile) {
        let id = self.next_id;
        self.next_id += 1;
        (id, Tile { title: tab.title.clone(), aspect: None, kind: Kind::Term(Terms::one(tab)) })
    }

    fn term_view<W, R>(
        &mut self,
        key: TabKey,
        writer: W,
        reader: R,
        resize: impl Fn(usize, usize) + Send + Sync + 'static,
        replay: Option<Vec<u8>>,
        size: Option<(usize, usize)>,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView>
    where
        W: std::io::Write + Send + 'static,
        R: std::io::Read + Send + 'static,
    {
        let weak = cx.entity().downgrade();
        let fs = self.font_size;
        cx.new(|cx| {
            let w_title = weak.clone();
            let w_exit = weak.clone();
            // Saved output is laid out for the size the session had: read it back at that size.
            let mut config = crate::shell::term_config(fs);
            if let Some((cols, rows)) = size {
                config.cols = cols;
                config.rows = rows;
            }
            let mut v = TerminalView::new(writer, reader, config, cx)
                .with_resize_callback(resize)
                .with_title_callback(move |cx, title| {
                    let title: SharedString = title.to_string().into();
                    let weak = w_title.clone();
                    cx.defer(move |cx| {
                        weak.update(cx, |s, cx| s.tab_titled(key, title, cx)).ok();
                    });
                })
                .with_exit_callback(move |cx| {
                    let weak = w_exit.clone();
                    cx.defer(move |cx| {
                        weak.update(cx, |s, cx| s.tab_exited(key, cx)).ok();
                    });
                });
            // Programs copy to the system clipboard with OSC 52 (tmux, vim, remote shells).
            v = v.with_clipboard_store_callback(|cx, text| cx.write_to_clipboard(ClipboardItem::new_string(text.to_string())));
            if let Some(bytes) = replay {
                v.replay(&bytes);
                // Whatever is running redraws itself once the tile has its real size.
                v.redraw_once_sized();
            }
            v
        })
    }

    /// The tile (or the spare) holding a tab, and the tab's index.
    fn find_tab_mut(&mut self, key: TabKey) -> Option<(Option<TileId>, &mut Tile, usize)> {
        let tid = self.tiles.iter().find_map(|(id, t)| match &t.kind {
            Kind::Term(tm) => tm.tabs.iter().position(|x| x.key == key).map(|i| (*id, i)),
            _ => None,
        });
        if let Some((id, i)) = tid {
            return self.tiles.get_mut(&id).map(|t| (Some(id), t, i));
        }
        let (_, t) = self.spare.as_mut()?;
        let i = match &t.kind {
            Kind::Term(tm) => tm.tabs.iter().position(|x| x.key == key)?,
            _ => return None,
        };
        Some((None, t, i))
    }

    fn tab_titled(&mut self, key: TabKey, title: SharedString, cx: &mut Context<Self>) {
        let Some((_, tile, i)) = self.find_tab_mut(key) else { return };
        let Kind::Term(tm) = &mut tile.kind else { return };
        if let Some(p) = crate::agents::path_from_title(&title) {
            tm.tabs[i].path = Some(p);
        }
        tm.tabs[i].title = title.clone();
        if tm.active == i {
            tile.title = title;
        }
        cx.notify();
    }

    fn tab_exited(&mut self, key: TabKey, cx: &mut Context<Self>) {
        let born = self.find_tab_mut(key).and_then(|(_, t, i)| match &t.kind {
            Kind::Term(tm) => Some(tm.tabs[i].born),
            _ => None,
        });
        self.note_exit(born, cx);
        self.close_tab(key, false, cx);
    }

    /// Close one tab (ending its shell when `kill`). The last tab closes the tile.
    pub(crate) fn close_tab(&mut self, key: TabKey, kill: bool, cx: &mut Context<Self>) {
        let Some((tid, tile, i)) = self.find_tab_mut(key) else { return };
        let Kind::Term(tm) = &mut tile.kind else { return };
        if tm.tabs.len() > 1 {
            let tab = tm.tabs.remove(i);
            if kill {
                end_tab(&tab);
            }
            if tm.active >= tm.tabs.len() || tm.active > i {
                tm.active = tm.active.saturating_sub(1).min(tm.tabs.len() - 1);
            }
            tile.title = tm.cur().title.clone();
            self.focus_dirty = true;
            cx.notify();
            return;
        }
        match tid {
            Some(id) => {
                if kill {
                    end_tab(&tm.tabs[0]);
                }
                self.remove_tile(id, cx);
            }
            None => {
                if kill {
                    end_tab(&tm.tabs[0]);
                }
                self.spare = None;
                self.refill_spare(cx);
            }
        }
    }

    /// New tab in a terminal tile, next to the current one, and focus it.
    pub(crate) fn new_tab(&mut self, id: TileId, shell: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let use_spare = shell.is_none_or(|s| s == self.config.shell) && self.spare.is_some();
        let tab = if use_spare {
            let (_, t) = self.spare.take().unwrap();
            match t.kind {
                Kind::Term(mut tm) => Some(tm.tabs.remove(0)),
                _ => None,
            }
        } else {
            self.make_tab(shell, cx)
        };
        let Some(tab) = tab else { return };
        claim(&tab);
        let Some(Tile { kind: Kind::Term(tm), title, .. }) = self.tiles.get_mut(&id) else {
            end_tab(&tab);
            return;
        };
        let at = (tm.active + 1).min(tm.tabs.len());
        *title = tab.title.clone();
        tm.tabs.insert(at, tab);
        tm.active = at;
        self.tab_menu = None;
        self.set_focus(id, window, cx);
        self.refill_spare(cx);
    }

    pub(crate) fn select_tab(&mut self, id: TileId, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Tile { kind: Kind::Term(tm), title, .. }) = self.tiles.get_mut(&id) {
            if index < tm.tabs.len() {
                tm.active = index;
                *title = tm.cur().title.clone();
            }
        }
        self.set_focus(id, window, cx);
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab.
    pub(crate) fn cycle_tab(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.focus else { return false };
        let Some(Tile { kind: Kind::Term(tm), .. }) = self.tiles.get(&id) else { return false };
        let n = tm.tabs.len();
        if n < 2 {
            return false;
        }
        let i = if back { (tm.active + n - 1) % n } else { (tm.active + 1) % n };
        self.select_tab(id, i, window, cx);
        true
    }

    /// The strip of tabs in a terminal tile's bar (shown with two or more tabs) and the "+".
    pub(crate) fn tab_strip(&self, id: TileId, tm: &Terms, cx: &mut Context<Self>) -> AnyElement {
        let many = tm.tabs.len() > 1;
        let mut row = div().flex().items_center().gap(px(2.0)).flex_1().min_w_0().overflow_hidden().h(px(BAR_H));
        if many {
            for (i, tab) in tm.tabs.iter().enumerate() {
                let on = i == tm.active;
                let key = tab.key;
                row = row.child(
                    div()
                        .id(("tab", key as usize))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .h(px(24.0))
                        .pl(px(10.0))
                        .pr(px(4.0))
                        .max_w(px(220.0))
                        .min_w(px(70.0))
                        .rounded(px(7.0))
                        .when(on, |d| d.bg(rgba(0xffffff14)))
                        .hover(|d| d.bg(rgba(0xffffff1c)))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                                this.select_tab(id, i, window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                this.close_tab(key, true, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(12.0))
                                .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                .text_color(if on { rgb(INK) } else { rgb(DIM) })
                                .child(tab_label(&tab.title, &tab.shell)),
                        )
                        .child(
                            div()
                                .id(("tabx", key as usize))
                                .w(px(18.0))
                                .h(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.0))
                                .text_size(px(11.0))
                                .text_color(rgb(DIM))
                                .hover(|d| d.bg(rgba(0xffffff22)).text_color(rgb(INK)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                        this.close_tab(key, true, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("\u{2715}"),
                        ),
                );
            }
        } else {
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(INK))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(tm.cur().title.clone()),
            );
        }
        row.into_any_element()
    }

    /// "+" (new tab with the usual shell) and its little arrow (pick a shell).
    pub(crate) fn tab_add(&self, id: TileId, cx: &mut Context<Self>) -> AnyElement {
        let btn = |eid: &'static str| {
            div()
                .id((eid, id as usize))
                .h(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .text_color(rgb(DIM))
                .hover(|d| d.bg(rgba(0xffffff1c)).text_color(rgb(INK)))
                .cursor_pointer()
        };
        div()
            .flex()
            .items_center()
            .child(
                btn("tab-add")
                    .w(px(26.0))
                    .text_size(px(16.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            this.new_tab(id, None, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child("+"),
            )
            .child(
                btn("tab-pick")
                    .w(px(18.0))
                    .text_size(px(10.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            this.tab_menu = if this.tab_menu == Some(id) { None } else { Some(id) };
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child("\u{25be}"),
            )
            .into_any_element()
    }

    /// The shell picker under a tile's arrow.
    pub(crate) fn tab_menu_el(&self, id: TileId, x: f32, y: f32, cx: &mut Context<Self>) -> AnyElement {
        let mut m = div()
            .id("tab-menu")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(220.0))
            .p(px(6.0))
            .rounded(px(10.0))
            .child(crate::glass::pane(9.0, crate::glass::Pane::Menu))
            .border_1()
            .border_color(rgba(0xffffff18))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.tab_menu = None;
                cx.notify();
            }));
        let wsl_ok = crate::wsl::installed();
        for (key, label) in SHELLS {
            if key == "wsl" && !wsl_ok {
                continue;
            }
            let usual = key == self.config.shell;
            m = m.child(
                div()
                    .id(SharedString::from(format!("tm-{key}")))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .text_size(px(12.5))
                    .text_color(rgb(INK))
                    .hover(|d| d.bg(rgba(0xffffff14)))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            this.new_tab(id, Some(key), window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(label)
                    .when(usual, |d| d.child(div().text_size(px(11.0)).text_color(rgb(DIM)).child("usual"))),
            );
        }
        m.child(div().h(px(1.0)).my(px(4.0)).bg(rgba(0xffffff12)))
            .child(div().px(px(10.0)).py(px(4.0)).text_size(px(11.0)).text_color(rgb(DIM)).child("Ctrl+Shift+T new tab \u{00b7} Ctrl+Tab next"))
            .into_any_element()
    }
}

/// Short tab text: "~/proj" for "user@host: ~/proj", "PowerShell" for "C:\...\powershell.exe",
/// otherwise the title as the program set it.
pub(crate) fn tab_label(title: &str, shell: &str) -> SharedString {
    let t = title.trim();
    if let Some((who, path)) = t.split_once(": ") {
        if who.contains('@') && !who.contains(' ') {
            return path.to_string().into();
        }
    }
    let lower = t.to_ascii_lowercase();
    if lower.ends_with(".exe") || t.is_empty() {
        return if lower.contains("powershell") || lower.contains("pwsh") {
            "PowerShell".into()
        } else if lower.ends_with("cmd.exe") {
            "cmd".into()
        } else if t.is_empty() {
            shell_label(shell).into()
        } else {
            t.rsplit(['\\', '/']).next().unwrap_or(t).trim_end_matches(".exe").to_string().into()
        };
    }
    t.to_string().into()
}

/// Which shell an argv runs, for labels.
fn shell_key(argv: &[String]) -> String {
    let a = argv.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
    if a.contains("pwsh") || a.contains("powershell") {
        "pwsh".into()
    } else if a.contains("cmd") {
        "cmd".into()
    } else {
        "wsl".into()
    }
}

/// End a tab's shell (in the host, or here).
pub(crate) fn end_tab(tab: &TermTab) {
    if let Backend::Session { id, client } = &tab.backend {
        let (id, client) = (*id, client.clone());
        std::thread::spawn(move || {
            let _ = client.kill(id);
        });
    }
    // Local: dropping the Pty kills it.
}

/// A spare becomes a real tab: the host stops treating it as disposable.
pub(crate) fn claim(tab: &TermTab) {
    if let Backend::Session { id, client } = &tab.backend {
        let (id, client) = (*id, client.clone());
        std::thread::spawn(move || {
            let _ = client.claim(id);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::tab_label;

    #[test]
    fn labels() {
        assert_eq!(tab_label("dave@box: ~/work/app", "wsl").as_ref(), "~/work/app");
        assert_eq!(tab_label(r"C:\windows\System32\WindowsPowerShell\v1.0\powershell.exe", "pwsh").as_ref(), "PowerShell");
        assert_eq!(tab_label(r"C:\windows\system32\cmd.exe", "cmd").as_ref(), "cmd");
        assert_eq!(tab_label("", "wsl").as_ref(), "WSL");
        assert_eq!(tab_label("\u{2733} Fix the build", "wsl").as_ref(), "\u{2733} Fix the build");
        assert_eq!(tab_label(r"C:\Tools\nu.exe", "cmd").as_ref(), "nu");
    }
}

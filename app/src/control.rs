//! Local control channel: the running shell takes commands from `hyprshell ctl` and the MCP
//! server. TCP on 127.0.0.1 with a random token written to a per-user file, one JSON object
//! per line each way.

use crate::layout::TileId;
use crate::shell::{Kind, Shell};
use crate::widgets::Widget;
use gpui::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

pub struct Request {
    pub cmd: String,
    pub args: Value,
    pub reply: mpsc::Sender<Value>,
}

/// Test windows (and clients with HYPRSHELL_CONTROL=test) use their own file, so a test never
/// answers for the real desktop.
pub fn info_path() -> Option<PathBuf> {
    let test = crate::dev_flag("--test-window") || std::env::var("HYPRSHELL_CONTROL").is_ok_and(|v| v == "test");
    crate::apps::data_dir().map(|d| d.join(if test { "control-test.json" } else { "control.json" }))
}

/// 256 bits from the OS random source.
pub(crate) fn token() -> Option<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).ok()?;
    Some(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Compare without leaking how much matched.
pub(crate) fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Start listening. Requests arrive on the returned channel, to be answered on the UI thread.
pub fn start() -> Option<mpsc::Receiver<Request>> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    let tok = token()?;
    let path = info_path()?;
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    crate::sys::write_private(&path, &json!({ "port": port, "token": tok, "pid": std::process::id() }).to_string()).ok()?;
    let (tx, rx) = mpsc::channel::<Request>();
    std::thread::Builder::new()
        .name("hg-control".into())
        .spawn(move || {
            for conn in listener.incoming().flatten() {
                let tx = tx.clone();
                let tok = tok.clone();
                std::thread::spawn(move || serve(conn, tx, &tok));
            }
        })
        .ok()?;
    Some(rx)
}

fn serve(conn: TcpStream, tx: mpsc::Sender<Request>, tok: &str) {
    let _ = conn.set_read_timeout(Some(Duration::from_secs(300)));
    let Ok(mut out) = conn.try_clone() else { return };
    let reader = BufReader::new(conn);
    for line in reader.lines() {
        let Ok(line) = line else { break };
        if line.len() > 1 << 20 {
            break;
        }
        let resp = match serde_json::from_str::<Value>(&line) {
            Ok(v) if v.get("token").and_then(|t| t.as_str()).is_some_and(|t| same(t, tok)) => {
                let cmd = v.get("cmd").and_then(|c| c.as_str()).unwrap_or("").to_string();
                let args = v.get("args").cloned().unwrap_or(Value::Null);
                let (rtx, rrx) = mpsc::channel();
                if tx.send(Request { cmd, args, reply: rtx }).is_err() {
                    break;
                }
                rrx.recv_timeout(Duration::from_secs(15)).unwrap_or_else(|_| json!({ "ok": false, "error": "The shell didn't answer in time" }))
            }
            Ok(_) => json!({ "ok": false, "error": "Bad token" }),
            Err(e) => json!({ "ok": false, "error": format!("Bad request: {e}") }),
        };
        if writeln!(out, "{resp}").is_err() {
            break;
        }
    }
}

/// Client side: send one command to the running shell.
pub fn call(cmd: &str, args: Value) -> Result<Value, String> {
    let path = info_path().ok_or("No data folder")?;
    let info: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .ok_or("HYPRSHELL isn't running")?;
    let port = info.get("port").and_then(|p| p.as_u64()).ok_or("HYPRSHELL isn't running")? as u16;
    let tok = info.get("token").and_then(|t| t.as_str()).unwrap_or("");
    let mut s = TcpStream::connect_timeout(&(std::net::Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(2))
        .map_err(|_| "HYPRSHELL isn't running".to_string())?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
    writeln!(s, "{}", json!({ "token": tok, "cmd": cmd, "args": args })).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

fn widget_named(s: &str) -> Option<Widget> {
    match s.to_lowercase().as_str() {
        "agents" => Some(Widget::Agents),
        "viewfinder" => Some(Widget::Viewfinder),
        "files" | "media" => Some(Widget::Media),
        "monitor" => Some(Widget::Monitor),
        _ => None,
    }
}

fn shape_named(s: &str) -> Option<Option<f32>> {
    crate::tilectl::SHAPE_CHOICES
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(s) || (s.eq_ignore_ascii_case("fit") && n == &"Fit"))
        .map(|(_, a)| *a)
}

/// Spaces are numbered from 1 outside.
fn space_arg(a: &Value) -> Result<usize, String> {
    a.get("space")
        .and_then(|v| v.as_u64())
        .filter(|n| (1..=crate::spaces::SPACES as u64).contains(n))
        .map(|n| n as usize - 1)
        .ok_or("space must be 1 to 9".to_string())
}

fn quote_sh(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl Shell {
    fn kind_name(k: &Kind) -> &'static str {
        match k {
            Kind::Term(_) => "terminal",
            Kind::Window { .. } => "app",
            Kind::Agents => "agents",
            Kind::Viewfinder => "viewfinder",
            Kind::Media => "files",
            Kind::Monitor => "monitor",
            #[allow(unreachable_patterns)]
            _ => "other",
        }
    }

    fn tile_arg(&self, a: &Value) -> Result<TileId, String> {
        let id = a.get("tile_id").and_then(|v| v.as_u64()).ok_or("tile_id is required")?;
        if self.tiles.contains_key(&id) { Ok(id) } else { Err(format!("No tile {id}")) }
    }

    /// Run one control command on the UI thread.
    pub(crate) fn control_exec(&mut self, cmd: &str, a: &Value, window: &mut Window, cx: &mut Context<Self>) -> Value {
        match self.control_inner(cmd, a, window, cx) {
            Ok(v) => json!({ "ok": true, "result": v }),
            Err(e) => json!({ "ok": false, "error": e }),
        }
    }

    fn control_inner(&mut self, cmd: &str, a: &Value, window: &mut Window, cx: &mut Context<Self>) -> Result<Value, String> {
        let s = |k: &str| a.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let r = match cmd {
            "list_tiles" => {
                let mut v = Vec::new();
                let mut ids: Vec<TileId> = self.tiles.keys().copied().collect();
                ids.sort();
                for id in ids {
                    let t = &self.tiles[&id];
                    let away = self.space_of(id);
                    let place = if self.minimized.contains(&id) {
                        "minimized"
                    } else if self.rail.contains(&id) || away.is_some_and(|n| self.stowed[n].rail.contains(&id)) {
                        "side rail"
                    } else {
                        "main"
                    };
                    let mut o = json!({
                        "tile_id": id,
                        "kind": Self::kind_name(&t.kind),
                        "title": t.title.to_string(),
                        "shape": crate::tilectl::shape_label(t.aspect),
                        "where": place,
                        "focused": self.focus == Some(id),
                    });
                    if place != "minimized" {
                        o["space"] = json!(away.unwrap_or(self.space) + 1);
                    }
                    if let Kind::Term(tm) = &t.kind {
                        o["tabs"] = json!(tm.tabs.iter().map(|x| x.title.to_string()).collect::<Vec<_>>());
                        o["active_tab"] = json!(tm.active);
                    }
                    if let Some(p) = match &t.kind { Kind::Term(tm) => tm.path(), _ => None } {
                        o["cwd"] = json!(p);
                    }
                    if let Kind::Window { hwnd, .. } = &t.kind {
                        o["exe"] = json!(crate::winmgr::exe_path(*hwnd));
                    }
                    v.push(o);
                }
                json!(v)
            }
            "new_terminal" => {
                let mut lines: Vec<String> = Vec::new();
                if let Some(dir) = s("cwd") {
                    if dir.chars().any(|c| c.is_control()) {
                        return Err("cwd has control characters".into());
                    }
                    lines.push(match self.config.shell.as_str() {
                        "pwsh" => format!("Set-Location -LiteralPath '{}'", dir.replace('\'', "''")),
                        "cmd" => format!("cd /d \"{}\"", dir.replace('"', "")),
                        _ => {
                            let unix = if dir.len() >= 2 && dir.as_bytes()[1] == b':' {
                                format!("/mnt/{}{}", dir[..1].to_lowercase(), dir[2..].replace('\\', "/"))
                            } else {
                                dir
                            };
                            format!("cd {}", quote_sh(&unix))
                        }
                    });
                }
                if let Some(c) = s("command") {
                    lines.push(c);
                }
                let id = self.new_terminal_id(window, cx).ok_or("Couldn't start a terminal")?;
                if !lines.is_empty() {
                    let Kind::Term(tm) = &self.tiles[&id].kind else {
                        return Err("Expected a terminal".into());
                    };
                    let target = tm.view().downgrade();
                    let text: String = lines.iter().map(|l| format!("{l}\r")).collect();
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(1200)).await;
                        // A tab switch during startup must never redirect this command.
                        this.update(cx, |s, _| {
                            if let Some(view) = target.upgrade() {
                                s.pending_input.push((view, text.into_bytes()));
                            }
                        }).ok();
                    })
                    .detach();
                }
                json!({ "tile_id": id })
            }
            "new_tab" => {
                let id = match a.get("tile_id").and_then(|v| v.as_u64()) {
                    Some(i) => i as TileId,
                    None => self.focus.filter(|f| matches!(self.tiles.get(f).map(|t| &t.kind), Some(Kind::Term(_)))).ok_or("No terminal is focused; pass tile_id")?,
                };
                let Some(Kind::Term(tm)) = self.tiles.get(&id).map(|t| &t.kind) else {
                    return Err("That tile isn't a terminal".into());
                };
                let previous = tm.tabs.len();
                let shell = s("shell");
                if let Some(sh) = shell.as_deref() {
                    if !["wsl", "pwsh", "cmd"].contains(&sh) {
                        return Err("shell must be wsl, pwsh or cmd".into());
                    }
                }
                self.new_tab(id, shell.as_deref(), window, cx);
                let tabs = match &self.tiles[&id].kind {
                    Kind::Term(tm) => tm.tabs.len(),
                    _ => 0,
                };
                if tabs <= previous {
                    return Err("Couldn't start a terminal tab".into());
                }
                json!({ "tile_id": id, "tabs": tabs })
            }
            "list_sessions" => {
                let c = self.host.clone().ok_or("The session host isn't running; terminals are in-process")?;
                let list = c.list().map_err(|e| e.to_string())?;
                json!(list.iter().map(|x| json!({ "session": x.id, "command": x.argv.join(" "), "spare": x.spare, "attached": x.clients })).collect::<Vec<_>>())
            }
            "send_to_terminal" => {
                let id = self.tile_arg(a)?;
                if !matches!(self.tiles[&id].kind, Kind::Term(_)) {
                    return Err("That tile isn't a terminal".into());
                }
                let mut text = s("text").ok_or("text is required")?;
                if a.get("enter").and_then(|v| v.as_bool()).unwrap_or(true) {
                    text.push('\r');
                }
                self.send_to_term(id, text.as_bytes());
                json!({ "sent": true })
            }
            "open_app" => {
                let q = s("name").ok_or("name is required")?.to_lowercase();
                let pick = self
                    .apps
                    .iter()
                    .filter(|x| x.name.to_lowercase().contains(&q))
                    .min_by_key(|x| (!x.name.to_lowercase().starts_with(&q), x.name.len()))
                    .cloned()
                    .ok_or(format!("No app matches \"{q}\""))?;
                self.launch_path(pick.path.clone(), pick.name.clone(), cx);
                json!({ "opening": pick.name })
            }
            "focus_tile" => {
                let id = self.tile_arg(a)?;
                self.reveal(id, window, cx);
                json!({ "focused": id })
            }
            "close_tile" => {
                let id = self.tile_arg(a)?;
                self.close_tile(id, cx);
                json!({ "closed": id })
            }
            "go_to_space" => {
                let n = space_arg(a)?;
                self.go_space(n, cx);
                json!({ "space": n + 1 })
            }
            "move_to_space" => {
                let id = self.tile_arg(a)?;
                let n = space_arg(a)?;
                self.send_to_space(id, n, cx);
                json!({ "tile_id": id, "space": n + 1 })
            }
            "set_look" => {
                let named = |list: &[(&'static str, &'static str)], v: &str| list.iter().map(|x| x.0).find(|k| k.eq_ignore_ascii_case(v));
                if let Some(v) = s("backdrop") {
                    let k = named(&crate::glass::BACKDROPS, &v).filter(|k| *k != "picture").ok_or("backdrop must be aurora, ember, tide, graphite or black")?;
                    self.set_backdrop(k, window, cx);
                }
                if let Some(v) = s("glass") {
                    self.set_glass(named(&crate::glass::LEVELS, &v).ok_or("glass must be clear, frosted, dense or off")?, cx);
                }
                json!({ "backdrop": self.config.backdrop, "glass": self.config.glass })
            }
            // Drives the interface for screenshots and the demo video. Test windows only.
            "ui" if self.test => {
                if let Some(v) = a.get("palette") {
                    match v.as_str() {
                        None => self.close_palette(cx),
                        Some(t) => {
                            if self.palette.is_none() {
                                self.toggle_palette(window, cx);
                            }
                            self.palette_type(t, cx);
                        }
                    }
                }
                if let Some(k) = s("key") {
                    let keystroke = Keystroke::parse(&k).map_err(|e| e.to_string())?;
                    // Keys reach the shell through the window, and this runs inside the shell.
                    window.defer(cx, move |window, cx| {
                        window.dispatch_keystroke(keystroke, cx);
                    });
                }
                match s("panel").as_deref() {
                    Some("shortcuts") => self.panel = Some(crate::topbar::Panel::Shortcuts),
                    Some("settings") => self.panel = Some(crate::topbar::Panel::Settings),
                    Some(_) => self.close_overlays(cx),
                    None => {}
                }
                if a.get("overview").is_some() {
                    self.toggle_overview(window, cx);
                }
                if let Some(v) = a.get("look").and_then(|v| v.as_array()).filter(|v| v.len() == 2) {
                    self.ov_look(v[0].as_f64().unwrap_or(0.0) as f32, v[1].as_f64().unwrap_or(0.0) as f32);
                }
                // What a click on the capsule in the top bar does.
                if a.get("waiting").is_some() {
                    if let Some(w) = self.visible_agents().into_iter().find(|x| x.state == crate::agents::State::YourTurn) {
                        self.agent_click(&w, window, cx);
                    }
                }
                json!({ "focus": self.focus, "space": self.space + 1, "zoom": self.zoom, "palette": self.palette.as_ref().map(|p| p.query.clone()) })
            }
            "minimize_tile" => {
                let id = self.tile_arg(a)?;
                self.minimize(id, cx);
                json!({ "minimized": id })
            }
            "restore_tile" => {
                let id = self.tile_arg(a)?;
                self.restore(id, window, cx);
                json!({ "restored": id })
            }
            "set_shape" => {
                let id = self.tile_arg(a)?;
                let name = s("shape").ok_or("shape is required")?;
                let shape = shape_named(&name).ok_or("shape must be one of 16:9, 4:3, 1:1, 4:5, 9:16, fit")?;
                self.set_shape(id, shape, cx);
                json!({ "tile_id": id, "shape": crate::tilectl::shape_label(shape) })
            }
            "fill_screen" => {
                self.zoom = match a.get("tile_id").and_then(|v| v.as_u64()) {
                    Some(id) if self.tiles.contains_key(&id) => Some(id),
                    Some(id) => return Err(format!("No tile {id}")),
                    None => None,
                };
                json!({ "filled": self.zoom })
            }
            "side_rail" => {
                let id = self.tile_arg(a)?;
                self.toggle_rail(id, cx);
                json!({ "in_side_rail": self.rail.contains(&id) })
            }
            "open_widget" => {
                let w = widget_named(&s("widget").ok_or("widget is required")?).ok_or("widget must be agents, viewfinder, files or monitor")?;
                let id = match self.widget_tile(w) {
                    Some(id) => id,
                    None => self.add_widget(w),
                };
                self.set_focus(id, window, cx);
                json!({ "tile_id": id })
            }
            "show_media" => {
                let p = PathBuf::from(s("path").ok_or("path is required")?);
                if !p.exists() {
                    return Err(format!("{} doesn't exist", p.display()));
                }
                self.show_in_viewfinder(p, cx);
                json!({ "showing": true })
            }
            "open_folder" => {
                let p = PathBuf::from(s("path").ok_or("path is required")?);
                if !p.is_dir() {
                    return Err(format!("{} isn't a folder", p.display()));
                }
                let id = match self.widget_tile(Widget::Media) {
                    Some(id) => id,
                    None => self.add_widget(Widget::Media),
                };
                self.files_go(crate::files::Place::Dir(p), true, cx);
                self.set_focus(id, window, cx);
                json!({ "tile_id": id })
            }
            "list_agents" => {
                let list = self.visible_agents();
                json!(list
                    .iter()
                    .map(|x| json!({
                        "session": x.session,
                        "title": crate::widgets::agent_name(x),
                        "project": x.project,
                        "cwd": x.cwd,
                        "state": format!("{:?}", x.state),
                        "doing": x.activity,
                        "last_prompt": x.prompt,
                        "model": x.model,
                        "in_tile": self.agent_tile(x),
                    }))
                    .collect::<Vec<_>>())
            }
            "list_windows" => json!(self
                .windows
                .iter()
                .map(|w| json!({ "hwnd": w.hwnd, "title": w.title, "exe": w.icon_key, "tile_id": self.managed_tile(w.hwnd) }))
                .collect::<Vec<_>>()),
            "tile_window" => {
                let h = a.get("hwnd").and_then(|v| v.as_i64()).ok_or("hwnd is required")? as crate::winmgr::Hwnd;
                if !self.windows.iter().any(|w| w.hwnd == h) {
                    return Err("No such app window (see list_windows)".into());
                }
                self.adopt(h, None, cx);
                json!({ "tile_id": self.managed_tile(h) })
            }
            "save_layout" => {
                self.save_layout(cx);
                json!({ "saved": crate::layouts::load().first().map(|l| l.name.clone()) })
            }
            "list_layouts" => json!(crate::layouts::load()
                .iter()
                .enumerate()
                .map(|(i, l)| json!({ "index": i, "name": l.name, "saved": l.saved_at }))
                .collect::<Vec<_>>()),
            "restore_layout" => {
                let list = crate::layouts::load();
                let i = match (a.get("index").and_then(|v| v.as_u64()), s("name")) {
                    (Some(i), _) => i as usize,
                    (None, Some(n)) => list
                        .iter()
                        .position(|l| l.name.to_lowercase().contains(&n.to_lowercase()))
                        .ok_or(format!("No layout matches \"{n}\""))?,
                    _ => return Err("index or name is required".into()),
                };
                if i >= list.len() {
                    return Err(format!("No layout {i}"));
                }
                self.restore_layout(i, window, cx);
                json!({ "restored": list[i].name })
            }
            "notify" => {
                let m = s("message").ok_or("message is required")?;
                self.show_toast_for(m.chars().take(200).collect::<String>(), 4000, cx);
                json!({ "shown": true })
            }
            "ping" => json!({ "version": env!("CARGO_PKG_VERSION") }),
            // A second launch asks the running copy to come forward.
            "show" => {
                if self.desktop_mode {
                    self.toggle_visible(window, cx);
                } else if let Some(h) = self.hwnd {
                    crate::sys::show(h);
                    self.focus_dirty = true;
                }
                window.activate_window();
                cx.notify();
                json!({ "shown": true })
            }
            _ => return Err(format!("Unknown command {cmd}")),
        };
        cx.notify();
        Ok(r)
    }
}

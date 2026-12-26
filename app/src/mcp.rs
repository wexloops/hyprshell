//! `hyprshell mcp`: a Model Context Protocol server on stdio, so Claude (Desktop, Code, claude.ai
//! connectors) can drive the desktop. Each tool forwards to the running shell over the control
//! channel, starting the shell first if it isn't running.
//!
//! `hyprshell ctl <command> [json-args]`: the same commands from a terminal.

use crate::control;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

const PROTOCOL: &str = "2025-06-18";

fn tools() -> Value {
    let id = json!({ "type": "integer", "description": "A tile id from list_tiles" });
    let none = json!({ "type": "object", "properties": {} });
    let t = |name: &str, desc: &str, schema: Value| json!({ "name": name, "description": desc, "inputSchema": schema });
    json!([
        t("list_tiles", "List every tile on the HYPRSHELL desktop: id, kind (terminal, app, agents, viewfinder, files, monitor), title, shape, where it is (main, side rail, minimized), which space it is on, and which one has focus.", none.clone()),
        t("new_tab", "Open a new tab in a terminal tile. shell: wsl, pwsh or cmd (default: the user's usual shell).", json!({ "type": "object", "properties": {
            "tile_id": { "type": "integer", "description": "Terminal tile; default the focused one" },
            "shell": { "type": "string", "enum": ["wsl", "pwsh", "cmd"] }
        } })),
        t("list_sessions", "Terminal sessions kept by the session host. They outlive the shell window and come back as tiles when it restarts.", json!({ "type": "object", "properties": {} })),
        t("new_terminal", "Open a new terminal tile beside the focused one. Optionally start it in a folder and run a command.", json!({ "type": "object", "properties": {
            "cwd": { "type": "string", "description": "Folder to start in (Windows path like C:\\\\work or a Linux path)" },
            "command": { "type": "string", "description": "A command to run once the terminal is ready" } } })),
        t("send_to_terminal", "Type text into a terminal tile, pressing Enter after it unless enter is false. This runs commands in the user's shell, so only send what the user asked for.", json!({ "type": "object", "properties": {
            "tile_id": id.clone(), "text": { "type": "string" }, "enter": { "type": "boolean", "default": true } }, "required": ["tile_id", "text"] })),
        t("open_app", "Start an installed app by name (fuzzy match against the Start menu). It opens in a tile.", json!({ "type": "object", "properties": {
            "name": { "type": "string" } }, "required": ["name"] })),
        t("focus_tile", "Bring a tile forward and give it focus (restores it if minimized).", json!({ "type": "object", "properties": { "tile_id": id.clone() }, "required": ["tile_id"] })),
        t("close_tile", "Close a tile. Terminals end; apps get a normal close request and may ask to save.", json!({ "type": "object", "properties": { "tile_id": id.clone() }, "required": ["tile_id"] })),
        t("go_to_space", "Switch the desktop to a space (1 to 9). Each space has its own arrangement of tiles.", json!({ "type": "object", "properties": {
            "space": { "type": "integer", "minimum": 1, "maximum": 9 } }, "required": ["space"] })),
        t("move_to_space", "Move a tile to another space without switching to it.", json!({ "type": "object", "properties": {
            "tile_id": id.clone(), "space": { "type": "integer", "minimum": 1, "maximum": 9 } }, "required": ["tile_id", "space"] })),
        t("set_look", "Change the desktop's backdrop, or how much of it the glass lets through.", json!({ "type": "object", "properties": {
            "backdrop": { "type": "string", "enum": ["aurora", "ember", "tide", "graphite", "black"] },
            "glass": { "type": "string", "enum": ["clear", "frosted", "dense", "off"] } } })),
        t("minimize_tile", "Minimize a tile to the dock.", json!({ "type": "object", "properties": { "tile_id": id.clone() }, "required": ["tile_id"] })),
        t("restore_tile", "Restore a minimized tile into the layout.", json!({ "type": "object", "properties": { "tile_id": id.clone() }, "required": ["tile_id"] })),
        t("set_shape", "Set a tile's shape. The layout reflows around it with no gaps.", json!({ "type": "object", "properties": {
            "tile_id": id.clone(), "shape": { "type": "string", "enum": ["16:9", "4:3", "1:1", "4:5", "9:16", "fit"] } }, "required": ["tile_id", "shape"] })),
        t("fill_screen", "Make one tile fill the screen, or pass no tile_id to go back to the layout.", json!({ "type": "object", "properties": { "tile_id": id.clone() } })),
        t("side_rail", "Move a tile to the side rail of small live tiles on the right, or back.", json!({ "type": "object", "properties": { "tile_id": id.clone() }, "required": ["tile_id"] })),
        t("open_widget", "Open (or focus) a widget tile.", json!({ "type": "object", "properties": {
            "widget": { "type": "string", "enum": ["agents", "viewfinder", "files", "monitor"] } }, "required": ["widget"] })),
        t("show_media", "Show an image, video or audio file in the Viewfinder tile.", json!({ "type": "object", "properties": { "path": { "type": "string" } }, "required": ["path"] })),
        t("open_folder", "Open a folder in the Files tile.", json!({ "type": "object", "properties": { "path": { "type": "string" } }, "required": ["path"] })),
        t("list_agents", "List the Claude Code sessions the shell can see, with what each is doing and whether it is waiting for the user.", none.clone()),
        t("list_windows", "List the desktop's app windows, tiled or not.", none.clone()),
        t("tile_window", "Bring an app window (from list_windows) into a tile.", json!({ "type": "object", "properties": { "hwnd": { "type": "integer" } }, "required": ["hwnd"] })),
        t("save_layout", "Save the current arrangement as a layout.", none.clone()),
        t("list_layouts", "List saved layouts.", none.clone()),
        t("restore_layout", "Bring back a saved layout by index or by part of its name. Tiles not in it go to the dock, nothing is closed.", json!({ "type": "object", "properties": {
            "index": { "type": "integer" }, "name": { "type": "string" } } })),
        t("notify", "Show a short message on the desktop.", json!({ "type": "object", "properties": { "message": { "type": "string" } }, "required": ["message"] })),
    ])
}

/// Forward a call, starting the shell if it isn't running yet.
fn forward(cmd: &str, args: Value) -> Result<Value, String> {
    match control::call(cmd, args.clone()) {
        Ok(v) => return Ok(v),
        Err(e) if e != "HYPRSHELL isn't running" => return Err(e),
        Err(_) => {}
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // Detached, with no handles of ours: the desktop must not keep the MCP client's pipes open
    // (the client would never see this server end) or live inside the client's process group.
    let start = |flags: u32| {
        let mut c = std::process::Command::new(&exe);
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(flags);
        }
        let _ = flags;
        c.spawn()
    };
    const DETACHED: u32 = 0x0000_0008 | 0x0000_0200; // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    const BREAKAWAY: u32 = 0x0100_0000; // CREATE_BREAKAWAY_FROM_JOB (refused inside some jobs)
    start(DETACHED | BREAKAWAY).or_else(|_| start(DETACHED)).map_err(|e| format!("Couldn't start HYPRSHELL: {e}"))?;
    let until = Instant::now() + Duration::from_secs(12);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(400));
        if control::call("ping", Value::Null).is_ok() {
            std::thread::sleep(Duration::from_millis(600));
            return control::call(cmd, args);
        }
    }
    Err("Started HYPRSHELL, but it didn't answer in time".into())
}

fn reply(out: &mut impl Write, id: &Value, result: Value) {
    let _ = writeln!(out, "{}", json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    let _ = out.flush();
}

fn error(out: &mut impl Write, id: &Value, code: i64, msg: &str) {
    let _ = writeln!(out, "{}", json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } }));
    let _ = out.flush();
}

pub fn serve() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            error(&mut out, &Value::Null, -32700, "Parse error");
            continue;
        };
        let Some(id) = msg.get("id").cloned() else { continue }; // notifications need no answer
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        match method {
            "initialize" => {
                let v = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or(PROTOCOL).to_string();
                reply(&mut out, &id, json!({
                    "protocolVersion": v,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "hyprshell", "title": "HYPRSHELL", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "Drives the HYPRSHELL tiling desktop on this Windows PC. Call list_tiles first to get tile ids. Tiles never leave gaps; shapes reflow the layout.",
                }));
            }
            "ping" => reply(&mut out, &id, json!({})),
            "tools/list" => reply(&mut out, &id, json!({ "tools": tools() })),
            "tools/call" => {
                let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
                if !tools().as_array().is_some_and(|a| a.iter().any(|t| t["name"] == name)) {
                    error(&mut out, &id, -32602, &format!("Unknown tool {name}"));
                    continue;
                }
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                let (text, is_error) = match forward(name, args) {
                    Ok(v) if v.get("ok").and_then(|o| o.as_bool()) == Some(true) => {
                        (serde_json::to_string_pretty(v.get("result").unwrap_or(&Value::Null)).unwrap_or_default(), false)
                    }
                    Ok(v) => (v.get("error").and_then(|e| e.as_str()).unwrap_or("Failed").to_string(), true),
                    Err(e) => (e, true),
                };
                reply(&mut out, &id, json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }));
            }
            _ => error(&mut out, &id, -32601, &format!("Method not found: {method}")),
        }
    }
}

/// Command line: `hyprshell ctl list_tiles`, `hyprshell ctl new_terminal '{"cwd":"C:\\work"}'`.
pub fn ctl(args: &[String]) -> i32 {
    attach_console();
    let Some(cmd) = args.first() else {
        let names: Vec<String> = tools().as_array().map(|a| a.iter().filter_map(|t| t["name"].as_str().map(String::from)).collect()).unwrap_or_default();
        println!("usage: hyprshell ctl <command> [json-args]\ncommands: {}", names.join(", "));
        return 2;
    };
    let a = match args.get(1) {
        Some(s) => match serde_json::from_str::<Value>(s) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("args must be JSON: {e}");
                return 2;
            }
        },
        None => json!({}),
    };
    match control::call(cmd, a) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            if v.get("ok").and_then(|o| o.as_bool()) == Some(true) { 0 } else { 1 }
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// Release builds have no console of their own; borrow the terminal that started us.
pub(crate) fn attach_console() {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
}

//! `hyprshell connect`: register the built-in MCP server with Claude, so another user doesn't have to
//! paste paths into config files. Covers Claude Code on Windows, Claude Code inside WSL, and Claude
//! Desktop. Each target is optional; whatever isn't installed is reported and skipped.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const SERVER_NAME: &str = "hyprshell";

/// What happened for one Claude client.
pub struct Outcome {
    pub target: &'static str,
    /// Ok(message) when registered (or removed), Err(reason) when it failed or wasn't found.
    pub result: Result<String, String>,
    /// True when the client simply isn't installed. Not an error worth shouting about.
    pub absent: bool,
}

impl Outcome {
    fn ok(target: &'static str, msg: impl Into<String>) -> Self {
        Outcome { target, result: Ok(msg.into()), absent: false }
    }
    fn err(target: &'static str, msg: impl Into<String>) -> Self {
        Outcome { target, result: Err(msg.into()), absent: false }
    }
    fn absent(target: &'static str, msg: impl Into<String>) -> Self {
        Outcome { target, result: Err(msg.into()), absent: true }
    }
}

fn no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

fn run(mut cmd: Command) -> Result<String, String> {
    no_window(&mut cmd);
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() { Ok(text) } else { Err(text.trim().to_string()) }
}

/// Claude Code on Windows. `claude` may be claude.exe (native installer) or claude.cmd (npm),
/// so go through cmd.exe, which resolves both.
fn claude_code_windows(exe: &Path, remove: bool) -> Outcome {
    const T: &str = "Claude Code (Windows)";
    let mut probe = Command::new("cmd.exe");
    probe.args(["/C", "where claude"]);
    if run(probe).is_err() {
        return Outcome::absent(T, "not installed");
    }
    // `add` refuses to overwrite, so remove first; a missing entry makes `remove` fail, which is fine.
    let mut rm = Command::new("cmd.exe");
    rm.args(["/C", "claude", "mcp", "remove", "--scope", "user", SERVER_NAME]);
    let _ = run(rm);
    if remove {
        return Outcome::ok(T, "removed");
    }
    let mut add = Command::new("cmd.exe");
    add.args(["/C", "claude", "mcp", "add", "--scope", "user", SERVER_NAME, "--"]);
    add.arg(exe);
    add.arg("mcp");
    match run(add) {
        Ok(_) => Outcome::ok(T, "added for all your projects"),
        Err(e) => Outcome::err(T, e),
    }
}

/// Windows path to the same file as seen from WSL (C:\a\b -> /mnt/c/a/b).
fn wsl_path(p: &Path) -> Option<String> {
    let s = p.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let mut chars = s.chars();
    let drive = chars.next()?.to_ascii_lowercase();
    if !drive.is_ascii_alphabetic() || chars.next() != Some(':') {
        return None;
    }
    Some(format!("/mnt/{drive}{}", chars.as_str().replace('\\', "/")))
}

/// Single-quote for sh.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Claude Code inside the default WSL distro. It runs the Windows exe through WSL interop.
fn claude_code_wsl(exe: &Path, remove: bool) -> Outcome {
    const T: &str = "Claude Code (WSL)";
    if !crate::wsl::installed() {
        return Outcome::absent(T, "no WSL distro");
    }
    let Some(exe) = wsl_path(exe) else {
        return Outcome::err(T, "the shell isn't on a drive WSL can see");
    };
    let name = sh_quote(SERVER_NAME);
    let script = if remove {
        format!("command -v claude >/dev/null || exit 3; claude mcp remove --scope user {name} >/dev/null 2>&1; exit 0")
    } else {
        format!(
            "command -v claude >/dev/null || exit 3; claude mcp remove --scope user {name} >/dev/null 2>&1; claude mcp add --scope user {name} -- {} mcp",
            sh_quote(&exe)
        )
    };
    // A login, interactive shell sees the same PATH as the user's own terminal (nvm, ~/.local/bin).
    let mut cmd = Command::new("wsl.exe");
    cmd.args(["-e", "bash", "-lic", &script]);
    no_window(&mut cmd);
    match cmd.stdin(Stdio::null()).output() {
        Ok(o) if o.status.code() == Some(3) => Outcome::absent(T, "not installed"),
        Ok(o) if o.status.success() => Outcome::ok(T, if remove { "removed" } else { "added for all your projects" }),
        Ok(o) => Outcome::err(T, String::from_utf8_lossy(&o.stderr).trim().lines().last().unwrap_or("failed").to_string()),
        Err(e) => Outcome::err(T, e.to_string()),
    }
}

/// Claude Desktop keeps its config in %APPDATA%\Claude, or under its package folder when it came
/// from the Microsoft Store.
fn desktop_config_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(a) = std::env::var("APPDATA") {
        dirs.push(PathBuf::from(a).join("Claude"));
    }
    if let Ok(l) = std::env::var("LOCALAPPDATA") {
        if let Ok(rd) = std::fs::read_dir(PathBuf::from(l).join("Packages")) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().to_lowercase().starts_with("claude") {
                    dirs.push(e.path().join(r"LocalCache\Roaming\Claude"));
                }
            }
        }
    }
    dirs.into_iter().filter(|d| d.is_dir()).collect()
}

/// Merge (or drop) our entry in one claude_desktop_config.json, keeping everything else as it was.
fn edit_desktop_config(dir: &Path, exe: &Path, remove: bool) -> Result<(), String> {
    let path = dir.join("claude_desktop_config.json");
    let mut cfg: Value = match std::fs::read_to_string(&path) {
        Ok(s) if !s.trim().is_empty() => serde_json::from_str(&s).map_err(|e| format!("{} isn't valid JSON ({e}); left it alone", path.display()))?,
        _ => json!({}),
    };
    let Some(root) = cfg.as_object_mut() else {
        return Err(format!("{} isn't a JSON object; left it alone", path.display()));
    };
    let servers = root.entry("mcpServers").or_insert_with(|| json!({}));
    let Some(servers) = servers.as_object_mut() else {
        return Err("mcpServers isn't an object; left it alone".into());
    };
    if remove {
        if servers.remove(SERVER_NAME).is_none() {
            return Ok(());
        }
    } else {
        servers.insert(SERVER_NAME.into(), json!({ "command": exe.to_string_lossy(), "args": ["mcp"] }));
    }
    if path.exists() {
        let _ = std::fs::copy(&path, dir.join("claude_desktop_config.json.bak"));
    }
    let text = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("couldn't write {}: {e}", path.display()))
}

fn claude_desktop(exe: &Path, remove: bool) -> Outcome {
    const T: &str = "Claude Desktop";
    let dirs = desktop_config_dirs();
    if dirs.is_empty() {
        return Outcome::absent(T, "not installed");
    }
    for d in &dirs {
        if let Err(e) = edit_desktop_config(d, exe, remove) {
            return Outcome::err(T, e);
        }
    }
    Outcome::ok(T, if remove { "removed (restart Claude Desktop)" } else { "added (restart Claude Desktop to load it)" })
}

/// Start `<exe> mcp` exactly the way Claude will, shake hands, and list the tools: proof the
/// server answers before anything is registered.
pub fn self_check(exe: &Path) -> Outcome {
    const T: &str = "HYPRSHELL MCP server";
    use std::io::{BufRead, BufReader, Write};
    let mut cmd = Command::new(exe);
    cmd.arg("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    no_window(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Outcome::err(T, format!("won't start: {e}")),
    };
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let msgs = [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "hyprshell-check", "version": "1" } } }),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    ];
    for m in &msgs {
        let _ = writeln!(stdin, "{m}");
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut tools = None;
        for line in BufReader::new(stdout).lines().map_while(Result::ok).take(4) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if v["id"] == 2 {
                    tools = v["result"]["tools"].as_array().map(|a| a.len());
                    break;
                }
            }
        }
        let _ = tx.send(tools);
    });
    let got = rx.recv_timeout(std::time::Duration::from_secs(10)).ok().flatten();
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    match got {
        Some(n) => Outcome::ok(T, format!("answers, {n} tools")),
        None => Outcome::err(T, "didn't answer the MCP handshake"),
    }
}

/// Register (or with `remove`, unregister) HYPRSHELL with every Claude client found. Blocking:
/// call it off the UI thread.
pub fn connect(remove: bool) -> Vec<Outcome> {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return vec![Outcome::err("HYPRSHELL", format!("can't find its own exe: {e}"))],
    };
    if !remove {
        let check = self_check(&exe);
        if check.result.is_err() {
            return vec![check];
        }
    }
    vec![claude_code_windows(&exe, remove), claude_code_wsl(&exe, remove), claude_desktop(&exe, remove)]
}

/// One line for a toast: what got connected, or why nothing did.
pub fn summary(out: &[Outcome], remove: bool) -> String {
    let done: Vec<&str> = out.iter().filter(|o| o.result.is_ok() && o.target != "HYPRSHELL MCP server").map(|o| o.target).collect();
    let failed: Vec<String> = out.iter().filter(|o| o.result.is_err() && !o.absent).map(|o| format!("{}: {}", o.target, o.result.as_ref().err().unwrap())).collect();
    let verb = if remove { "Disconnected from" } else { "Connected to" };
    match (done.is_empty(), failed.is_empty()) {
        (true, true) => "No Claude found. Install Claude Code or Claude Desktop, then try again.".into(),
        (false, true) => format!("{verb} {}.", done.join(", ")),
        (true, false) => format!("Couldn't connect. {}", failed.join("; ")),
        (false, false) => format!("{verb} {}. {}", done.join(", "), failed.join("; ")),
    }
}

/// `hyprshell connect [--remove]` from a terminal.
pub fn cli(args: &[String]) -> i32 {
    crate::mcp::attach_console();
    let remove = args.iter().any(|a| a == "--remove" || a == "remove");
    if args.iter().any(|a| a == "--check" || a == "check") {
        let exe = std::env::current_exe().unwrap_or_default();
        let o = self_check(&exe);
        match &o.result {
            Ok(m) => println!("ok   {}: {m}", o.target),
            Err(m) => println!("FAIL {}: {m}", o.target),
        }
        return if o.result.is_ok() { 0 } else { 1 };
    }
    let out = connect(remove);
    for o in &out {
        let (mark, msg) = match &o.result {
            Ok(m) => ("ok  ", m.as_str()),
            Err(m) if o.absent => ("--  ", m.as_str()),
            Err(m) => ("FAIL", m.as_str()),
        };
        println!("{mark} {:<22} {msg}", o.target);
    }
    println!("{}", summary(&out, remove));
    if out.iter().any(|o| o.result.is_ok()) { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsl_paths() {
        assert_eq!(wsl_path(Path::new(r"C:\Tools\HYPR SHELL\hyprshell.exe")).as_deref(), Some("/mnt/c/Tools/HYPR SHELL/hyprshell.exe"));
        assert_eq!(wsl_path(Path::new(r"\\?\D:\x.exe")).as_deref(), Some("/mnt/d/x.exe"));
        assert_eq!(wsl_path(Path::new(r"\\server\share\x.exe")), None);
    }

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn desktop_config_merge_keeps_other_servers() {
        let dir = std::env::temp_dir().join(format!("hyprshell-connect-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("claude_desktop_config.json");
        std::fs::write(&p, r#"{"theme":"dark","mcpServers":{"other":{"command":"x"}}}"#).unwrap();
        let exe = Path::new(r"C:\h\hyprshell.exe");
        edit_desktop_config(&dir, exe, false).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["mcpServers"]["other"]["command"], "x");
        assert_eq!(v["mcpServers"]["hyprshell"]["args"][0], "mcp");
        edit_desktop_config(&dir, exe, true).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert!(v["mcpServers"].get("hyprshell").is_none());
        assert_eq!(v["mcpServers"]["other"]["command"], "x");
        std::fs::write(&p, "not json").unwrap();
        assert!(edit_desktop_config(&dir, exe, false).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "not json");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

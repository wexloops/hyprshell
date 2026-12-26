//! Live Claude Code sessions, read from their transcripts (WSL and Windows side).

use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The model or a tool is running.
    Working,
    /// The turn finished; the session is waiting for the next prompt.
    YourTurn,
    /// Nothing for a while.
    Idle,
}

#[derive(Clone, Debug)]
pub struct Agent {
    pub session: String,
    pub project: String,
    /// Working directory as the session saw it (Linux path for WSL sessions).
    pub cwd: String,
    pub state: State,
    /// What it's doing right now, e.g. "Bash  cargo build --release".
    pub activity: String,
    /// The last thing you asked it.
    pub prompt: String,
    pub model: String,
    pub context_tokens: u64,
    pub age_secs: u64,
    pub started: SystemTime,
    /// The session's name: your custom title, else Claude's own title for it.
    pub title: String,
    /// Seconds since you last asked it something.
    pub turn_secs: Option<u64>,
    /// The log file, for dismissing.
    pub len: u64,
    /// Apps this session has been driving lately (key into `APPS`, seconds since the last use).
    pub uses: Vec<(&'static str, u64)>,
}

/// An app an agent can drive, and how to recognize both sides of that link.
pub struct AppLink {
    pub key: &'static str,
    pub name: &'static str,
    /// Substrings of an MCP server name ("mcp__<server>__tool").
    mcp: &'static [&'static str],
    /// Substrings of a shell command.
    bash: &'static [&'static str],
    /// Substrings of a window's exe name (lowercase, no extension).
    pub exe: &'static [&'static str],
    /// Substrings of a window title (lowercase).
    pub title: &'static [&'static str],
}

pub const APPS: &[AppLink] = &[
    AppLink { key: "blender", name: "Blender", mcp: &["blender"], bash: &["blender.exe", "blender "], exe: &["blender"], title: &[] },
    AppLink { key: "photoshop", name: "Photoshop", mcp: &["photoshop"], bash: &["photoshop.exe"], exe: &["photoshop"], title: &[] },
    AppLink { key: "premiere", name: "Premiere", mcp: &["premiere"], bash: &[], exe: &["premiere"], title: &[] },
    AppLink { key: "aftereffects", name: "After Effects", mcp: &["aftereffects", "after_effects", "after-effects"], bash: &["afterfx"], exe: &["afterfx"], title: &[] },
    AppLink { key: "notch", name: "Notch", mcp: &["notch"], bash: &["notchapp"], exe: &["notch"], title: &[] },
    AppLink { key: "chrome", name: "Chrome", mcp: &["chrome", "playwright"], bash: &["chrome.exe"], exe: &["chrome"], title: &[] },
    AppLink { key: "comfyui", name: "ComfyUI", mcp: &["comfyui"], bash: &[], exe: &["comfyui"], title: &["comfyui"] },
    AppLink { key: "resolve", name: "Resolve", mcp: &["resolve", "davinci"], bash: &["resolve.exe"], exe: &["resolve"], title: &[] },
    AppLink { key: "unreal", name: "Unreal", mcp: &["unreal"], bash: &["unrealeditor"], exe: &["unrealeditor"], title: &[] },
    AppLink { key: "touchdesigner", name: "TouchDesigner", mcp: &["touchdesigner"], bash: &["touchdesigner"], exe: &["touchdesigner"], title: &[] },
    AppLink { key: "ableton", name: "Ableton Live", mcp: &["ableton"], bash: &[], exe: &["ableton"], title: &[] },
    AppLink { key: "houdini", name: "Houdini", mcp: &["houdini"], bash: &["houdini", "hython"], exe: &["houdini"], title: &[] },
    AppLink { key: "c4d", name: "Cinema 4D", mcp: &["cinema4d", "c4d"], bash: &["cinema 4d.exe", "c4dpy"], exe: &["cinema 4d"], title: &[] },
    AppLink { key: "gimp", name: "GIMP", mcp: &["gimp"], bash: &["gimp-console", "gimp.exe"], exe: &["gimp"], title: &[] },
    AppLink { key: "resolume", name: "Resolume", mcp: &["resolume"], bash: &[], exe: &["arena", "avenue"], title: &["resolume"] },
    AppLink { key: "gdrive", name: "Google Drive", mcp: &["google_drive", "google-workspace"], bash: &[], exe: &[], title: &["google drive", "google docs", "google sheets"] },
    AppLink { key: "gmail", name: "Gmail", mcp: &["gmail"], bash: &[], exe: &[], title: &["gmail"] },
];

pub fn app_link(key: &str) -> Option<&'static AppLink> {
    APPS.iter().find(|a| a.key == key)
}

/// Which app a tool call drives, if any.
fn app_hint(name: &str, input: &serde_json::Value) -> Option<&'static str> {
    if let Some(rest) = name.strip_prefix("mcp__") {
        let server = rest.split("__").next().unwrap_or("").to_lowercase();
        return APPS.iter().find(|a| a.mcp.iter().any(|m| server.contains(m))).map(|a| a.key);
    }
    if name == "Bash" {
        let cmd = input.get("command").and_then(|c| c.as_str()).unwrap_or("").to_lowercase();
        return APPS.iter().find(|a| a.bash.iter().any(|b| cmd.contains(b))).map(|a| a.key);
    }
    None
}

pub type Shared = Arc<Mutex<(u64, Vec<Agent>)>>;

pub fn start() -> Shared {
    if crate::showcase::on() {
        return Arc::new(Mutex::new((1, crate::showcase::agents())));
    }
    let shared: Shared = Arc::new(Mutex::new((0, Vec::new())));
    let out = shared.clone();
    std::thread::Builder::new()
        .name("hg-agents".into())
        .spawn(move || {
            let mut cache: HashMap<PathBuf, (u64, Parsed)> = HashMap::new();
            let mut last_sig = 0u64;
            loop {
                let list = scan(&mut cache);
                // Redraws follow the version: move it only when something you can see changed
                // (ages count in coarse steps, or every pass would look new).
                let sig = {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    for a in &list {
                        let mut b = a.clone();
                        b.age_secs = if b.age_secs < 60 { b.age_secs / 5 } else { 12 + b.age_secs / 60 };
                        format!("{b:?}").hash(&mut h);
                    }
                    h.finish()
                };
                {
                    let mut s = out.lock();
                    if sig != last_sig {
                        s.0 += 1;
                    }
                    s.1 = list;
                }
                last_sig = sig;
                // Nothing running lately: look less often.
                let busy = out.lock().1.iter().any(|a| a.state != State::Idle);
                std::thread::sleep(Duration::from_millis(if busy { 1000 } else { 2500 }));
            }
        })
        .ok();
    shared
}

fn roots() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = crate::media::wsl_home().map(|h| h.join(r".claude\projects")).into_iter().collect();
    if let Ok(home) = std::env::var("USERPROFILE") {
        v.push(PathBuf::from(home).join(r".claude\projects"));
    }
    v
}

fn scan(cache: &mut HashMap<PathBuf, (u64, Parsed)>) -> Vec<Agent> {
    let now = SystemTime::now();
    let mut out = Vec::new();
    let mut live = std::collections::HashSet::new();
    for root in roots() {
        let Ok(projects) = std::fs::read_dir(&root) else { continue };
        for p in projects.flatten() {
            let Ok(files) = std::fs::read_dir(p.path()) else { continue };
            for f in files.flatten() {
                let path = f.path();
                if path.extension().is_none_or(|e| e != "jsonl") {
                    continue;
                }
                let Ok(meta) = f.metadata() else { continue };
                let Ok(mtime) = meta.modified() else { continue };
                let age = now.duration_since(mtime).unwrap_or_default().as_secs();
                if age > 3 * 3600 {
                    continue;
                }
                let started = meta.created().unwrap_or(mtime);
                live.insert(path.clone());
                // Only re-read a log when it grew.
                let len = meta.len();
                let fresh = match cache.get(&path) {
                    Some((l, _)) if *l == len => None,
                    _ => parse_session(&path, len),
                };
                if let Some(p) = fresh {
                    cache.insert(path.clone(), (len, p));
                }
                if let Some((_, p)) = cache.get(&path) {
                    if let Some(a) = finish(&path, p, len, age, started) {
                        out.push(a);
                    }
                }
            }
        }
    }
    cache.retain(|p, _| live.contains(p));
    // Working first, then waiting on you, then the rest; newest first inside each group.
    out.sort_by_key(|a| {
        (
            match a.state {
                State::Working => 0,
                State::YourTurn => 1,
                State::Idle => 2,
            },
            a.age_secs,
        )
    });
    out.truncate(24);
    out
}

fn short(s: &str, n: usize) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > n {
        format!("{}\u{2026}", one.chars().take(n).collect::<String>())
    } else {
        one
    }
}

fn describe_tool(name: &str, input: &serde_json::Value) -> String {
    let pick = |k: &str| input.get(k).and_then(|v| v.as_str()).unwrap_or("");
    let file = |k: &str| Path::new(pick(k)).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    match name {
        "Bash" => {
            let d = pick("description");
            if d.is_empty() { format!("Running {}", short(pick("command"), 90)) } else { short(d, 110) }
        }
        "Read" => format!("Reading {}", file("file_path")),
        "Edit" | "MultiEdit" => format!("Editing {}", file("file_path")),
        "Write" => format!("Writing {}", file("file_path")),
        "NotebookEdit" => format!("Editing {}", file("notebook_path")),
        "Grep" => format!("Searching code for {}", short(pick("pattern"), 60)),
        "Glob" => format!("Looking for {}", short(pick("pattern"), 60)),
        "Agent" | "Task" => format!("Delegating: {}", short(pick("description"), 80)),
        "WebFetch" => format!("Reading {}", short(pick("url"), 80)),
        "WebSearch" => format!("Searching the web for {}", short(pick("query"), 70)),
        "TodoWrite" | "TaskCreate" | "TaskUpdate" => "Updating its plan".into(),
        "Skill" => format!("Using the {} skill", pick("skill")),
        _ => {
            let n = name.strip_prefix("mcp__").map(|n| n.replace("__", ": ").replace('_', " ")).unwrap_or_else(|| name.to_string());
            format!("Using {n}")
        }
    }
}

/// What a log says, independent of the clock.
#[derive(Clone, Debug)]
pub struct Parsed {
    cwd: String,
    model: String,
    context: u64,
    activity: String,
    prompt: String,
    title: String,
    last_kind: &'static str,
    prompt_at: Option<SystemTime>,
    /// Apps driven by tool calls, with the time of the latest call.
    uses: Vec<(&'static str, Option<SystemTime>)>,
}

fn parse_session(path: &Path, len: u64) -> Option<Parsed> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(len.saturating_sub(384 * 1024))).ok()?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).ok()?;
    let buf = String::from_utf8_lossy(&bytes);

    let mut p = Parsed {
        cwd: String::new(),
        model: String::new(),
        context: 0,
        activity: String::new(),
        prompt: String::new(),
        title: String::new(),
        last_kind: "",
        prompt_at: None,
        uses: Vec::new(),
    };
    let mut custom = String::new();
    let mut ai = String::new();

    for line in buf.lines() {
        // Cheap skip for the many records we don't use.
        if !(line.contains("\"assistant\"") || line.contains("\"user\"") || line.contains("-title\"")) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
        match ty {
            "custom-title" => {
                if let Some(t) = v.get("customTitle").and_then(|t| t.as_str()) {
                    custom = t.to_string();
                }
                continue;
            }
            "ai-title" => {
                if let Some(t) = v.get("aiTitle").and_then(|t| t.as_str()) {
                    ai = t.to_string();
                }
                continue;
            }
            "assistant" | "user" => {}
            _ => continue,
        }
        if v.get("isSidechain").and_then(|b| b.as_bool()) == Some(true) {
            continue;
        }
        if let Some(c) = v.get("cwd").and_then(|c| c.as_str()) {
            p.cwd = c.to_string();
        }
        let Some(msg) = v.get("message") else { continue };
        let content = msg.get("content");
        let ts = v
            .get("timestamp")
            .and_then(|t| t.as_str())
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|d| SystemTime::from(d));
        if ty == "assistant" {
            if let Some(m) = msg.get("model").and_then(|m| m.as_str()) {
                p.model = m.to_string();
            }
            if let Some(u) = msg.get("usage") {
                let g = |k: &str| u.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
                p.context = g("input_tokens") + g("cache_read_input_tokens") + g("cache_creation_input_tokens");
            }
            if let Some(items) = content.and_then(|c| c.as_array()) {
                for it in items {
                    match it.get("type").and_then(|t| t.as_str()) {
                        Some("tool_use") => {
                            let name = it.get("name").and_then(|n| n.as_str()).unwrap_or("tool");
                            let input = it.get("input").unwrap_or(&serde_json::Value::Null);
                            p.activity = describe_tool(name, input);
                            p.last_kind = "tool_use";
                            if let Some(key) = app_hint(name, input) {
                                p.uses.retain(|(k, _)| *k != key);
                                p.uses.push((key, ts));
                            }
                        }
                        Some("text") => {
                            let t = it.get("text").and_then(|t| t.as_str()).unwrap_or("");
                            if !t.trim().is_empty() {
                                p.activity = short(t.lines().find(|l| !l.trim().is_empty()).unwrap_or(""), 140);
                                p.last_kind = "text";
                            }
                        }
                        _ => {}
                    }
                }
            }
        } else {
            let asked = |s: &str, p: &mut Parsed| {
                if !s.starts_with('<') && !s.trim().is_empty() {
                    p.prompt = short(s, 160);
                    p.last_kind = "prompt";
                    p.prompt_at = ts;
                }
            };
            match content {
                Some(serde_json::Value::String(s)) => asked(s, &mut p),
                Some(serde_json::Value::Array(items)) => {
                    for it in items {
                        match it.get("type").and_then(|t| t.as_str()) {
                            Some("tool_result") => p.last_kind = "tool_result",
                            Some("text") => asked(it.get("text").and_then(|t| t.as_str()).unwrap_or(""), &mut p),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if p.last_kind.is_empty() {
        return None;
    }
    p.title = if !custom.is_empty() { custom } else { ai };
    Some(p)
}

fn finish(path: &Path, p: &Parsed, len: u64, age: u64, started: SystemTime) -> Option<Agent> {
    let state = match p.last_kind {
        // A tool or the model is mid-flight. Long builds can run for minutes.
        "tool_use" if age < 20 * 60 => State::Working,
        "tool_result" | "prompt" if age < 5 * 60 => State::Working,
        "text" if age < 60 * 60 => State::YourTurn,
        _ => State::Idle,
    };
    let project = Path::new(&p.cwd.replace('\\', "/"))
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "home".into());
    let turn_secs = p.prompt_at.and_then(|t| SystemTime::now().duration_since(t).ok()).map(|d| d.as_secs());
    Some(Agent {
        session: path.file_stem()?.to_string_lossy().to_string(),
        project,
        cwd: p.cwd.clone(),
        state,
        activity: p.activity.clone(),
        prompt: p.prompt.clone(),
        model: p.model.replace("claude-", ""),
        context_tokens: p.context,
        age_secs: age,
        started,
        title: p.title.clone(),
        turn_secs,
        len,
        uses: p
            .uses
            .iter()
            .filter_map(|(k, t)| {
                // No timestamp on the record: fall back to the log's own age.
                let secs = t.and_then(|t| SystemTime::now().duration_since(t).ok()).map(|d| d.as_secs()).unwrap_or(age);
                (secs < 2 * 3600).then_some((*k, secs))
            })
            .collect(),
    })
}

/// A bash prompt title looks like "user@host: ~/some/path". Returns the path in the same
/// form Claude Code logs as cwd (Linux, absolute).
pub fn path_from_title(title: &str) -> Option<String> {
    let (_, p) = title.split_once(": ")?;
    let p = p.trim();
    if !(p.starts_with('~') || p.starts_with('/')) {
        return None;
    }
    let home = crate::wsl::home_linux()?;
    Some(p.replacen('~', &home, 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_calls_map_to_apps() {
        let none = serde_json::Value::Null;
        assert_eq!(app_hint("mcp__PhotoshopMCP__get_layers", &none), Some("photoshop"));
        assert_eq!(app_hint("mcp__chrome-devtools__click", &none), Some("chrome"));
        assert_eq!(app_hint("mcp__comfyui__generate_image", &none), Some("comfyui"));
        assert_eq!(app_hint("mcp__local-llm__local_quick", &none), None);
        let cmd = serde_json::json!({ "command": "\"C:/Program Files/Blender Foundation/blender.exe\" -b scene.blend" });
        assert_eq!(app_hint("Bash", &cmd), Some("blender"));
        assert_eq!(app_hint("Bash", &serde_json::json!({ "command": "git status" })), None);
        assert_eq!(app_hint("Read", &none), None);
        // Every key resolves, and names something to match windows against.
        for a in APPS {
            assert!(app_link(a.key).is_some());
            assert!(!a.exe.is_empty() || !a.title.is_empty());
        }
    }
}

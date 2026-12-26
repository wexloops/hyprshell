//! Installed apps (Start Menu shortcuts) and the user's dock pins.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct AppEntry {
    pub name: String,
    pub path: String,
}

const SKIP: [&str; 9] =
    ["uninstall", "readme", "help", "documentation", "website", "license", "release notes", "manual", "read me"];

fn walk(dir: &Path, out: &mut Vec<AppEntry>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out, depth + 1);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
            let name = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let lower = name.to_lowercase();
            if name.is_empty() || SKIP.iter().any(|s| lower.contains(s)) {
                continue;
            }
            out.push(AppEntry { name, path: p.to_string_lossy().to_string() });
        }
    }
}

/// Store (packaged) apps such as ChatGPT have no shortcut file; Windows lists them in its
/// Apps folder. Slow-ish (PowerShell), so call it off the UI thread.
pub fn scan_store() -> Vec<AppEntry> {
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-StartApps | Where-Object { $_.AppID -like '*!*' } | ForEach-Object { $_.Name + [char]9 + $_.AppID }",
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(out) = cmd.output() else { return vec![] };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (name, id) = l.trim().split_once('\t')?;
            let id = id.trim();
            // Package family names and app ids are plain tokens; anything else is ignored.
            if name.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || "._-!".contains(c)) {
                return None;
            }
            Some(AppEntry { name: name.trim().to_string(), path: format!("shell:AppsFolder\\{id}") })
        })
        .collect()
}

pub fn scan() -> Vec<AppEntry> {
    let mut out = Vec::new();
    let roots = [
        std::env::var("ProgramData").ok().map(|p| PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs")),
        std::env::var("APPDATA").ok().map(|p| PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs")),
    ];
    for r in roots.into_iter().flatten() {
        walk(&r, &mut out, 0);
    }
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    out.push(AppEntry { name: "File Explorer".into(), path: format!(r"{windir}\explorer.exe") });
    out.sort_by_key(|a| a.name.to_lowercase());
    out.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    out
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub pins: Vec<String>,
    #[serde(default)]
    pub pins_initialized: bool,
    /// Dock slides away until the mouse touches the bottom edge.
    #[serde(default)]
    pub dock_autohide: bool,
    #[serde(default = "yes")]
    pub auto_tile: bool,
    #[serde(default)]
    pub hide_taskbar: bool,
    #[serde(default = "default_shell")]
    pub shell: String,
    #[serde(default = "default_font")]
    pub font_size: f32,
    /// Weather, headlines and what's due, on the left of the dock.
    #[serde(default = "yes")]
    pub day_widget: bool,
    /// Dock widgets the user removed ("terminal", "agents", ...).
    #[serde(default)]
    pub dock_hidden: Vec<String>,
    /// Apps opened lately, newest first.
    #[serde(default)]
    pub recent_apps: Vec<String>,
    /// Extra folders in the Files sidebar.
    #[serde(default)]
    pub files_places: Vec<String>,
    /// Weather for the day panel: "City" label and coordinates. None hides the weather.
    #[serde(default)]
    pub weather: Option<Place>,
    /// Headlines feed (RSS). Empty hides the headlines.
    #[serde(default = "default_feed")]
    pub news_feed: String,
    /// Optional schedule file (see README) for the day panel's due dates.
    #[serde(default)]
    pub schedule_file: Option<String>,
    /// What's behind the tiles: "aurora", "ember", "tide", "graphite", "picture" or "black".
    #[serde(default = "default_backdrop")]
    pub backdrop: String,
    /// The file for the "picture" backdrop.
    #[serde(default)]
    pub picture: Option<String>,
    /// How much of it comes through: "clear", "frosted", "dense" or "off".
    #[serde(default = "default_glass")]
    pub glass: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Place {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

fn default_feed() -> String {
    "https://feeds.bbci.co.uk/news/world/rss.xml".into()
}

fn default_backdrop() -> String {
    "aurora".into()
}

fn default_glass() -> String {
    "frosted".into()
}

fn yes() -> bool {
    true
}
/// WSL when a Linux distro is installed, otherwise PowerShell.
fn default_shell() -> String {
    if crate::wsl::installed() { "wsl".into() } else { "pwsh".into() }
}
fn default_font() -> f32 {
    14.0
}

/// Settings and layouts: %APPDATA%\HYPRGRPH\HYPRSHELL.
pub fn config_dir() -> Option<PathBuf> {
    std::env::var("APPDATA").ok().map(|p| PathBuf::from(p).join(r"HYPRGRPH\HYPRSHELL"))
}

fn config_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("config.json"))
}

/// Logs, caches and the control file: %LOCALAPPDATA%\HYPRGRPH\HYPRSHELL.
pub fn data_dir() -> Option<PathBuf> {
    std::env::var("LOCALAPPDATA").ok().map(|p| PathBuf::from(p).join(r"HYPRGRPH\HYPRSHELL"))
}

/// Earlier builds kept settings under HYPRGRPH\Shell. Copy them over once.
pub fn migrate_old_dirs() {
    let pairs = [("APPDATA", ["config.json", "layouts.json"].as_slice()), ("LOCALAPPDATA", ["shell.log"].as_slice())];
    for (var, files) in pairs {
        let Ok(base) = std::env::var(var) else { continue };
        let old = PathBuf::from(&base).join(r"HYPRGRPH\Shell");
        let new = PathBuf::from(&base).join(r"HYPRGRPH\HYPRSHELL");
        for f in files {
            let (o, n) = (old.join(f), new.join(f));
            if o.exists() && !n.exists() {
                let _ = std::fs::create_dir_all(&new);
                let _ = std::fs::copy(&o, &n);
            }
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            pins: vec![],
            pins_initialized: false,
            dock_autohide: false,
            auto_tile: true,
            hide_taskbar: false,
            shell: default_shell(),
            font_size: default_font(),
            day_widget: true,
            dock_hidden: vec![],
            recent_apps: vec![],
            files_places: vec![],
            weather: None,
            news_feed: default_feed(),
            schedule_file: None,
            backdrop: default_backdrop(),
            picture: None,
            glass: default_glass(),
        }
    }
}

impl Config {
    pub fn load() -> Config {
        config_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        // Test and showcase windows never touch the real settings.
        if crate::dev_flag("--test-window") {
            return;
        }
        if let Some(p) = config_path() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(s) = serde_json::to_string_pretty(self) {
                let _ = std::fs::write(p, s);
            }
        }
    }

    /// First run: pin a few common apps that are actually installed.
    pub fn seed_pins(&mut self, apps: &[AppEntry]) {
        if self.pins_initialized {
            return;
        }
        let wanted = ["File Explorer", "Google Chrome", "Microsoft Edge", "Firefox", "Visual Studio Code", "Spotify"];
        for w in wanted {
            let wl = w.to_lowercase();
            if let Some(a) = apps.iter().find(|a| a.name.to_lowercase().starts_with(&wl)) {
                if !self.pins.contains(&a.path) {
                    self.pins.push(a.path.clone());
                }
            }
        }
        self.pins_initialized = true;
        self.save();
    }

    pub fn toggle_pin(&mut self, path: &str) -> bool {
        let pinned = if let Some(i) = self.pins.iter().position(|p| p == path) {
            self.pins.remove(i);
            false
        } else {
            self.pins.push(path.to_string());
            true
        };
        self.save();
        pinned
    }
}

//! Shell processes behind terminal tiles (ConPTY via portable-pty).

use anyhow::{Context as _, Result};
use parking_lot::Mutex;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::sync::Arc;

pub struct Pty {
    pub master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    child: Option<Box<dyn Child + Send + Sync>>,
}

impl Pty {
    /// The pseudoconsole and the shell, for an owner that manages them itself (the host).
    pub fn into_parts(mut self) -> (Arc<Mutex<Box<dyn MasterPty + Send>>>, Box<dyn Child + Send + Sync>) {
        (self.master.clone(), self.child.take().expect("child"))
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if let Some(c) = self.child.as_mut() {
            let _ = c.kill();
        }
    }
}

pub struct Spawned {
    pub pty: Pty,
    pub writer: Box<dyn Write + Send>,
    pub reader: Box<dyn Read + Send>,
}

/// The command a new terminal runs. `HG_SHELL` overrides it (space separated).
pub fn command_for(choice: &str) -> Vec<String> {
    if std::env::var("HG_SHELL").is_ok() {
        return default_command();
    }
    match choice {
        "pwsh" => {
            // The detached host can have a different PATH from the desktop client.
            let exe = std::env::var_os("PATH")
                .and_then(|paths| {
                    std::env::split_paths(&paths)
                        .filter(|dir| dir.is_absolute())
                        .map(|dir| dir.join("pwsh.exe"))
                        .find(|path| path.is_file())
                })
                .or_else(|| std::env::var_os("SystemRoot").map(|root| {
                    std::path::PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
                }))
                .unwrap_or_else(|| "powershell.exe".into());
            vec![exe.to_string_lossy().into_owned(), "-NoLogo".into()]
        }
        "cmd" => vec!["cmd.exe".into()],
        _ => default_command(),
    }
}

pub fn default_command() -> Vec<String> {
    if let Ok(s) = std::env::var("HG_SHELL") {
        let v: Vec<String> = s.split_whitespace().map(String::from).collect();
        if !v.is_empty() {
            return v;
        }
    }
    vec!["wsl.exe".into(), "--cd".into(), "~".into()]
}

pub fn spawn(argv: &[String], cols: u16, rows: u16, env: &std::collections::HashMap<String, String>) -> Result<Spawned> {
    let pair = native_pty_system()
        .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
        .context("open pty")?;
    let mut cmd = CommandBuilder::new(&argv[0]);
    cmd.args(&argv[1..]);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    // Carry COLORTERM across into WSL so Linux apps use 24-bit color.
    let wslenv = std::env::var("WSLENV").unwrap_or_default();
    let mut wslenv = if wslenv.is_empty() { "COLORTERM/u".to_string() } else { format!("{wslenv}:COLORTERM/u") };
    // Showcase terminals get a neutral prompt.
    if cfg!(debug_assertions) {
        if let Ok(ps1) = std::env::var("HG_PS1") {
            cmd.env("PS1", ps1);
            wslenv.push_str(":PS1/u");
        }
    }
    for (k, v) in env {
        cmd.env(k, v);
        if k != "WSLENV" {
            wslenv.push_str(&format!(":{k}/u"));
        }
    }
    cmd.env("WSLENV", wslenv);
    if let Ok(home) = std::env::var("USERPROFILE") {
        cmd.cwd(home);
    }
    let child = pair.slave.spawn_command(cmd).with_context(|| format!("spawn {}", argv[0]))?;
    drop(pair.slave);
    crate::sys::bind_terminal_processes(child.process_id());
    let writer = pair.master.take_writer().context("pty writer")?;
    let reader = pair.master.try_clone_reader().context("pty reader")?;
    Ok(Spawned {
        pty: Pty { master: Arc::new(Mutex::new(pair.master)), child: Some(child) },
        writer,
        reader,
    })
}

pub fn resize(master: &Arc<Mutex<Box<dyn MasterPty + Send>>>, cols: usize, rows: usize) {
    let _ = master.lock().resize(PtySize {
        rows: rows.max(1) as u16,
        cols: cols.max(1) as u16,
        pixel_width: 0,
        pixel_height: 0,
    });
}

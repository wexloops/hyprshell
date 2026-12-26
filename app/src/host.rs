//! Terminal sessions that outlive the shell window.
//!
//! `hyprshell host` is a small headless process that owns every terminal: the ConPTY, the shell
//! inside it, and the last few MB of what it printed. The shell window is only a client. Closing
//! it (or a crash) leaves the sessions running; the next start reattaches them as tiles.
//!
//! The host runs from its own copy of the exe (so rebuilding or upgrading never hits a locked
//! file) and exits by itself once it has had no sessions and no clients for a while. Shells and
//! their console hosts sit in a kill-on-close job owned by the host, so if the host itself dies
//! they go with it instead of spinning forever as orphans.
//!
//! Wire: TCP on 127.0.0.1, token from a per-user file (same model as `control`). Each connection
//! opens with one JSON line `{token, op, ...}`. Ops: ping, list, new, claim, kill, kill_all, attach.
//! `attach` answers one JSON line `{ok, replay: N}`, then N bytes of saved output, then the live
//! output. The client sends frames: `i` u32le-length bytes (input) or `r` u16le cols u16le rows.

use anyhow::{Context as _, Result, anyhow};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// Bumped when the wire changes incompatibly.
pub const PROTOCOL: u64 = 1;
/// Output kept per session for reattaching.
const RING: usize = 4 << 20;
/// Keep compatibility with existing hosts, which disconnect on oversized frames.
const MAX_INPUT_FRAME: usize = 16 << 20;
/// With no sessions and no clients for this long, the host quits.
const IDLE_EXIT: Duration = Duration::from_secs(20);

fn is_test() -> bool {
    crate::dev_flag("--test-window") || std::env::args().any(|a| a == "--test-host") || std::env::var("HYPRSHELL_HOST").is_ok_and(|v| v == "test")
}

fn info_path(test: bool) -> Option<PathBuf> {
    crate::apps::data_dir().map(|d| d.join(if test { "host-test.json" } else { "host.json" }))
}

// ======================================================================= server

struct Session {
    id: u64,
    argv: Vec<String>,
    created: SystemTime,
    spare: Mutex<bool>,
    size: Mutex<(u16, u16)>,
    master: Mutex<Option<Arc<Mutex<Box<dyn portable_pty::MasterPty + Send>>>>>,
    writer: Mutex<Box<dyn Write + Send>>,
    ring: Mutex<VecDeque<u8>>,
    modes: Mutex<Modes>,
    clients: Mutex<Vec<TcpStream>>,
    killer: Mutex<Box<dyn portable_pty::ChildKiller + Send + Sync>>,
}

#[derive(Default)]
struct Host {
    sessions: Mutex<HashMap<u64, Arc<Session>>>,
    next: AtomicU64,
    /// Open connections of any kind (attach streams keep the host alive).
    conns: AtomicU64,
    last_busy: Mutex<Option<Instant>>,
}

impl Host {
    fn touch(&self) {
        *self.last_busy.lock() = Some(Instant::now());
    }
}

/// `hyprshell host [--test-host]`: run until idle. Never returns early on its own errors silently:
/// failures go to host.log in the data folder.
pub fn serve_main() {
    let test = is_test();
    if !host_lock(test) {
        return; // another host already runs
    }
    if let Err(e) = run_server(test) {
        log(&format!("host stopped: {e:#}"));
    }
    if let Some(p) = info_path(test) {
        // Only remove our own file.
        if read_info(test).is_some_and(|i| i.pid == std::process::id()) {
            let _ = std::fs::remove_file(p);
        }
    }
}

pub(crate) fn log(msg: &str) {
    if let Some(d) = crate::apps::data_dir() {
        let p = d.join("host.log");
        if std::fs::metadata(&p).is_ok_and(|m| m.len() > 1 << 20) {
            let _ = std::fs::remove_file(&p);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "{} {msg}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
        }
    }
}

#[cfg(windows)]
fn host_lock(test: bool) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = if test { "Local\\HYPRGRPH.HYPRSHELL.host-test\0" } else { "Local\\HYPRGRPH.HYPRSHELL.host\0" };
    let name: Vec<u16> = name.encode_utf16().collect();
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        !h.is_null() && GetLastError() != ERROR_ALREADY_EXISTS
    }
}

#[cfg(not(windows))]
fn host_lock(_: bool) -> bool {
    true
}

fn run_server(test: bool) -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("bind")?;
    let port = listener.local_addr()?.port();
    let tok = crate::control::token().ok_or_else(|| anyhow!("no random source"))?;
    let path = info_path(test).ok_or_else(|| anyhow!("no data folder"))?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    crate::sys::write_private(&path, &json!({ "port": port, "token": tok, "pid": std::process::id(), "protocol": PROTOCOL }).to_string())?;
    log(&format!("host up on {port} (pid {}, test {test})", std::process::id()));

    let host = Arc::new(Host { next: AtomicU64::new(1), ..Default::default() });
    host.touch();
    {
        let host = host.clone();
        std::thread::Builder::new().name("hg-host-idle".into()).spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let busy = !host.sessions.lock().is_empty() || host.conns.load(Ordering::SeqCst) > 0;
                if busy {
                    host.touch();
                } else if host.last_busy.lock().is_some_and(|t| t.elapsed() > IDLE_EXIT) {
                    log("idle, exiting");
                    if let Some(p) = info_path(test) {
                        let _ = std::fs::remove_file(p);
                    }
                    std::process::exit(0);
                }
            }
        })?;
    }
    for conn in listener.incoming().flatten() {
        let host = host.clone();
        let tok = tok.clone();
        std::thread::spawn(move || {
            host.conns.fetch_add(1, Ordering::SeqCst);
            if let Err(e) = handle(&host, conn, &tok) {
                log(&format!("connection: {e:#}"));
            }
            host.conns.fetch_sub(1, Ordering::SeqCst);
            host.touch();
        });
    }
    Ok(())
}

fn handle(host: &Arc<Host>, conn: TcpStream, tok: &str) -> Result<()> {
    let _ = conn.set_nodelay(true);
    let mut out = conn.try_clone()?;
    let mut rd = BufReader::new(conn);
    let mut line = String::new();
    // The first line has to arrive promptly; attach streams then run without a timeout.
    rd.get_ref().set_read_timeout(Some(Duration::from_secs(10)))?;
    rd.by_ref().take(1 << 20).read_line(&mut line)?;
    rd.get_ref().set_read_timeout(None)?;
    let req: Value = serde_json::from_str(&line).context("bad request")?;
    if !req.get("token").and_then(|t| t.as_str()).is_some_and(|t| crate::control::same(t, tok)) {
        writeln!(out, "{}", json!({ "ok": false, "error": "bad token" }))?;
        return Ok(());
    }
    let op = req.get("op").and_then(|o| o.as_str()).unwrap_or("");
    let id = req.get("id").and_then(|i| i.as_u64()).unwrap_or(0);
    let get = |id: u64| host.sessions.lock().get(&id).cloned();
    let reply = match op {
        "ping" => json!({ "ok": true, "protocol": PROTOCOL, "pid": std::process::id() }),
        "list" => {
            let mut v: Vec<Value> = host
                .sessions
                .lock()
                .values()
                .map(|s| {
                    let created = s.created.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    json!({ "id": s.id, "argv": s.argv, "spare": *s.spare.lock(), "created": created, "clients": s.clients.lock().len() })
                })
                .collect();
            v.sort_by_key(|s| s["id"].as_u64());
            json!({ "ok": true, "sessions": v })
        }
        "new" => {
            let argv: Vec<String> = req.get("argv").and_then(|a| serde_json::from_value(a.clone()).ok()).unwrap_or_default();
            let cols = req.get("cols").and_then(|c| c.as_u64()).unwrap_or(120) as u16;
            let rows = req.get("rows").and_then(|c| c.as_u64()).unwrap_or(40) as u16;
            let spare = req.get("spare").and_then(|c| c.as_bool()).unwrap_or(false);
            let env: HashMap<String, String> = req.get("env").and_then(|e| serde_json::from_value(e.clone()).ok()).unwrap_or_default();
            match new_session(host, argv, cols, rows, spare, env) {
                Ok(id) => json!({ "ok": true, "id": id }),
                Err(e) => json!({ "ok": false, "error": format!("{e:#}") }),
            }
        }
        "claim" => match get(id) {
            Some(s) => {
                *s.spare.lock() = false;
                json!({ "ok": true })
            }
            None => json!({ "ok": false, "error": "no such session" }),
        },
        "kill" => match get(id) {
            Some(s) => {
                let _ = s.killer.lock().kill();
                json!({ "ok": true })
            }
            None => json!({ "ok": true }),
        },
        "kill_all" => {
            let all: Vec<Arc<Session>> = host.sessions.lock().values().cloned().collect();
            for s in &all {
                let _ = s.killer.lock().kill();
            }
            json!({ "ok": true, "killed": all.len() })
        }
        "attach" => {
            let Some(s) = get(id) else {
                writeln!(out, "{}", json!({ "ok": false, "error": "no such session" }))?;
                return Ok(());
            };
            return attach(s, rd, out);
        }
        _ => json!({ "ok": false, "error": format!("unknown op {op:?}") }),
    };
    writeln!(out, "{reply}")?;
    Ok(())
}

fn new_session(host: &Arc<Host>, argv: Vec<String>, cols: u16, rows: u16, spare: bool, env: HashMap<String, String>) -> Result<u64> {
    if argv.is_empty() {
        return Err(anyhow!("empty command"));
    }
    let sp = crate::pty::spawn(&argv, cols.max(2), rows.max(2), &env)?;
    let id = host.next.fetch_add(1, Ordering::SeqCst);
    let crate::pty::Spawned { pty, writer, mut reader } = sp;
    let (master, mut child) = pty.into_parts();
    let killer = child.clone_killer();
    let s = Arc::new(Session {
        id,
        argv,
        created: SystemTime::now(),
        spare: Mutex::new(spare),
        size: Mutex::new((cols, rows)),
        master: Mutex::new(Some(master)),
        writer: Mutex::new(writer),
        ring: Mutex::new(VecDeque::with_capacity(64 << 10)),
        clients: Mutex::new(Vec::new()),
        killer: Mutex::new(killer),
        modes: Mutex::new(Modes::default()),
    });
    host.sessions.lock().insert(id, s.clone());

    // Output pump: into the ring and out to every attached client.
    {
        let s = s.clone();
        std::thread::Builder::new().name(format!("hg-sess-{id}-out")).spawn(move || {
            let mut buf = vec![0u8; 64 << 10];
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let chunk = &buf[..n];
                // ConPTY asks for the cursor position at startup and waits for the answer. With
                // nobody attached (a spare, or the window is closed) the host answers.
                let mut clients = s.clients.lock();
                if clients.is_empty() && contains(chunk, b"\x1b[6n") {
                    let _ = s.writer.lock().write_all(b"\x1b[1;1R");
                }
                {
                    let mut modes = s.modes.lock();
                    modes.feed(chunk);
                    modes.trimmed |= push_ring(&mut s.ring.lock(), chunk);
                }
                clients.retain_mut(|c| c.write_all(chunk).is_ok());
            }
            // Session over: end every client stream so their tiles close.
            for c in s.clients.lock().drain(..) {
                let _ = c.shutdown(std::net::Shutdown::Both);
            }
        })?;
    }
    // Reaper: when the shell exits, close the pseudoconsole so the pump sees end of output.
    {
        let host = host.clone();
        let s = s.clone();
        std::thread::Builder::new().name(format!("hg-sess-{id}-wait")).spawn(move || {
            let _ = child.wait();
            std::thread::sleep(Duration::from_millis(150)); // let the last output drain
            drop(s.master.lock().take());
            host.sessions.lock().remove(&s.id);
            host.touch();
        })?;
    }
    Ok(id)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Append and keep the newest RING bytes, trimming at a line start so a replay never begins in
/// the middle of an escape sequence (as far as that's possible to know).
fn push_ring(ring: &mut VecDeque<u8>, chunk: &[u8]) -> bool {
    ring.extend(chunk);
    let over = ring.len() > RING;
    if over {
        let mut cut = ring.len() - RING;
        // Look a little further for a newline to cut after.
        let limit = (cut + 4096).min(ring.len());
        if let Some(nl) = (cut..limit).find(|&i| ring[i] == b'\n') {
            cut = nl + 1;
        }
        ring.drain(..cut);
    }
    over
}

/// Terminal modes a program switched on (alternate screen, bracketed paste, mouse reporting,
/// application cursor keys, hidden cursor). Once the saved output has lost its beginning, the
/// sequences that set them are gone too; a replay then starts by restoring them, so a paste into
/// a reattached editor is still one paste and a full-screen program still draws on its own screen.
#[derive(Default)]
struct Modes {
    on: std::collections::BTreeSet<u16>,
    cursor_hidden: bool,
    /// The saved output no longer starts at the session's first byte.
    trimmed: bool,
    /// Parser position inside `ESC [ ? params h|l`, kept across chunks.
    state: u8,
    params: Vec<u8>,
}

impl Modes {
    const TRACKED: [u16; 11] = [1, 47, 1000, 1002, 1003, 1004, 1005, 1006, 1047, 1049, 2004];

    fn feed(&mut self, chunk: &[u8]) {
        for &b in chunk {
            self.state = match (self.state, b) {
                (_, 0x1b) => 1,
                (1, b'[') => 2,
                // Full reset.
                (1, b'c') => {
                    self.on.clear();
                    self.cursor_hidden = false;
                    0
                }
                (2, b'?') => {
                    self.params.clear();
                    3
                }
                (3, b'0'..=b'9' | b';') if self.params.len() < 48 => {
                    self.params.push(b);
                    3
                }
                (3, b'h' | b'l') => {
                    let set = b == b'h';
                    for m in self.params.split(|c| *c == b';').filter_map(|p| std::str::from_utf8(p).ok()?.parse::<u16>().ok()) {
                        if m == 25 {
                            self.cursor_hidden = !set;
                        } else if Self::TRACKED.contains(&m) {
                            if set {
                                self.on.insert(m);
                            } else {
                                self.on.remove(&m);
                            }
                        }
                    }
                    0
                }
                _ => 0,
            };
        }
    }

    /// What to send before a replay that lost its beginning.
    fn prefix(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if !self.trimmed {
            return out;
        }
        // Screen switches first, so everything after lands on the right screen.
        let screens = [1049u16, 1047, 47];
        for m in screens.iter().filter(|m| self.on.contains(m)).chain(self.on.iter().filter(|m| !screens.contains(m))) {
            out.extend_from_slice(format!("\x1b[?{m}h").as_bytes());
        }
        if self.cursor_hidden {
            out.extend_from_slice(b"\x1b[?25l");
        }
        out
    }
}

fn attach(s: Arc<Session>, mut rd: BufReader<TcpStream>, mut out: TcpStream) -> Result<()> {
    // Snapshot the ring and join the live stream under the clients lock, so no byte is lost or
    // sent twice between the two.
    {
        let mut clients = s.clients.lock();
        let prefix = s.modes.lock().prefix();
        let ring = s.ring.lock();
        let (a, b) = ring.as_slices();
        let (cols, rows) = *s.size.lock();
        writeln!(out, "{}", json!({ "ok": true, "replay": prefix.len() + a.len() + b.len(), "cols": cols, "rows": rows }))?;
        out.write_all(&prefix)?;
        out.write_all(a)?;
        out.write_all(b)?;
        drop(ring);
        let live = out.try_clone()?;
        // A client that stops reading must not stall the shell behind it.
        live.set_write_timeout(Some(Duration::from_secs(5)))?;
        clients.push(live);
    }
    // Input frames until the client goes away.
    loop {
        let mut tag = [0u8; 1];
        if rd.read_exact(&mut tag).is_err() {
            break;
        }
        match tag[0] {
            b'i' => {
                let mut len = [0u8; 4];
                rd.read_exact(&mut len)?;
                let len = u32::from_le_bytes(len) as usize;
                if len > MAX_INPUT_FRAME {
                    break;
                }
                let mut data = vec![0u8; len];
                rd.read_exact(&mut data)?;
                let mut w = s.writer.lock();
                w.write_all(&data)?;
                let _ = w.flush();
            }
            b'r' => {
                let mut b = [0u8; 4];
                rd.read_exact(&mut b)?;
                let cols = u16::from_le_bytes([b[0], b[1]]).max(2);
                let rows = u16::from_le_bytes([b[2], b[3]]).max(2);
                *s.size.lock() = (cols, rows);
                if let Some(m) = s.master.lock().as_ref() {
                    let _ = m.lock().resize(portable_pty::PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
                }
            }
            _ => break,
        }
    }
    // Drop this client's live stream.
    let me = out.peer_addr().ok();
    s.clients.lock().retain(|c| c.peer_addr().ok() != me);
    Ok(())
}

// ======================================================================= client

#[derive(Clone, Debug)]
struct Info {
    port: u16,
    token: String,
    /// The host's process id (so only its own info file gets removed).
    pid: u32,
}

fn read_info(test: bool) -> Option<Info> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(info_path(test)?).ok()?).ok()?;
    Some(Info {
        port: v.get("port")?.as_u64()? as u16,
        token: v.get("token")?.as_str()?.to_string(),
        pid: v.get("pid").and_then(|p| p.as_u64()).unwrap_or(0) as u32,
    })
}

/// Handle on the session host; cheap to clone.
#[derive(Clone)]
pub struct Client {
    info: Info,
}

impl Client {
    fn connect(&self) -> Result<TcpStream> {
        let s = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.info.port).into(), Duration::from_secs(2))?;
        let _ = s.set_nodelay(true);
        Ok(s)
    }

    fn call(&self, mut req: Value) -> Result<Value> {
        req["token"] = json!(self.info.token);
        let mut s = self.connect()?;
        s.set_read_timeout(Some(Duration::from_secs(20)))?;
        writeln!(s, "{req}")?;
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line)?;
        let v: Value = serde_json::from_str(&line).context("host reply")?;
        if v.get("ok").and_then(|o| o.as_bool()) != Some(true) {
            return Err(anyhow!("{}", v.get("error").and_then(|e| e.as_str()).unwrap_or("host error")));
        }
        Ok(v)
    }

    /// Find the running host or start one. Blocking (up to ~20 s on a cold start while the
    /// antivirus looks at the copied exe); call it off the UI thread when possible.
    pub fn ensure() -> Result<Client> {
        let test = is_test();
        if let Some(c) = Self::existing(test) {
            return Ok(c);
        }
        spawn_host(test)?;
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(60));
            if let Some(c) = Self::existing(test) {
                return Ok(c);
            }
        }
        Err(anyhow!("the terminal host didn't start (see host.log)"))
    }

    /// The host if it's already running (a quick local ping), without starting one.
    pub fn running() -> Option<Client> {
        Self::existing(is_test())
    }

    fn existing(test: bool) -> Option<Client> {
        let c = Client { info: read_info(test)? };
        c.call(json!({ "op": "ping" })).ok().map(|_| c)
    }

    pub fn list(&self) -> Result<Vec<SessionInfo>> {
        let v = self.call(json!({ "op": "list" }))?;
        Ok(v["sessions"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| {
                        Some(SessionInfo {
                            id: s["id"].as_u64()?,
                            argv: serde_json::from_value(s["argv"].clone()).unwrap_or_default(),
                            spare: s["spare"].as_bool().unwrap_or(false),
                            clients: s["clients"].as_u64().unwrap_or(0) as usize,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    pub fn new_session(&self, argv: &[String], cols: u16, rows: u16, spare: bool, env: &HashMap<String, String>) -> Result<u64> {
        let v = self.call(json!({ "op": "new", "argv": argv, "cols": cols, "rows": rows, "spare": spare, "env": env }))?;
        v["id"].as_u64().ok_or_else(|| anyhow!("host gave no id"))
    }

    pub fn claim(&self, id: u64) -> Result<()> {
        self.call(json!({ "op": "claim", "id": id })).map(|_| ())
    }

    pub fn kill(&self, id: u64) -> Result<()> {
        self.call(json!({ "op": "kill", "id": id })).map(|_| ())
    }

    pub fn kill_all(&self) -> Result<usize> {
        Ok(self.call(json!({ "op": "kill_all" }))?["killed"].as_u64().unwrap_or(0) as usize)
    }

    /// Join a session: saved output to replay, then a live reader, a writer for input, and a
    /// handle for resizing.
    pub fn attach(&self, id: u64) -> Result<Attached> {
        let mut s = self.connect()?;
        writeln!(s, "{}", json!({ "token": self.info.token, "op": "attach", "id": id }))?;
        // Read the header byte by byte: a BufReader would swallow the start of the replay.
        let mut header = Vec::new();
        let mut b = [0u8; 1];
        s.set_read_timeout(Some(Duration::from_secs(10)))?;
        loop {
            s.read_exact(&mut b)?;
            if b[0] == b'\n' {
                break;
            }
            header.push(b[0]);
            if header.len() > 4096 {
                return Err(anyhow!("bad attach header"));
            }
        }
        let v: Value = serde_json::from_slice(&header)?;
        if v.get("ok").and_then(|o| o.as_bool()) != Some(true) {
            return Err(anyhow!("{}", v.get("error").and_then(|e| e.as_str()).unwrap_or("attach failed")));
        }
        let n = v["replay"].as_u64().unwrap_or(0) as usize;
        let mut replay = vec![0u8; n];
        s.read_exact(&mut replay)?;
        s.set_read_timeout(None)?;
        let w = Arc::new(Mutex::new(s.try_clone()?));
        // The size the session's output was laid out for (absent from an older host).
        let size = match (v["cols"].as_u64(), v["rows"].as_u64()) {
            (Some(c), Some(r)) if c >= 2 && r >= 2 => Some((c as usize, r as usize)),
            _ => None,
        };
        Ok(Attached { replay, size, reader: s, input: Input(w.clone()), resizer: Resizer(w) })
    }
}

pub struct SessionInfo {
    pub id: u64,
    pub argv: Vec<String>,
    pub spare: bool,
    pub clients: usize,
}

pub struct Attached {
    pub replay: Vec<u8>,
    pub size: Option<(usize, usize)>,
    pub reader: TcpStream,
    pub input: Input,
    pub resizer: Resizer,
}

/// Terminal input, framed for the host.
pub struct Input(Arc<Mutex<TcpStream>>);

fn write_input(out: &mut impl Write, buf: &[u8]) -> std::io::Result<usize> {
    // Bound both the host's read allocation and the temporary buffer for large pastes.
    let mut frame = Vec::with_capacity(buf.len().min(64 * 1024) + 5);
    for chunk in buf.chunks(64 * 1024) {
        frame.clear();
        frame.push(b'i');
        frame.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
        frame.extend_from_slice(chunk);
        out.write_all(&frame)?;
    }
    Ok(buf.len())
}

impl Write for Input {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        write_input(&mut *self.0.lock(), buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Clone)]
pub struct Resizer(Arc<Mutex<TcpStream>>);

impl Resizer {
    pub fn resize(&self, cols: usize, rows: usize) {
        let mut f = vec![b'r'];
        f.extend_from_slice(&(cols.clamp(2, 4000) as u16).to_le_bytes());
        f.extend_from_slice(&(rows.clamp(2, 2000) as u16).to_le_bytes());
        let _ = self.0.lock().write_all(&f);
    }
}

/// Start `hyprshell host` from a private copy of this exe, outside any job we're in.
#[cfg(windows)]
fn spawn_host(test: bool) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe()?;
    let copy = host_copy(&exe).unwrap_or(exe);
    let make = |flags: u32| {
        let mut c = std::process::Command::new(&copy);
        c.arg("host");
        if test {
            c.arg("--test-host");
        }
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        c.creation_flags(flags);
        c
    };
    const DETACHED: u32 = 0x0000_0008;
    const NEW_GROUP: u32 = 0x0000_0200;
    const NO_WINDOW: u32 = 0x0800_0000;
    const BREAKAWAY: u32 = 0x0100_0000;
    // The host lives long: it must not hold on to whatever our standard handles are (a log file a
    // script redirected, the pipes of the terminal that started us).
    unsafe {
        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
        for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let h = GetStdHandle(which);
            if !h.is_null() && h as isize != -1 {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
    // Breaking away from a job we were started in can be refused; then start it plainly.
    match make(DETACHED | NEW_GROUP | NO_WINDOW | BREAKAWAY).spawn() {
        Ok(_) => Ok(()),
        Err(_) => make(DETACHED | NEW_GROUP | NO_WINDOW).spawn().map(|_| ()).context("start terminal host"),
    }
}

#[cfg(not(windows))]
fn spawn_host(_: bool) -> Result<()> {
    Err(anyhow!("the terminal host needs Windows"))
}

/// %LOCALAPPDATA%\HYPRGRPH\HYPRSHELL\host\hyprshell-<size>-<mtime>.exe, made once per build.
/// Old copies that aren't running are cleaned up.
fn host_copy(exe: &std::path::Path) -> Option<PathBuf> {
    let meta = std::fs::metadata(exe).ok()?;
    let stamp = meta.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    let dir = crate::apps::data_dir()?.join("host");
    std::fs::create_dir_all(&dir).ok()?;
    let name = format!("hyprshell-{}-{stamp}.exe", meta.len());
    let dst = dir.join(&name);
    if !dst.exists() {
        let tmp = dir.join(format!("{name}.part"));
        std::fs::copy(exe, &tmp).ok()?;
        std::fs::rename(&tmp, &dst).ok()?;
    }
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy() != name {
                let _ = std::fs::remove_file(e.path()); // fails while that copy runs, which is fine
            }
        }
    }
    Some(dst)
}

#[cfg(test)]
mod tests {
    use super::{MAX_INPUT_FRAME, Modes, RING, push_ring, write_input};
    use std::collections::VecDeque;

    #[test]
    fn paste_larger_than_host_limit_preserves_bytes_and_following_input() {
        let mut input = vec![b'x'; MAX_INPUT_FRAME + 1];
        input[65535..65538].copy_from_slice("雪".as_bytes());
        let mut wire = Vec::new();
        assert_eq!(write_input(&mut wire, &input).unwrap(), input.len());
        write_input(&mut wire, b"\r").unwrap();
        input.push(b'\r');
        let mut rest = wire.as_slice();
        let mut offset = 0;
        while !rest.is_empty() {
            assert_eq!(rest[0], b'i');
            let n = u32::from_le_bytes(rest[1..5].try_into().unwrap()) as usize;
            assert!((1..=MAX_INPUT_FRAME).contains(&n));
            assert_eq!(&rest[5..5 + n], &input[offset..offset + n]);
            rest = &rest[5 + n..];
            offset += n;
        }
        assert_eq!(offset, input.len());
    }

    #[test]
    fn ring_keeps_newest_and_cuts_at_lines() {
        let mut r = VecDeque::new();
        let line = b"0123456789abcde\n";
        for _ in 0..(RING / line.len() + 100) {
            push_ring(&mut r, line);
        }
        assert!(r.len() <= RING);
        assert_eq!(r[0], b'0');
        assert_eq!(*r.back().unwrap(), b'\n');
    }

    #[test]
    fn modes_survive_a_trimmed_ring() {
        let mut m = Modes::default();
        // Split across chunks, several modes in one sequence, one switched back off.
        m.feed(b"hello\x1b[?10");
        m.feed(b"49h\x1b[?2004;1h\x1b[?25l text \x1b[?1l\x1b[?1000h\x1b[?1006h\x1b[31m");
        assert!(m.prefix().is_empty(), "nothing to restore while the output is complete");
        m.trimmed = true;
        let p = String::from_utf8(m.prefix()).unwrap();
        assert!(p.starts_with("\x1b[?1049h"), "{p:?}");
        assert!(p.contains("\x1b[?2004h") && p.contains("\x1b[?1000h") && p.contains("\x1b[?1006h"));
        assert!(!p.contains("[?1h"));
        assert!(p.ends_with("\x1b[?25l"));
        // Leaving the alternate screen and a full reset clear what they should.
        m.feed(b"\x1b[?1049l\x1b[?25h");
        assert!(!String::from_utf8(m.prefix()).unwrap().contains("1049"));
        m.feed(b"\x1bc");
        assert!(m.prefix().is_empty());
    }
}

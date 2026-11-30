//! Media plumbing shared by the Viewfinder and Media Browser tiles: path mapping from
//! WSL, file kinds, a background thumbnail worker (images via `image`, video via ffmpeg),
//! and the Viewfinder history feed.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    Other,
}

pub fn kind_of(p: &Path) -> MediaKind {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" => MediaKind::Image,
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" => MediaKind::Video,
        "wav" | "mp3" | "flac" | "aif" | "aiff" | "ogg" | "m4a" => MediaKind::Audio,
        _ => MediaKind::Other,
    }
}

/// Linux path from WSL (as logged by agents) to a path Windows can open.
pub fn to_windows_path(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("/mnt/") {
        let mut it = rest.splitn(2, '/');
        let drive = it.next().unwrap_or("c");
        let tail = it.next().unwrap_or("");
        if drive.len() == 1 {
            return PathBuf::from(format!("{}:\\{}", drive.to_uppercase(), tail.replace('/', "\\")));
        }
    }
    if p.starts_with('/') {
        if let Some(u) = crate::wsl::unc(p) {
            return u;
        }
    }
    PathBuf::from(p)
}

/// The Linux home folder as Windows sees it, once WSL has been found.
pub fn wsl_home() -> Option<PathBuf> {
    crate::wsl::home_unc()
}

// ---------------------------------------------------------------- ffmpeg

#[cfg(windows)]
fn no_window(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: never flash a console
}
#[cfg(not(windows))]
fn no_window(_: &mut std::process::Command) {}

fn find_tool(name: &str) -> Option<PathBuf> {
    let exe = format!("{name}.exe");
    if let Ok(path) = std::env::var("PATH") {
        for d in std::env::split_paths(&path) {
            let c = d.join(&exe);
            if c.exists() {
                return Some(c);
            }
        }
    }
    // winget installs often aren't on the PATH this process inherited.
    let pk = PathBuf::from(std::env::var("LOCALAPPDATA").ok()?).join(r"Microsoft\WinGet\Packages");
    for e in std::fs::read_dir(&pk).ok()?.flatten() {
        if !e.file_name().to_string_lossy().to_lowercase().contains("ffmpeg") {
            continue;
        }
        for sub in std::fs::read_dir(e.path()).ok()?.flatten() {
            let c = sub.path().join("bin").join(&exe);
            if c.exists() {
                return Some(c);
            }
        }
    }
    None
}

struct Probe {
    duration: Option<f32>,
    dims: Option<(u32, u32)>,
    codec: Option<String>,
    fps: Option<f32>,
}

fn probe(ffprobe: &Path, input: &Path) -> Probe {
    let mut c = std::process::Command::new(ffprobe);
    c.args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height,codec_name,r_frame_rate:format=duration",
        "-of",
        "default=nw=1",
    ])
    .arg(input);
    no_window(&mut c);
    let mut p = Probe { duration: None, dims: None, codec: None, fps: None };
    let Ok(out) = c.output() else { return p };
    let (mut w, mut h) = (None, None);
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k {
            "width" => w = v.parse().ok(),
            "height" => h = v.parse().ok(),
            "codec_name" => p.codec = Some(v.to_uppercase()),
            "duration" => p.duration = v.parse().ok(),
            "r_frame_rate" => {
                if let Some((a, b)) = v.split_once('/') {
                    let (a, b): (f32, f32) = (a.parse().unwrap_or(0.0), b.parse().unwrap_or(1.0));
                    if b > 0.0 && a > 0.0 {
                        p.fps = Some(a / b);
                    }
                }
            }
            _ => {}
        }
    }
    p.dims = w.zip(h);
    p
}

#[allow(dead_code)]
fn duration_secs(ffprobe: &Path, input: &Path) -> Option<f32> {
    let mut c = std::process::Command::new(ffprobe);
    c.args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(input);
    no_window(&mut c);
    let out = c.output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

// ---------------------------------------------------------------- thumbnails

pub const STRIP_FRAMES: u32 = 12;

#[derive(Clone, Debug, Default)]
pub struct Thumb {
    /// Still image to show (poster frame for video, waveform for audio).
    pub poster: PathBuf,
    /// For video: a horizontal strip of STRIP_FRAMES frames, for scrubbing.
    pub strip: Option<PathBuf>,
    /// Width / height of one frame.
    pub aspect: f32,
    /// Source pixel size, when known.
    pub dims: Option<(u32, u32)>,
    pub duration: Option<f32>,
    pub codec: Option<String>,
    pub fps: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Size {
    Small,
    Large,
}

pub type ThumbKey = (PathBuf, Size);

/// What a file looked like when its thumbnail was made: modified time and length.
type Stamp = (Option<SystemTime>, u64);

fn stamp_of(p: &Path) -> Stamp {
    match std::fs::metadata(p) {
        Ok(m) => (m.modified().ok(), m.len()),
        Err(_) => (None, 0),
    }
}

struct Slot {
    thumb: Option<Thumb>,
    stamp: Stamp,
    /// Failed attempts in a row on this version of the file.
    tries: u8,
    /// When the UI last asked a worker to look at the file again.
    asked: std::time::Instant,
}

/// Attempts before a file is declared unpreviewable (until it changes).
const MAX_TRIES: u8 = 4;

pub struct Thumbs {
    ready: Arc<Mutex<HashMap<ThumbKey, Slot>>>,
    tx: mpsc::Sender<ThumbKey>,
    requested: Arc<Mutex<std::collections::HashSet<ThumbKey>>>,
    /// Bumped whenever a thumbnail lands, so the UI knows to redraw.
    pub version: Arc<std::sync::atomic::AtomicU64>,
}

/// A file an agent is still writing gives a broken picture. Wait until it has been quiet for
/// a moment (a few seconds at most), then say what it looks like now.
fn settle(p: &Path) -> Stamp {
    let mut s = stamp_of(p);
    for _ in 0..12 {
        let fresh = s.0.and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|d| d < Duration::from_millis(1200));
        if !fresh {
            break;
        }
        std::thread::sleep(Duration::from_millis(400));
        s = stamp_of(p);
    }
    s
}

fn cache_dir() -> PathBuf {
    crate::apps::data_dir().unwrap_or_else(std::env::temp_dir).join("thumbs")
}

fn cache_name(p: &Path, size: Size, suffix: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    p.hash(&mut h);
    let mt = std::fs::metadata(p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    mt.hash(&mut h);
    size.hash(&mut h);
    cache_dir().join(format!("{:016x}{suffix}.jpg", h.finish()))
}

fn make_image_thumb(p: &Path, size: Size) -> Option<Thumb> {
    let out = cache_name(p, size, "");
    let img = image::ImageReader::open(p).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let aspect = img.width() as f32 / img.height().max(1) as f32;
    let dims = Some((img.width(), img.height()));
    // Always a copy in the cache, named after the file's modified time: a rewritten file
    // gets a new name (the UI caches pictures by path), and a huge original never has to
    // go to the GPU whole.
    if !out.exists() {
        let (max, quality) = if size == Size::Large { (2560, 90) } else { (480, 80) };
        let t = if img.width() <= max && img.height() <= max { img.to_rgb8() } else { img.thumbnail(max, max).to_rgb8() };
        // Write beside it, then rename: a half-written thumbnail is never picked up.
        let tmp = out.with_extension("part");
        let file = std::fs::File::create(&tmp).ok()?;
        let mut w = std::io::BufWriter::new(file);
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, quality).encode_image(&t).ok()?;
        drop(w);
        std::fs::rename(&tmp, &out).ok()?;
    }
    Some(Thumb { poster: out, aspect, dims, ..Default::default() })
}

fn make_video_thumb(p: &Path, size: Size, ff: &(PathBuf, PathBuf)) -> Option<Thumb> {
    let (ffmpeg, ffprobe) = ff;
    let w = if size == Size::Large { 1280 } else { 480 };
    let poster = cache_name(p, size, "p");
    let strip = cache_name(p, size, "s");
    let pr = probe(ffprobe, p);
    let dur = pr.duration.unwrap_or(4.0).max(0.2);
    if !poster.exists() {
        let mut c = std::process::Command::new(ffmpeg);
        c.args(["-v", "error", "-y", "-ss"])
            .arg(format!("{:.2}", (dur * 0.25).min(2.0)))
            .arg("-i")
            .arg(p)
            .args(["-frames:v", "1", "-vf"])
            .arg(format!("scale={w}:-2"))
            .arg(&poster);
        no_window(&mut c);
        c.status().ok()?;
    }
    if !strip.exists() {
        let fw = if size == Size::Large { 640 } else { 240 };
        let mut c = std::process::Command::new(ffmpeg);
        c.args(["-v", "error", "-y", "-i"])
            .arg(p)
            .args(["-vf"])
            .arg(format!("fps={:.4},scale={fw}:-2,tile={STRIP_FRAMES}x1", STRIP_FRAMES as f32 / dur))
            .args(["-frames:v", "1"])
            .arg(&strip);
        no_window(&mut c);
        let _ = c.status();
    }
    let Ok(pd) = image::image_dimensions(&poster) else {
        // ffmpeg left something unreadable (the video wasn't finished): clear it so the next
        // try starts clean.
        let _ = std::fs::remove_file(&poster);
        let _ = std::fs::remove_file(&strip);
        return None;
    };
    Some(Thumb {
        poster,
        strip: strip.exists().then_some(strip),
        aspect: pd.0 as f32 / pd.1.max(1) as f32,
        dims: pr.dims,
        duration: pr.duration,
        codec: pr.codec,
        fps: pr.fps,
    })
}

fn make_audio_thumb(p: &Path, ff: &(PathBuf, PathBuf)) -> Option<Thumb> {
    let (ffmpeg, ffprobe) = ff;
    let out = cache_name(p, Size::Small, "w");
    if !out.exists() {
        let mut c = std::process::Command::new(ffmpeg);
        c.args(["-v", "error", "-y", "-i"])
            .arg(p)
            .args(["-filter_complex", "aformat=channel_layouts=mono,showwavespic=s=900x90:colors=0x8c909a", "-frames:v", "1"])
            .arg(&out);
        no_window(&mut c);
        c.status().ok()?;
    }
    let mut c = std::process::Command::new(ffprobe);
    c.args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(p);
    no_window(&mut c);
    let duration = c.output().ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok());
    out.exists().then(|| Thumb { poster: out, aspect: 10.0, duration, ..Default::default() })
}

impl Thumbs {
    pub fn start() -> Thumbs {
        let _ = std::fs::create_dir_all(cache_dir());
        let ready: Arc<Mutex<HashMap<ThumbKey, Slot>>> = Arc::default();
        let requested: Arc<Mutex<std::collections::HashSet<ThumbKey>>> = Arc::default();
        let version = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (tx, rx) = mpsc::channel::<ThumbKey>();
        let rx = Arc::new(std::sync::Mutex::new(rx));
        let ff = find_tool("ffmpeg").zip(find_tool("ffprobe"));
        for i in 0..3 {
            let (rx, ready, version, ff, requested) = (rx.clone(), ready.clone(), version.clone(), ff.clone(), requested.clone());
            std::thread::Builder::new()
                .name(format!("hg-thumbs-{i}"))
                .spawn(move || loop {
                    let key = match rx.lock().ok().and_then(|r| r.recv().ok()) {
                        Some(k) => k,
                        None => break,
                    };
                    // Up to date already? (The UI asks again now and then, in case the file
                    // was rewritten or wasn't finished the first time.)
                    let now = stamp_of(&key.0);
                    let prior = ready.lock().get(&key).map(|s| (s.stamp, s.tries));
                    let skip = match prior {
                        // Made from this very version, or given up on it.
                        Some((stamp, tries)) => stamp == now && (tries == 0 || tries >= MAX_TRIES),
                        None => false,
                    };
                    if skip {
                        requested.lock().remove(&key);
                        continue;
                    }
                    let stamp = settle(&key.0);
                    let t = match kind_of(&key.0) {
                        MediaKind::Image => make_image_thumb(&key.0, key.1),
                        MediaKind::Video => ff.as_ref().and_then(|ff| make_video_thumb(&key.0, key.1, ff)),
                        MediaKind::Audio => ff.as_ref().and_then(|ff| make_audio_thumb(&key.0, ff)),
                        _ => None,
                    };
                    {
                        let mut r = ready.lock();
                        let tries = match (&t, r.get(&key)) {
                            (Some(_), _) => 0,
                            (None, Some(old)) if old.stamp == stamp => old.tries.saturating_add(1),
                            (None, _) => 1,
                        };
                        // A failed refresh keeps showing the last good picture.
                        let thumb = t.or_else(|| r.get(&key).and_then(|old| old.thumb.clone()));
                        r.insert(key.clone(), Slot { thumb, stamp, tries, asked: std::time::Instant::now() });
                    }
                    requested.lock().remove(&key);
                    version.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                })
                .ok();
        }
        Thumbs { ready, tx, requested, version }
    }

    /// The thumbnail if it's ready; otherwise queue it and return None. A file that changed
    /// since, or failed while it was still being written, is looked at again.
    pub fn get(&self, p: &Path, size: Size) -> Option<Thumb> {
        let key = (p.to_path_buf(), size);
        let (out, ask) = match self.ready.lock().get_mut(&key) {
            Some(slot) => {
                let wait = match (&slot.thumb, slot.tries) {
                    (Some(_), 0) => Duration::from_secs(3),
                    (_, 0 | 1) => Duration::from_millis(1500),
                    (_, 2) => Duration::from_secs(4),
                    _ => Duration::from_secs(10),
                };
                let due = slot.asked.elapsed() > wait;
                if due {
                    slot.asked = std::time::Instant::now();
                }
                (slot.thumb.clone(), due)
            }
            None => (None, kind_of(p) != MediaKind::Other),
        };
        if ask && self.requested.lock().insert(key.clone()) {
            let _ = self.tx.send(key);
        }
        out
    }

    /// True once a file has failed enough times that waiting longer is pointless.
    pub fn failed(&self, p: &Path, size: Size) -> bool {
        self.ready.lock().get(&(p.to_path_buf(), size)).is_some_and(|s| s.thumb.is_none() && s.tries >= MAX_TRIES)
    }
}

// ---------------------------------------------------------------- viewfinder feed

#[derive(Clone, Debug)]
pub struct Made {
    pub path: PathBuf,
    pub name: String,
    pub project: String,
    pub agent: String,
    pub ts: f64,
}

pub type Feed = Arc<Mutex<(u64, Vec<Made>)>>;

/// Watches ~/.viewfinder/history.jsonl (written by the Viewfinder hook whenever an agent
/// reads or makes media) and keeps the newest distinct files.
pub fn start_feed() -> Feed {
    if crate::showcase::on() {
        return Arc::new(Mutex::new((1, crate::showcase::feed())));
    }
    let feed: Feed = Arc::new(Mutex::new((0, Vec::new())));
    let out = feed.clone();
    std::thread::Builder::new()
        .name("hg-viewfinder".into())
        .spawn(move || {
            let mut last_len = 0u64;
            loop {
                let path = wsl_home().map(|h| h.join(r".viewfinder\history.jsonl"));
                if let Some((path, meta)) = path.and_then(|p| std::fs::metadata(&p).ok().map(|m| (p, m))) {
                    if meta.len() != last_len {
                        last_len = meta.len();
                        if let Some(list) = read_feed(&path, meta.len()) {
                            let mut f = out.lock();
                            f.0 += 1;
                            f.1 = list;
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(1000));
            }
        })
        .ok();
    feed
}

fn read_feed(path: &Path, len: u64) -> Option<Vec<Made>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let start = len.saturating_sub(96 * 1024);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = String::new();
    f.read_to_string(&mut buf).ok()?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for line in buf.lines().rev() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let Some(p) = v.get("path").and_then(|x| x.as_str()) else { continue };
        if !seen.insert(p.to_string()) {
            continue;
        }
        let wp = to_windows_path(p);
        if !matches!(kind_of(&wp), MediaKind::Image | MediaKind::Video) {
            continue;
        }
        out.push(Made {
            name: wp.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
            path: wp,
            project: v.get("project").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            agent: v.get("agent").and_then(|x| x.as_str()).unwrap_or("agent").to_string(),
            ts: v.get("ts").and_then(|x| x.as_f64()).unwrap_or(0.0),
        });
        if out.len() >= 40 {
            break;
        }
    }
    Some(out)
}

pub fn ago(ts: f64) -> String {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let s = (now - ts).max(0.0) as u64;
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86399 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86400),
    }
}

// ---------------------------------------------------------------- folders

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub kind: MediaKind,
    pub size: u64,
    pub modified: SystemTime,
}

pub fn entry_for(path: PathBuf) -> Option<Entry> {
    let meta = std::fs::metadata(&path).ok()?;
    let is_dir = meta.is_dir();
    Some(Entry {
        name: path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string_lossy().to_string()),
        kind: if is_dir { MediaKind::Other } else { kind_of(&path) },
        size: if is_dir { 0 } else { meta.len() },
        modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        is_dir,
        path,
    })
}

/// Windows' own Recent list (shortcuts in %APPDATA%\Microsoft\Windows\Recent), newest first.
pub fn windows_recent(limit: usize) -> Vec<PathBuf> {
    let Ok(appdata) = std::env::var("APPDATA") else { return vec![] };
    let dir = PathBuf::from(appdata).join(r"Microsoft\Windows\Recent");
    let mut links: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
                .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
                .collect()
        })
        .unwrap_or_default();
    links.sort_by(|a, b| b.0.cmp(&a.0));
    links
        .into_iter()
        .filter_map(|(_, l)| {
            let link = lnk::ShellLink::open(&l).ok()?;
            let target = link
                .link_info()
                .as_ref()
                .and_then(|i| i.local_base_path_unicode().clone().or_else(|| i.local_base_path().clone()))?;
            let p = PathBuf::from(target);
            (p.is_file() && kind_of(&p) != MediaKind::Other).then_some(p)
        })
        .take(limit)
        .collect()
}

pub fn human_size(b: u64) -> String {
    let b = b as f64;
    if b >= 1e12 {
        format!("{:.1} TB", b / 1e12)
    } else if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{b:.0} B")
    }
}

pub fn clock(secs: f32) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn list_dir(dir: &Path) -> Vec<Entry> {
    let mut out: Vec<Entry> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') || name.starts_with('$') {
                        return None;
                    }
                    let path = e.path();
                    let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    let kind = if is_dir { MediaKind::Other } else { kind_of(&path) };
                    let meta = e.metadata().ok();
                    let size = if is_dir { 0 } else { meta.as_ref().map(|m| m.len()).unwrap_or(0) };
                    let modified = meta.and_then(|m| m.modified().ok()).unwrap_or(SystemTime::UNIX_EPOCH);
                    Some(Entry { name, path, is_dir, kind, size, modified })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for(thumbs: &Thumbs, p: &Path, ok: impl Fn(&Thumb) -> bool) -> Option<Thumb> {
        let t0 = std::time::Instant::now();
        while t0.elapsed() < Duration::from_secs(20) {
            if let Some(t) = thumbs.get(p, Size::Large) {
                if ok(&t) {
                    return Some(t);
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    }

    /// The "previews not showing" bug: a file first seen half-written, or rewritten under the
    /// same name, has to end up showing its current picture.
    #[test]
    fn rewritten_image_gets_a_new_thumbnail() {
        let dir = std::env::temp_dir().join(format!("hg-thumb-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("frame.png");
        // First seen as garbage, as when an agent is still writing it.
        std::fs::write(&p, b"not a png yet").unwrap();
        let thumbs = Thumbs::start();
        assert!(thumbs.get(&p, Size::Large).is_none());
        std::thread::sleep(Duration::from_millis(300));
        image::RgbImage::from_pixel(200, 100, image::Rgb([200, 30, 30])).save(&p).unwrap();
        let first = wait_for(&thumbs, &p, |t| (t.aspect - 2.0).abs() < 0.01).expect("thumbnail after the file was finished");
        assert_ne!(first.poster, p, "the UI must get a cache copy, never the original path");
        // Rewritten with another shape under the same name.
        std::thread::sleep(Duration::from_millis(1100));
        image::RgbImage::from_pixel(100, 200, image::Rgb([30, 30, 200])).save(&p).unwrap();
        let second = wait_for(&thumbs, &p, |t| (t.aspect - 0.5).abs() < 0.01).expect("thumbnail of the new version");
        assert_ne!(first.poster, second.poster, "a new version needs a new cache name");
        let _ = std::fs::remove_file(&first.poster);
        let _ = std::fs::remove_file(&second.poster);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_file_is_given_up_on() {
        let dir = std::env::temp_dir().join(format!("hg-thumb-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("broken.png");
        std::fs::write(&p, b"never a png").unwrap();
        // Old enough that nothing waits for it to settle.
        let thumbs = Thumbs::start();
        let t0 = std::time::Instant::now();
        while !thumbs.failed(&p, Size::Large) && t0.elapsed() < Duration::from_secs(40) {
            let _ = thumbs.get(&p, Size::Large);
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(thumbs.failed(&p, Size::Large));
        assert!(thumbs.get(&p, Size::Large).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! The day at a glance: weather, headlines, and what's due. Fetched in the background.

use chrono::{Local, NaiveDate};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What the panel shows, from Settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DaySettings {
    pub place: Option<crate::apps::Place>,
    pub feed: String,
    pub schedule: Option<String>,
}

static SETTINGS: Mutex<Option<DaySettings>> = Mutex::new(None);

/// Update what to fetch; a change refetches right away.
pub fn configure(s: DaySettings) {
    let mut g = SETTINGS.lock();
    if g.as_ref() != Some(&s) {
        *g = Some(s);
        CHANGED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

static CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Clone, Debug, Default)]
pub struct Weather {
    pub temp_f: f32,
    pub high_f: f32,
    pub low_f: f32,
    pub code: u32,
    pub is_day: bool,
    pub summary: String,
}

#[derive(Clone, Debug)]
pub struct Headline {
    pub title: String,
    pub link: String,
}

#[derive(Clone, Debug)]
pub struct Due {
    pub project: String,
    pub date: NaiveDate,
}

#[derive(Clone, Debug, Default)]
pub struct Day {
    pub weather: Option<Weather>,
    pub news: Vec<Headline>,
    pub due: Vec<Due>,
    /// Recycle Bin: items and bytes.
    pub bin: (i64, i64),
}

pub type Shared = Arc<Mutex<(u64, Day)>>;

/// Off in Settings: nothing is fetched.
static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn start() -> Shared {
    if crate::showcase::on() {
        return Arc::new(Mutex::new((1, crate::showcase::day())));
    }
    let shared: Shared = Arc::new(Mutex::new((0, Day::default())));
    let out = shared.clone();
    std::thread::Builder::new()
        .name("hg-day".into())
        .spawn(move || {
            let mut last_weather: Option<Instant> = None;
            let mut last_news: Option<Instant> = None;
            loop {
                {
                    let bin = recycle_bin();
                    let mut s = out.lock();
                    if s.1.bin != bin {
                        s.1.bin = bin;
                        s.0 += 1;
                    }
                }
                if !ENABLED.load(std::sync::atomic::Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
                if CHANGED.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    last_weather = None;
                    last_news = None;
                    let mut s = out.lock();
                    s.1.weather = None;
                    s.1.news.clear();
                    s.0 += 1;
                }
                let cfg = SETTINGS.lock().clone().unwrap_or_default();
                let due = cfg.schedule.as_deref().map(schedule).unwrap_or_default();
                let weather = if cfg.place.is_some() && last_weather.is_none_or(|t| t.elapsed() > Duration::from_secs(15 * 60)) {
                    let w = cfg.place.as_ref().and_then(weather);
                    if w.is_some() {
                        last_weather = Some(Instant::now());
                    }
                    w
                } else {
                    None
                };
                let news = if !cfg.feed.is_empty() && last_news.is_none_or(|t| t.elapsed() > Duration::from_secs(10 * 60)) {
                    let n = news(&cfg.feed);
                    if !n.is_empty() {
                        last_news = Some(Instant::now());
                    }
                    n
                } else {
                    Vec::new()
                };
                {
                    let mut s = out.lock();
                    s.0 += 1;
                    s.1.due = due;
                    if weather.is_some() {
                        s.1.weather = weather;
                    }
                    if !news.is_empty() {
                        s.1.news = news;
                    }
                }
                // Retry sooner while something is still missing.
                let missing = (cfg.place.is_some() && last_weather.is_none()) || (!cfg.feed.is_empty() && last_news.is_none());
                std::thread::sleep(Duration::from_secs(if missing { 15 } else { 20 }));
            }
        })
        .ok();
    shared
}

fn get(url: &str) -> Option<String> {
    ureq::get(url)
        .set("User-Agent", concat!("HYPRSHELL/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(10))
        .call()
        .ok()?
        .into_string()
        .ok()
}

/// US locations: the National Weather Service (free, no key). Elsewhere: Open-Meteo.
fn weather(p: &crate::apps::Place) -> Option<Weather> {
    nws(p).or_else(|| open_meteo(p))
}

fn nws(p: &crate::apps::Place) -> Option<Weather> {
    static GRID: Mutex<Option<((i64, i64), String)>> = Mutex::new(None);
    let key = ((p.lat * 1e4) as i64, (p.lon * 1e4) as i64);
    let cached = GRID.lock().as_ref().filter(|(k, _)| *k == key).map(|(_, g)| g.clone());
    let grid = match cached {
        Some(g) => g,
        None => {
            let pts: serde_json::Value = serde_json::from_str(&get(&format!("https://api.weather.gov/points/{:.4},{:.4}", p.lat, p.lon))?).ok()?;
            let g = pts.pointer("/properties/forecast")?.as_str()?.trim_end_matches("/forecast").to_string();
            *GRID.lock() = Some((key, g.clone()));
            g
        }
    };
    let hourly: serde_json::Value = serde_json::from_str(&get(&format!("{grid}/forecast/hourly"))?).ok()?;
    let now = hourly.get("properties")?.get("periods")?.get(0)?;
    let summary = now.get("shortForecast")?.as_str()?.to_string();
    let daily: serde_json::Value = serde_json::from_str(&get(&format!("{grid}/forecast")).unwrap_or_default()).unwrap_or_default();
    let periods = daily.pointer("/properties/periods").and_then(|p| p.as_array()).cloned().unwrap_or_default();
    let temp_of = |day: bool| {
        periods
            .iter()
            .find(|p| p.get("isDaytime").and_then(|d| d.as_bool()) == Some(day))
            .and_then(|p| p.get("temperature")?.as_f64())
            .unwrap_or(f64::NAN) as f32
    };
    Some(Weather {
        temp_f: now.get("temperature")?.as_f64()? as f32,
        code: code_for(&summary),
        is_day: now.get("isDaytime").and_then(|d| d.as_bool()).unwrap_or(true),
        high_f: temp_of(true),
        low_f: temp_of(false),
        summary,
    })
}

fn open_meteo(p: &crate::apps::Place) -> Option<Weather> {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,weather_code,is_day&daily=temperature_2m_max,temperature_2m_min&temperature_unit=fahrenheit&timezone=auto&forecast_days=1",
        p.lat, p.lon
    );
    let v: serde_json::Value = serde_json::from_str(&get(&url)?).ok()?;
    let cur = v.get("current")?;
    let first = |k: &str| v.get("daily")?.get(k)?.get(0)?.as_f64();
    let code = cur.get("weather_code")?.as_u64()? as u32;
    Some(Weather {
        temp_f: cur.get("temperature_2m")?.as_f64()? as f32,
        code,
        is_day: cur.get("is_day").and_then(|d| d.as_u64()).unwrap_or(1) == 1,
        high_f: first("temperature_2m_max").unwrap_or(f64::NAN) as f32,
        low_f: first("temperature_2m_min").unwrap_or(f64::NAN) as f32,
        summary: wmo_words(code).into(),
    })
}

fn wmo_words(code: u32) -> &'static str {
    match code {
        0 => "Clear",
        1 | 2 => "Partly cloudy",
        3 => "Cloudy",
        45 | 48 => "Fog",
        51..=57 => "Drizzle",
        61..=67 | 80..=82 => "Rain",
        71..=77 | 85 | 86 => "Snow",
        95..=99 => "Thunderstorms",
        _ => "",
    }
}

/// Find a place by name (Open-Meteo geocoding), or read "lat, lon".
pub fn find_place(q: &str) -> Option<crate::apps::Place> {
    let parts: Vec<&str> = q.split(',').map(str::trim).collect();
    if parts.len() == 2 {
        if let (Ok(lat), Ok(lon)) = (parts[0].parse::<f64>(), parts[1].parse::<f64>()) {
            if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
                return Some(crate::apps::Place { name: format!("{lat:.2}, {lon:.2}"), lat, lon });
            }
        }
    }
    let enc: String = q.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_string() } else { format!("%{:02X}", c as u32 & 0xff) }).collect();
    let v: serde_json::Value = serde_json::from_str(&get(&format!("https://geocoding-api.open-meteo.com/v1/search?count=1&name={enc}"))?).ok()?;
    let r = v.get("results")?.get(0)?;
    Some(crate::apps::Place {
        name: r.get("name")?.as_str()?.to_string(),
        lat: r.get("latitude")?.as_f64()?,
        lon: r.get("longitude")?.as_f64()?,
    })
}

/// NWS words to the WMO-style codes the sky glyph draws from.
fn code_for(s: &str) -> u32 {
    let s = s.to_lowercase();
    if s.contains("thunder") {
        95
    } else if s.contains("snow") || s.contains("sleet") {
        71
    } else if s.contains("rain") || s.contains("shower") || s.contains("drizzle") {
        61
    } else if s.contains("fog") || s.contains("haze") || s.contains("smoke") {
        45
    } else if s.contains("partly") || s.contains("mostly sunny") || s.contains("mostly clear") {
        2
    } else if s.contains("cloud") || s.contains("overcast") {
        3
    } else {
        0
    }
}

fn news(url: &str) -> Vec<Headline> {
    let Some(xml) = get(url) else { return Vec::new() };
    let mut out = Vec::new();
    for item in xml.split("<item>").skip(1) {
        let title = tag(item, "title");
        let link = tag(item, "link");
        if !title.is_empty() {
            out.push(Headline { title, link });
        }
        if out.len() >= 12 {
            break;
        }
    }
    out
}

fn tag(s: &str, name: &str) -> String {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let Some(a) = s.find(&open) else { return String::new() };
    let rest = &s[a + open.len()..];
    let Some(b) = rest.find(&close) else { return String::new() };
    let raw = rest[..b].trim();
    let raw = raw.strip_prefix("<![CDATA[").and_then(|r| r.strip_suffix("]]>")).unwrap_or(raw);
    raw.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .trim()
        .to_string()
}

/// Upcoming dated milestones from a schedule file: lines of
/// `PROJECT | YYYY-MM-DD | type | label | status` between SCHEDULE-DATA-START/END markers
/// (or the whole file when there are no markers).
fn schedule(path: &str) -> Vec<Due> {
    let path = if path.starts_with('/') { crate::media::to_windows_path(path) } else { std::path::PathBuf::from(path) };
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let marked = text.contains("SCHEDULE-DATA-START");
    let today = Local::now().date_naive();
    let mut out = Vec::new();
    let mut inside = !marked;
    for line in text.lines() {
        if line.contains("SCHEDULE-DATA-START") {
            inside = true;
            continue;
        }
        if line.contains("SCHEDULE-DATA-END") {
            break;
        }
        if !inside {
            continue;
        }
        let f: Vec<&str> = line.split('|').map(str::trim).collect();
        if f.len() < 5 || matches!(f[4], "done" | "cancelled") {
            continue;
        }
        // A range counts by its end date.
        let date_s = f[1].rsplit("..").next().unwrap_or(f[1]);
        let Ok(date) = NaiveDate::parse_from_str(date_s, "%Y-%m-%d") else { continue };
        let days = (date - today).num_days();
        if !(0..=60).contains(&days) {
            continue;
        }
        out.push(Due { project: f[0].to_string(), date });
    }
    out.sort_by_key(|d| d.date);
    out
}

#[cfg(windows)]
pub fn recycle_bin() -> (i64, i64) {
    use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
    let mut info = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, i64Size: 0, i64NumItems: 0 };
    if unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) } != 0 {
        return (0, 0);
    }
    (info.i64NumItems, info.i64Size)
}

/// Empty every drive's Recycle Bin, silently (the shell asks first).
#[cfg(windows)]
pub fn empty_recycle_bin() -> bool {
    use windows_sys::Win32::UI::Shell::{SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW};
    unsafe {
        SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND) == 0
    }
}

#[cfg(not(windows))]
pub fn recycle_bin() -> (i64, i64) {
    (0, 0)
}

#[cfg(not(windows))]
pub fn empty_recycle_bin() -> bool {
    false
}

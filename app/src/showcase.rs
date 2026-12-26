//! `--showcase` (debug builds only): fills every surface with made-up content for press images.
//! Fictional agents, projects, headlines and processes; media from tools/demo_media.py.
//! Nothing from the machine it runs on shows up.

use crate::agents::{Agent, State};
use crate::day::{Day, Due, Headline, Weather};
use crate::prof::ProcRow;
use std::time::{Duration, SystemTime};

pub fn on() -> bool {
    crate::dev_flag("--showcase")
}

/// Where tools/showcase.ps1 puts the demo media.
pub fn media_dir() -> std::path::PathBuf {
    std::env::var("HG_DEMO_MEDIA").map(Into::into).unwrap_or_else(|_| std::path::PathBuf::from(r"D:\HYPRSHELL Demo\Renders"))
}

fn agent(session: &str, project: &str, title: &str, state: State, activity: &str, prompt: &str, model: &str, ctx: u64, turn: Option<u64>, age: u64) -> Agent {
    Agent {
        session: session.into(),
        project: project.into(),
        cwd: format!("/home/alex/{project}"),
        state,
        activity: activity.into(),
        prompt: prompt.into(),
        model: model.into(),
        context_tokens: ctx,
        age_secs: age,
        started: SystemTime::now() - Duration::from_secs(age + 600),
        title: title.into(),
        turn_secs: turn,
        len: 1,
        uses: vec![],
    }
}

pub fn agents() -> Vec<Agent> {
    vec![
        agent("7f1c2a90-aaaa-4b1e-9d2a-000000000001", "nebula-renderer", "Render graph refactor", State::Working,
            "Running the shot 04 render at 4K", "Split the render graph into passes and render shot 04 again", "opus-5-5", 142_000, Some(780), 3),
        agent("7f1c2a90-bbbb-4b1e-9d2a-000000000002", "spore-sim", "Tune the growth shader", State::Working,
            "Editing growth.wgsl", "The spores clump too early. Slow the feed rate near the edges.", "sonnet-5-5", 88_000, Some(260), 2),
        agent("7f1c2a90-cccc-4b1e-9d2a-000000000003", "atlas-api", "Rate limiting for the public API", State::YourTurn,
            "Done. Limits are per key, 600 a minute, with a 429 and Retry-After. Want me to add the dashboard?", "Add rate limiting to the public endpoints", "opus-5-5", 61_000, None, 40),
        agent("7f1c2a90-dddd-4b1e-9d2a-000000000004", "orbit-site", "Landing page for the launch", State::Working,
            "Searching code for hero video", "Make the hero loop lighter and lazy-load the gallery", "haiku-5-5", 23_000, Some(95), 1),
        agent("7f1c2a90-eeee-4b1e-9d2a-000000000005", "field-notes", "Weekly notes cleanup", State::Idle,
            "Merged the notes into one index", "Tidy up this week's notes", "sonnet-5-5", 12_000, None, 1500),
        agent("7f1c2a90-ffff-4b1e-9d2a-000000000006", "lattice-lab", "Lattice export bug", State::Idle,
            "Fixed the export path", "Exports land in the wrong folder", "haiku-5-5", 9_000, None, 2400),
    ]
}

pub fn day() -> Day {
    let today = chrono::Local::now().date_naive();
    Day {
        weather: Some(Weather { temp_f: 68.0, high_f: 74.0, low_f: 55.0, code: 2, is_day: true, summary: "Partly sunny".into() }),
        news: [
            "New deep-space images show a star nursery in sharp detail",
            "City opens its first all-night public library",
            "Researchers map how coral reefs recover after heatwaves",
            "Open-source tools now power most indie game studios, survey finds",
        ]
        .iter()
        .map(|t| Headline { title: (*t).into(), link: String::new() })
        .collect(),
        due: vec![
            Due { project: "ORBIT-SITE".into(), date: today + chrono::Days::new(2) },
            Due { project: "NEBULA-RENDERER".into(), date: today + chrono::Days::new(5) },
            Due { project: "SPRING-SHOW".into(), date: today + chrono::Days::new(19) },
        ],
        bin: (128, 3_400_000_000),
    }
}

pub fn procs(cpu_scale: f32) -> Vec<ProcRow> {
    let r = |n: &str, cpu: f32, ram: f32, vram: Option<f32>| ProcRow { name: n.into(), cpu: cpu * cpu_scale, ram_gb: ram, vram_gb: vram };
    vec![
        r("nebula-render", 38.0, 11.2, Some(14.6)),
        r("spore-sim", 9.5, 2.4, Some(3.1)),
        r("hyprshell", 3.1, 0.3, Some(0.4)),
        r("node", 2.2, 1.1, None),
        r("cargo", 1.8, 0.9, None),
        r("ffmpeg", 1.4, 0.6, None),
        r("code", 0.9, 1.6, None),
        r("wsl", 0.6, 4.2, None),
    ]
}

/// The Viewfinder's recent strip.
pub fn feed() -> Vec<crate::media::Made> {
    let dir = media_dir();
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    [
        ("nebula_julia.mp4", "nebula-renderer"),
        ("deep_zoom_04.mp4", "nebula-renderer"),
        ("coral_growth.mp4", "spore-sim"),
        ("orchid_spiral.mp4", "nebula-renderer"),
        ("spore_field.mp4", "spore-sim"),
        ("seahorse_valley.mp4", "nebula-renderer"),
        ("ember_julia.mp4", "orbit-site"),
        ("mitosis_study.mp4", "spore-sim"),
    ]
    .iter()
    .enumerate()
    .filter(|(_, (n, _))| dir.join(n).exists())
    .map(|(i, (n, p))| crate::media::Made {
        path: dir.join(n),
        name: (*n).into(),
        project: (*p).into(),
        agent: "claude".into(),
        ts: now - 60.0 * (i as f64 * 7.0 + 2.0),
    })
    .collect()
}

/// A workstation in the middle of a render: made-up numbers that move like real ones.
pub fn numbers(s: &mut crate::prof::Stats, pass: u64) {
    let wave = |i: u64, mid: f32, swing: f32, speed: f32| {
        let t = i as f32 * speed;
        mid + swing * (t.sin() * 0.6 + (t * 2.7 + 1.0).sin() * 0.4)
    };
    (s.vram.max, s.ram.max, s.gpu_temp) = (24.0, 64.0, 61.0);
    let series = [
        (&mut s.gpu, 94.0, 5.0, 0.7),
        (&mut s.vram, 14.6, 0.5, 0.3),
        (&mut s.cpu, 38.0, 14.0, 0.5),
        (&mut s.ram, 23.0, 1.5, 0.2),
        (&mut s.net_down, 2.4, 2.0, 0.9),
        (&mut s.net_up, 0.6, 0.5, 0.8),
        (&mut s.disk_read, 48.0, 40.0, 0.6),
        (&mut s.disk_write, 110.0, 80.0, 0.4),
    ];
    for (ser, mid, swing, speed) in series {
        ser.hist.clear();
        for i in 0..crate::prof::HISTORY as u64 {
            ser.push(wave(pass + i, mid, swing, speed));
        }
    }
    for ser in [&mut s.net_down, &mut s.net_up, &mut s.disk_read, &mut s.disk_write] {
        ser.max = ser.hist.iter().copied().fold(1.0, f32::max);
    }
    s.cores = (0..16).map(|c| wave(pass + c * 5, 38.0, 30.0, 0.5).clamp(2.0, 100.0)).collect();
}

const STOCK: [&str; 9] = ["File Explorer", "Notepad", "Paint", "Calculator", "Settings", "Snipping Tool", "Clock", "Photos", "Task Manager"];

/// Only apps that come with Windows, so what's installed here doesn't show up in search.
pub fn stock(apps: Vec<crate::apps::AppEntry>) -> Vec<crate::apps::AppEntry> {
    if !on() {
        return apps;
    }
    apps.into_iter().filter(|a| STOCK.iter().any(|s| a.name.eq_ignore_ascii_case(s))).collect()
}

/// A few everyday Windows apps for the dock.
pub fn pins(apps: &[crate::apps::AppEntry]) -> Vec<String> {
    ["File Explorer", "Notepad", "Paint", "Calculator", "Settings"]
        .iter()
        .filter_map(|w| apps.iter().find(|a| a.name.eq_ignore_ascii_case(w)).map(|a| a.path.clone()))
        .collect()
}

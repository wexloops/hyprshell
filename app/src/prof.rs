//! Live system stats for the Profiler widget and the dock readout.

use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

pub const HISTORY: usize = 120;
const GIB: f32 = 1_073_741_824.0;

#[derive(Clone, Debug, Default)]
pub struct Series {
    pub label: &'static str,
    pub unit: &'static str,
    pub max: f32,
    pub now: f32,
    pub hist: VecDeque<f32>,
}

impl Series {
    fn new(label: &'static str, unit: &'static str, max: f32) -> Self {
        Series { label, unit, max, now: 0.0, hist: VecDeque::with_capacity(HISTORY) }
    }
    pub fn push(&mut self, v: f32) {
        self.now = v;
        if self.hist.len() == HISTORY {
            self.hist.pop_front();
        }
        self.hist.push_back(v);
    }
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub version: u64,
    pub gpu_name: String,
    pub has_gpu: bool,
    pub gpu: Series,
    pub vram: Series,
    pub gpu_temp: f32,
    pub cpu: Series,
    pub ram: Series,
    /// Top processes by CPU: (name, percent of the whole machine)
    pub procs: Vec<(String, f32)>,
    /// Busiest processes with memory: (name, cpu %, ram GB, vram GB if known)
    pub table: Vec<ProcRow>,
    pub cores: Vec<f32>,
    pub net_down: Series,
    pub net_up: Series,
    pub disk_read: Series,
    pub disk_write: Series,
    pub drives: Vec<DriveSpace>,
    /// Set by the shell while the Monitor (tile or rail) is on screen: the process table is live.
    pub watching: bool,
}

#[derive(Clone, Debug, Default)]
pub struct DriveSpace {
    pub label: String,
    pub total: u64,
    pub free: u64,
}

fn drive_space() -> Vec<DriveSpace> {
    if crate::showcase::on() {
        const T: u64 = 1_000_000_000_000;
        return [("System (C:)", 2 * T, 1_150_000_000_000), ("Projects (D:)", 4 * T, 2_600_000_000_000), ("Media (E:)", 8 * T, 3_100_000_000_000)]
            .iter()
            .map(|(l, t, f)| DriveSpace { label: (*l).into(), total: *t, free: *f })
            .collect();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        crate::files::fixed_drives()
            .into_iter()
            .filter_map(|(root, label)| {
                let w: Vec<u16> = root.to_string_lossy().encode_utf16().chain(Some(0)).collect();
                let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
                let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) } != 0;
                (ok && total > 0).then_some(DriveSpace { label, total, free: avail })
            })
            .collect()
    }
    #[cfg(not(windows))]
    vec![]
}

#[derive(Clone, Debug, Default)]
pub struct ProcRow {
    pub name: String,
    pub cpu: f32,
    pub ram_gb: f32,
    pub vram_gb: Option<f32>,
}

pub type Shared = Arc<Mutex<Stats>>;

pub fn start() -> Shared {
    let shared: Shared = Arc::new(Mutex::new(Stats {
        gpu: Series::new("GPU", "%", 100.0),
        vram: Series::new("VRAM", " GB", 1.0),
        cpu: Series::new("CPU", "%", 100.0),
        ram: Series::new("RAM", " GB", 1.0),
        net_down: Series::new("Down", " MB/s", 1.0),
        net_up: Series::new("Up", " MB/s", 1.0),
        disk_read: Series::new("Read", " MB/s", 1.0),
        disk_write: Series::new("Write", " MB/s", 1.0),
        ..Default::default()
    }));
    let out = shared.clone();
    std::thread::Builder::new()
        .name("hg-stats".into())
        .spawn(move || run(out))
        .ok();
    shared
}

fn run(out: Shared) {
    use sysinfo::{Networks, ProcessRefreshKind, ProcessesToUpdate, System};
    let mut sys = System::new();
    let mut nets = Networks::new_with_refreshed_list();
    let nvml = nvml_wrapper::Nvml::init().ok();
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f32;
    if let Some(n) = &nvml {
        if let Ok(d) = n.device_by_index(0) {
            let mut s = out.lock();
            s.gpu_name = if crate::showcase::on() { "Studio GPU".into() } else { d.name().unwrap_or_default() };
            s.has_gpu = true;
            if let Ok(m) = d.memory_info() {
                s.vram.max = m.total as f32 / GIB;
            }
        }
    }
    let mut last_drives: Option<std::time::Instant> = None;
    let mut pass = 0u64;
    loop {
        if last_drives.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
            last_drives = Some(std::time::Instant::now());
            let d = drive_space();
            out.lock().drives = d;
        }
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        // Walking every process is the costly part (thousands of handles on a busy machine):
        // every second while the Monitor is showing, every tenth otherwise.
        pass += 1;
        let watching = out.lock().watching;
        let full = watching || pass % 10 == 1;
        if full {
            sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cpu().with_memory().with_disk_usage());
        }
        let cpu = sys.global_cpu_usage();
        let ram_used = sys.used_memory() as f32 / GIB;
        let ram_total = sys.total_memory() as f32 / GIB;

        nets.refresh(true);
        let (mut rx, mut tx) = (0u64, 0u64);
        for (_, n) in nets.iter() {
            rx += n.received();
            tx += n.transmitted();
        }

        // VRAM per process, when the driver reports it.
        let mut vram_by_pid: std::collections::HashMap<u32, u64> = std::collections::HashMap::new();
        // Only worth asking for when the table is being made again.
        if let Some(d) = nvml.as_ref().filter(|_| full).and_then(|n| n.device_by_index(0).ok()) {
            for list in [d.running_graphics_processes(), d.running_compute_processes()] {
                for pi in list.unwrap_or_default() {
                    if let nvml_wrapper::enums::device::UsedGpuMemory::Used(b) = pi.used_gpu_memory {
                        *vram_by_pid.entry(pi.pid).or_default() += b;
                    }
                }
            }
        }

        // Group processes by name so many Chrome helpers read as one line.
        let mut by_name: std::collections::HashMap<String, ProcRow> = std::collections::HashMap::new();
        let (mut disk_r, mut disk_w) = (0u64, 0u64);
        for (pid, p) in sys.processes().iter().filter(|_| full) {
            let name = p.name().to_string_lossy().trim_end_matches(".exe").to_string();
            let du = p.disk_usage();
            disk_r += du.read_bytes;
            disk_w += du.written_bytes;
            let row = by_name.entry(name.clone()).or_insert_with(|| ProcRow { name, ..Default::default() });
            row.cpu += p.cpu_usage() / cores;
            row.ram_gb += p.memory() as f32 / GIB;
            if let Some(v) = vram_by_pid.get(&pid.as_u32()) {
                *row.vram_gb.get_or_insert(0.0) += *v as f32 / GIB;
            }
        }
        let mut table: Vec<ProcRow> =
            by_name.into_values().filter(|r| r.name != "System Idle Process" && r.name != "Idle").collect();
        table.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.ram_gb.total_cmp(&a.ram_gb)));
        table.truncate(10);
        let procs: Vec<(String, f32)> = table.iter().take(6).map(|r| (r.name.clone(), r.cpu)).collect();
        let core_use: Vec<f32> = sys.cpus().iter().map(|c| c.cpu_usage()).collect();

        let gpu = nvml.as_ref().and_then(|n| n.device_by_index(0).ok()).map(|d| {
            let util = d.utilization_rates().map(|u| u.gpu as f32).unwrap_or(0.0);
            let mem = d.memory_info().map(|m| m.used as f32 / GIB).unwrap_or(0.0);
            let temp = d
                .temperature(nvml_wrapper::enum_wrappers::device::TemperatureSensor::Gpu)
                .map(|t| t as f32)
                .unwrap_or(0.0);
            (util, mem, temp)
        });

        {
            let mut s = out.lock();
            s.cpu.push(cpu);
            s.ram.max = ram_total;
            s.ram.push(ram_used);
            if let Some((u, m, t)) = gpu {
                s.gpu.push(u);
                s.vram.push(m);
                s.gpu_temp = t;
            }
            if full {
                s.procs = procs;
                s.table = if crate::showcase::on() { crate::showcase::procs(1.0) } else { table };
            }
            s.cores = core_use;
            let mb = |b: u64| b as f32 / 1_048_576.0;
            s.net_down.push(mb(rx));
            s.net_up.push(mb(tx));
            if full {
                s.disk_read.push(mb(disk_r));
                s.disk_write.push(mb(disk_w));
            }
            let st = &mut *s;
            for ser in [&mut st.net_down, &mut st.net_up, &mut st.disk_read, &mut st.disk_write] {
                ser.max = ser.hist.iter().copied().fold(1.0, f32::max);
            }
            if crate::showcase::on() {
                crate::showcase::numbers(&mut s, pass);
            }
            s.version += 1;
        }
        std::thread::sleep(Duration::from_millis(1000));
    }
}

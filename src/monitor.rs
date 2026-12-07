use std::{collections::{HashMap, HashSet}, fs, os::{fd::{AsRawFd, FromRawFd, OwnedFd}, unix::fs::MetadataExt}, path::Path, process::{ChildStdin, Command, Stdio}, sync::Mutex, time::Instant};
use sysinfo::{Components, Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};

pub const WINDOW: usize = 60;

#[derive(Clone)]
pub struct Proc {
    pub pid: Pid,
    /// Kernel clock ticks since boot, from /proc/<pid>/stat.
    pub start: u64,
    pub name: String,
    /// Share of the whole processor, 0-100.
    pub cpu: f32,
    pub mem: u64,
    /// Bytes per second.
    pub io: u64,
    /// Started by this user rather than the system.
    pub mine: bool,
    pub paused: bool,
    pub parent: Option<Pid>,
}

#[derive(Clone, Default)]
pub struct AppUse {
    pub name: String,
    pub cpu: f32,
    pub mem: u64,
    pub io: u64,
}

/// Percent of the last second that work sat waiting (Linux pressure stall information).
#[derive(Clone, Copy, Default)]
pub struct Stall {
    pub cpu: Option<f32>,
    pub mem: Option<f32>,
    pub io: Option<f32>,
}

#[derive(Clone, Copy, Default)]
pub struct Gpu {
    /// Percent, 0-100.
    pub busy: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub temp: Option<f32>,
}

#[derive(Clone, Default)]
pub struct Sample {
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disk: u64,
    pub temp: Option<f32>,
    pub gpu: Option<Gpu>,
    pub stall: Stall,
    pub apps: Vec<AppUse>,
}

pub struct Monitor {
    sys: System,
    components: Components,
    last: Instant,
    pressure: [Option<u64>; 3],
    disk_sectors: HashMap<String, u64>,
    process_starts: HashMap<Pid, u64>,
    gpu: crate::gpu::Reader,
}

impl Monitor {
    pub fn new() -> Self {
        Self {
            sys: System::new(),
            components: Components::new_with_refreshed_list(),
            last: Instant::now(),
            pressure: [None; 3],
            disk_sectors: HashMap::new(),
            process_starts: HashMap::new(),
            gpu: crate::gpu::Reader::new(),
        }
    }

    pub fn sample(&mut self) -> (Sample, Vec<Proc>) {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_disk_usage()
                .with_exe(UpdateKind::OnlyIfNotSet)
                .without_tasks(),
        );
        self.components.refresh(false);
        let secs = self.last.elapsed().as_secs_f64().max(0.05);
        self.last = Instant::now();

        let owner = |pid: &str| fs::metadata(format!("/proc/{pid}")).ok().map(|m| m.uid());
        let me = owner("self");
        let cores = self.sys.cpus().len().max(1) as f32;
        let mut process_starts = HashMap::new();
        let procs: Vec<Proc> = self
            .sys
            .processes()
            .values()
            // pid 2 is kthreadd: its children are kernel threads, not apps.
            .filter(|p| p.pid().as_u32() != 2 && p.parent().map(Pid::as_u32) != Some(2))
            .filter_map(|p| {
                let pid = p.pid();
                let start = process_start(pid).ok()?;
                process_starts.insert(pid, start);
                let d = p.disk_usage();
                Some(Proc {
                    pid: p.pid(),
                    start,
                    name: app_name(p),
                    cpu: (p.cpu_usage() / cores).min(100.),
                    mem: p.memory().saturating_sub(shared_memory(p.pid())),
                    io: process_rate(self.process_starts.get(&pid).copied(), start, d.read_bytes + d.written_bytes, secs),
                    mine: owner(&pid.to_string()) == me,
                    paused: p.status() == ProcessStatus::Stop,
                    parent: p.parent(),
                })
            })
            .collect();

        let mut stalls = [None; 3];
        for (i, kind) in ["cpu", "memory", "io"].iter().enumerate() {
            let now = fs::read_to_string(format!("/proc/pressure/{kind}"))
                .ok()
                .and_then(|t| pressure_total(&t));
            if let (Some(now), Some(before)) = (now, self.pressure[i]) {
                let percent = now.saturating_sub(before) as f64 / (secs * 1e6) * 100.;
                stalls[i] = Some(percent.min(100.) as f32);
            }
            self.pressure[i] = now;
        }

        self.process_starts = process_starts;
        let disk_now = disk_sectors();
        let disk = (sector_delta(&self.disk_sectors, &disk_now) as f64 * 512. / secs) as u64;
        self.disk_sectors = disk_now;

        let sample = Sample {
            cpu: self.sys.global_cpu_usage(),
            mem_used: self.sys.used_memory(),
            mem_total: self.sys.total_memory(),
            disk,
            temp: self
                .components
                .iter()
                .filter(|c| is_cpu_sensor(c.label()))
                .filter_map(|c| c.temperature())
                .filter(|t| t.is_finite())
                .reduce(f32::max),
            gpu: self.gpu.read(),
            stall: Stall { cpu: stalls[0], mem: stalls[1], io: stalls[2] },
            apps: by_app(&procs),
        };
        (sample, procs)
    }
}

fn app_name(p: &sysinfo::Process) -> String {
    // Firefox and others rename their threads, so the program file is the better name.
    // Some programs live in a file named after their version; those keep the process name.
    p.exe()
        .and_then(|e| e.file_name())
        .map(|n| n.to_string_lossy().trim_end_matches(" (deleted)").to_string())
        .filter(|n| !n.is_empty() && !n.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or_else(|| p.name().to_string_lossy().into_owned())
}

/// Shared pages would otherwise be counted once per browser tab.
fn shared_memory(pid: Pid) -> u64 {
    fs::read_to_string(format!("/proc/{pid}/statm"))
        .ok()
        .and_then(|s| s.split_whitespace().nth(2)?.parse::<u64>().ok())
        // shortcut: assumes 4 KB pages, read the real page size if this ships on ARM.
        .map_or(0, |pages| pages * 4096)
}

fn is_cpu_sensor(label: &str) -> bool {
    let l = label.to_lowercase();
    ["k10temp", "coretemp", "zenpower", "cpu_thermal"].iter().any(|s| l.contains(s))
}

fn pressure_total(text: &str) -> Option<u64> {
    text.lines()
        .find(|l| l.starts_with("some"))?
        .rsplit_once("total=")?
        .1
        .trim()
        .parse()
        .ok()
}

fn disk_sectors() -> HashMap<String, u64> {
    fs::read_dir("/sys/block")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|dev| {
            let name = dev.file_name().to_string_lossy().into_owned();
            if ["loop", "ram", "zram", "dm-", "md"].iter().any(|p| name.starts_with(p)) {
                return None;
            }
            let stat = fs::read_to_string(dev.path().join("stat")).ok()?;
            let fields: Vec<_> = stat.split_whitespace().collect();
            let read = fields.get(2)?.parse::<u64>().ok()?;
            let written = fields.get(6)?.parse::<u64>().ok()?;
            let identity = fs::read_to_string(dev.path().join("diskseq")).unwrap_or_default();
            Some((format!("{name}:{identity}"), read + written))
        })
        .collect()
}

fn sector_delta(before: &HashMap<String, u64>, now: &HashMap<String, u64>) -> u64 {
    now.iter()
        .filter_map(|(device, sectors)| Some(sectors.saturating_sub(*before.get(device)?)))
        .sum()
}

pub fn number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Adds up each app's processes.
fn by_app(procs: &[Proc]) -> Vec<AppUse> {
    let mut map: HashMap<&str, AppUse> = HashMap::new();
    for p in procs {
        let a = map.entry(&p.name).or_default();
        a.cpu += p.cpu;
        a.mem += p.mem;
        a.io += p.io;
    }
    map.into_iter().map(|(n, a)| AppUse { name: n.to_string(), ..a }).collect()
}

/// Whether a game is open: anything started from Steam, a Windows program, or one of the user's own list.
pub fn game_running(procs: &[Proc], games: &str) -> bool {
    procs.iter().any(|p| is_game(p, games))
}

fn is_game(p: &Proc, games: &str) -> bool {
    p.mine
        && (games.split(',').any(|g| g == p.name)
            || p.name.starts_with("wineserver")
            || p.name == "reaper" && fs::read_to_string(format!("/proc/{}/cmdline", p.pid)).is_ok_and(|c| c.contains("SteamLaunch")))
}

/// The user's programs that can be paused during a game without freezing the game, the desktop or Rofiant.
pub fn pausable<'a>(procs: &'a [Proc], games: &str) -> Vec<&'a Proc> {
    const PLAY: [&str; 9] = ["steam", "steamwebhelper", "reaper", "gamescope", "lutris", "heroic", "bottles", "obs", "easyeffects"];
    let by_pid: HashMap<Pid, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut needed = HashSet::new();
    for pid in procs.iter().filter(|p| is_game(p, games)).map(|p| p.pid).chain([Pid::from_u32(std::process::id())]) {
        let mut up = by_pid.get(&pid);
        while let Some(p) = up.filter(|p| needed.insert(p.pid)) {
            up = p.parent.and_then(|id| by_pid.get(&id));
        }
    }
    let needed: HashSet<&str> = needed.iter().map(|pid| by_pid[pid].name.as_str()).collect();
    procs
        .iter()
        .filter(|p| p.mine && check_session(p).is_ok() && !needed.contains(p.name.as_str()))
        .filter(|p| !PLAY.contains(&p.name.to_lowercase().as_str()))
        .collect()
}

/// Keeps programs paused until this is dropped.
pub struct Freeze {
    procs: Vec<Proc>,
    _guard: Option<ChildStdin>,
}

impl Freeze {
    pub fn new(procs: &[Proc], names: &[&str], games: &str) -> Self {
        // Anything the user paused already stays paused afterwards.
        let mut chosen: Vec<Proc> =
            pausable(procs, games).into_iter().filter(|p| !p.paused && names.contains(&p.name.as_str())).cloned().collect();
        if chosen.is_empty() {
            return Self { procs: chosen, _guard: None };
        }
        // `cat` runs until its input closes, so these wake up even if Rofiant crashes.
        let child = Command::new("/bin/sh")
            .args(["-c", "trap '' INT TERM HUP; cat >/dev/null; kill -CONT \"$@\" 2>/dev/null", "rofiant-wake"])
            .args(chosen.iter().map(|p| p.pid.to_string()))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else { return Self { procs: Vec::new(), _guard: None } };
        let guard = child.stdin.take();
        std::thread::spawn(move || child.wait());
        chosen.retain(|p| signal(p, &[libc::SIGSTOP]).is_ok());
        Self { procs: chosen, _guard: guard }
    }
}

impl Drop for Freeze {
    fn drop(&mut self) {
        for p in &self.procs {
            let _ = signal(p, &[libc::SIGCONT]);
        }
    }
}

/// The apps taking the biggest share of processor and memory together.
pub fn heaviest(procs: &[Proc], mem_total: u64, count: usize) -> Vec<AppUse> {
    let share = |a: &AppUse| a.cpu as f64 / 100. + a.mem as f64 / mem_total.max(1) as f64;
    let mut all = by_app(procs);
    all.sort_by(|a, b| share(b).total_cmp(&share(a)));
    all.truncate(count);
    all
}

fn process_rate(previous_start: Option<u64>, start: u64, bytes: u64, seconds: f64) -> u64 {
    // sysinfo's first delta is measured from zero rather than from the last sample.
    if previous_start == Some(start) { (bytes as f64 / seconds) as u64 } else { 0 }
}

fn process_start(pid: Pid) -> std::io::Result<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    stat.rsplit_once(')')
        .and_then(|(_, fields)| fields.split_whitespace().nth(19))
        .and_then(|start| start.parse().ok())
        .ok_or_else(|| std::io::ErrorKind::InvalidData.into())
}

/// Stopping any of these would freeze the desktop or log the user out.
const SESSION: [&str; 23] = [
    "systemd", "dbus-broker", "dbus-broker-launch", "dbus-daemon", "mango", "kwin_wayland", "kwin_x11",
    "gnome-shell", "plasmashell", "hyprland", "sway", "niri", "river", "labwc", "xwayland",
    "xwayland-satellite", "xorg", "pipewire", "wireplumber", "xdg-desktop-portal", "waybar", "quickshell", "noctalia",
];

fn check_session(target: &Proc) -> Result<(), String> {
    if SESSION.contains(&target.name.to_lowercase().as_str()) {
        return Err(format!("{} is part of your desktop, so Rofiant leaves it alone.", target.name));
    }
    Ok(())
}

/// Signals a process only if it is still the one the user picked: Linux reuses pids.
fn signal(target: &Proc, signals: &[libc::c_int]) -> Result<(), String> {
    // Hold the kernel's process reference before checking the sampled identity.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, target.pid.as_u32() as libc::pid_t, 0u32) };
    if fd < 0 {
        return Err(format!("Couldn't open a handle for {}: {}", target.name, std::io::Error::last_os_error()));
    }
    // A successful pidfd_open returns a new descriptor owned by this call.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) };
    if process_start(target.pid).ok() != Some(target.start) {
        return Err(format!("{} has already closed.", target.name));
    }
    for signal in signals {
        let result = unsafe {
            libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), *signal, std::ptr::null::<libc::siginfo_t>(), 0u32)
        };
        if result != 0 {
            return Err(format!("Couldn't change {}: {}", target.name, std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

pub fn end_process(target: &Proc, force: bool) -> Result<(), String> {
    check_session(target)?;
    if force {
        return signal(target, &[libc::SIGKILL]);
    }
    signal(target, &[libc::SIGTERM])?;
    if target.paused {
        // A paused app can't hear the request to close. If it's gone already, that's fine.
        let _ = signal(target, &[libc::SIGCONT]);
    }
    Ok(())
}

/// The process and the rest of its app: relatives running the same program. Going by name
/// alone would also catch unrelated apps built on the same one, such as two Electron apps.
fn same_app<'a>(procs: &'a [Proc], target: &Proc) -> Vec<&'a Proc> {
    let by_pid: HashMap<Pid, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let root = |p: &Proc| {
        let (mut pid, mut parent) = (p.pid, p.parent);
        while let Some(up) = parent.and_then(|id| by_pid.get(&id)).filter(|up| up.name == p.name) {
            (pid, parent) = (up.pid, up.parent);
        }
        pid
    };
    let top = root(target);
    procs.iter().filter(|p| p.name == target.name && root(p) == top).collect()
}

/// What this run of Rofiant paused, to wake up again when it closes.
static PAUSED: Mutex<Vec<Proc>> = Mutex::new(Vec::new());

pub fn set_paused(procs: &[Proc], target: &Proc, pause: bool) -> Result<(), String> {
    let app = same_app(procs, target);
    if !pause {
        for p in app {
            let result = signal(p, &[libc::SIGCONT]);
            if p.pid == target.pid {
                result?;
            }
            PAUSED.lock().unwrap().retain(|old| (old.pid, old.start) != (p.pid, p.start));
        }
        return Ok(());
    }
    check_session(target)?;
    if !target.mine {
        return Err(format!("{} belongs to the system, so it can't be paused.", target.name));
    }
    // Pausing the terminal or launcher Rofiant runs in could leave no way to resume it.
    let by_pid: HashMap<Pid, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut up = Some(Pid::from_u32(std::process::id()));
    while let Some(pid) = up {
        if app.iter().any(|p| p.pid == pid) {
            return Err(format!("Rofiant was opened from {}, so pausing it isn't safe.", target.name));
        }
        up = by_pid.get(&pid).and_then(|p| p.parent);
    }
    for p in app {
        // Helpers come and go. One that just closed is no reason to stop.
        let result = signal(p, &[libc::SIGSTOP]);
        if result.is_ok() && !p.paused {
            PAUSED.lock().unwrap().push(p.clone());
        }
        if p.pid == target.pid {
            result?;
        }
    }
    Ok(())
}

pub fn resume_all() {
    for p in PAUSED.lock().unwrap().drain(..) {
        let _ = signal(&p, &[libc::SIGCONT]);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cause {
    Memory,
    Processor,
    Disk,
    Heat,
    GpuMemory,
    Gpu,
    OneApp,
    Unknown,
}

#[derive(Clone)]
pub struct Diagnosis {
    pub cause: Cause,
    pub title: String,
    pub detail: String,
    pub advice: String,
    pub app: Option<String>,
}

/// Highest 3-second average, and where it ended. One-second spikes are normal.
fn peak(samples: &[Sample], f: impl Fn(&Sample) -> Option<f32>) -> Option<(f32, usize)> {
    samples
        .windows(3)
        .enumerate()
        .filter_map(|(i, w)| {
            let v: Vec<f32> = w.iter().filter_map(&f).collect();
            (v.len() == 3).then(|| (v.iter().sum::<f32>() / 3., i + 2))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

fn leader(s: &Sample, key: impl Fn(&AppUse) -> f64) -> Option<&AppUse> {
    s.apps.iter().max_by(|a, b| key(a).total_cmp(&key(b)))
}

fn window_leader(samples: &[Sample], end: usize, key: impl Fn(&AppUse) -> f64) -> Option<(&str, f64)> {
    let mut totals = HashMap::new();
    for app in samples[end - 2..=end].iter().flat_map(|sample| &sample.apps) {
        *totals.entry(app.name.as_str()).or_insert(0.) += key(app);
    }
    totals.into_iter()
        .filter(|(_, value)| *value > 0.)
        .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(name, total)| (name, total / 3.))
}

/// What someone would need to know to help with a problem on this PC.
pub fn pc_details() -> Vec<(&'static str, String)> {
    let cpu = fs::read_to_string("/proc/cpuinfo").ok().and_then(|t| {
        let line = t.lines().find(|l| l.starts_with("model name"))?;
        Some(line.split_once(':')?.1.trim().to_string())
    });
    let mut sys = System::new();
    sys.refresh_memory();
    [
        ("System", System::long_os_version()),
        ("Kernel", System::kernel_version()),
        ("Desktop", std::env::var("XDG_CURRENT_DESKTOP").ok()),
        ("Processor", cpu),
        ("Memory", Some(bytes(sys.total_memory()))),
        ("Graphics", Some(crate::gpu::names())),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name, value.filter(|v| !v.is_empty())?)))
    .collect()
}

pub fn degrees(celsius: f32, fahrenheit: bool) -> String {
    if fahrenheit { format!("{:.0}°F", celsius * 1.8 + 32.) } else { format!("{celsius:.0}°C") }
}

pub fn diagnose(samples: &[Sample], fahrenheit: bool) -> Diagnosis {
    let is = |f: fn(&Sample) -> Option<f32>, limit: f32| peak(samples, f).filter(|p| p.0 >= limit);

    // Memory first: running out of it also makes the disk and processor look busy.
    if let Some((_, i)) = is(|s| s.stall.mem, 10.) {
        let s = &samples[i];
        let app = window_leader(samples, i, |a| a.mem as f64);
        return Diagnosis {
            cause: Cause::Memory,
            title: "Your PC ran short of memory".into(),
            detail: match app {
                Some((name, mem)) => format!(
                    "{} of {} was in use at the end of the spike. {name} averaged the most, about {}.",
                    bytes(s.mem_used), bytes(s.mem_total), bytes(mem as u64)
                ),
                None => format!("{} of {} was in use.", bytes(s.mem_used), bytes(s.mem_total)),
            },
            advice: "Close unused apps or tabs to free memory.".into(),
            app: app.map(|(name, _)| name.to_string()),
        };
    }
    let busy = |s: &Sample| (s.stall.cpu.unwrap_or(100.) >= 10.).then_some(s.cpu);
    if let Some((v, i)) = peak(samples, busy).filter(|p| p.0 >= 85.) {
        let app = window_leader(samples, i, |a| a.cpu as f64);
        return Diagnosis {
            cause: Cause::Processor,
            title: "Your processor was maxed out".into(),
            detail: match app {
                Some((name, cpu)) => format!("It averaged {v:.0}%. {name} used the most, averaging {cpu:.0}%."),
                None => format!("It averaged {v:.0}%."),
            },
            advice: "Let active apps finish, or close apps you no longer need.".into(),
            app: app.map(|(name, _)| name.to_string()),
        };
    }
    if let Some((v, i)) = is(|s| s.stall.io, 25.) {
        let app = window_leader(samples, i, |a| a.io as f64).filter(|(_, io)| *io > 1_000_000.);
        return Diagnosis {
            cause: Cause::Disk,
            title: "Apps were waiting for your disk".into(),
            detail: match app {
                Some((name, _)) => format!("Something was waiting {v:.0}% of the time. {name} averaged the most disk activity."),
                None => format!("Something was waiting {v:.0}% of the time, but no single app stood out."),
            },
            advice: "Let downloads, updates and file copies finish, then check again.".into(),
            app: app.map(|(name, _)| name.to_string()),
        };
    }
    if let Some((v, _)) = is(|s| s.temp, 95.) {
        return Diagnosis {
            cause: Cause::Heat,
            title: "Your processor was very hot".into(),
            detail: format!("It reached {}. Processors may slow themselves down at that heat.", degrees(v, fahrenheit)),
            advice: "Check that the vents are clear and the fans are spinning.".into(),
            app: None,
        };
    }
    // Graphics comes late: games fill the card on purpose, so a busy one is only a maybe.
    let filled = |s: &Sample| s.gpu.filter(|g| g.mem_total > 0).map(|g| g.mem_used as f32 / g.mem_total as f32 * 100.);
    if let Some(g) = peak(samples, filled).filter(|p| p.0 >= 95.).and_then(|p| samples[p.1].gpu) {
        return Diagnosis {
            cause: Cause::GpuMemory,
            title: "Your graphics card may have run out of memory".into(),
            detail: format!("{} of {} was in use.", bytes(g.mem_used), bytes(g.mem_total)),
            advice: "In a game, try lowering texture quality. Otherwise, close other games and video apps.".into(),
            app: None,
        };
    }
    if let Some((v, _)) = is(|s| s.gpu.map(|g| g.busy), 97.) {
        return Diagnosis {
            cause: Cause::Gpu,
            title: "Your graphics card may be the limit".into(),
            detail: format!("It reached {v:.0}%. That's normal in games, but it can't go any faster."),
            advice: "If a game lagged, try lowering its resolution or graphics quality.".into(),
            app: None,
        };
    }
    if samples.len() >= 5 {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
        let last = &samples[samples.len() - 5..];
        if let Some(a) = leader(&last[4], |a| a.cpu as f64) {
            let stuck = last.iter().all(|s| {
                s.apps.iter().any(|x| x.name == a.name && x.cpu * cores >= 90.)
            });
            if stuck {
                return Diagnosis {
                    cause: Cause::OneApp,
                    title: format!("{} might be the problem", a.name),
                    detail: "Your PC has power to spare, but this app has been working flat out.".into(),
                    advice: "If this is the app that lagged, try restarting it.".into(),
                    app: Some(a.name.clone()),
                };
            }
        }
    }
    let missing = [
        ("memory pressure", peak(samples, |s| s.stall.mem).is_none()),
        ("disk pressure", peak(samples, |s| s.stall.io).is_none()),
        ("processor temperature", peak(samples, |s| s.temp).is_none()),
        ("graphics", peak(samples, |s| s.gpu.map(|g| g.busy)).is_none()),
    ]
    .into_iter()
    .filter_map(|(name, missing)| missing.then_some(name))
    .collect::<Vec<_>>();
    Diagnosis {
        cause: Cause::Unknown,
        title: "No overload detected".into(),
        detail: if samples.len() < 3 {
            "Still collecting readings.".into()
        } else if missing.is_empty() {
            "No readings crossed the lag thresholds.".into()
        } else {
            format!("Too few readings to assess {}.", missing.join(", "))
        },
        advice: "Check again right after it lags.".into(),
        app: None,
    }
}

pub fn bytes(n: u64) -> String {
    const GB: f64 = 1073741824.;
    const MB: f64 = 1048576.;
    let n = n as f64;
    if n >= GB {
        format!("{:.1} GB", n / GB)
    } else if n >= MB {
        format!("{:.0} MB", n / MB)
    } else {
        format!("{:.0} KB", n / 1024.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calm() -> Sample {
        Sample {
            cpu: 10.,
            mem_used: 4 << 30,
            mem_total: 16 << 30,
            temp: Some(50.),
            stall: Stall { cpu: Some(0.), mem: Some(0.), io: Some(0.) },
            apps: vec![AppUse { name: "firefox".into(), cpu: 1., mem: 3 << 30, io: 9_000_000 }],
            ..Default::default()
        }
    }

    fn lag(change: fn(&mut Sample), secs: usize) -> Cause {
        let mut v = vec![calm(); 30];
        v[10..10 + secs].iter_mut().for_each(change);
        diagnose(&v, false).cause
    }

    #[test]
    fn names_the_right_cause() {
        assert_eq!(lag(|_| {}, 5), Cause::Unknown);
        assert_eq!(lag(|s| s.stall.mem = Some(40.), 5), Cause::Memory);
        assert_eq!(lag(|s| s.stall.io = Some(60.), 5), Cause::Disk);
        assert_eq!(lag(|s| s.temp = Some(99.), 5), Cause::Heat);
        assert_eq!(lag(|s| (s.cpu, s.stall.cpu) = (99., Some(50.)), 5), Cause::Processor);
        let gpu = |busy, used| Some(Gpu { busy, mem_used: used, mem_total: 100, temp: None });
        let with_gpu = |g| {
            let mut v = vec![calm(); 30];
            v[10..15].iter_mut().for_each(|s| s.gpu = g);
            diagnose(&v, false).cause
        };
        assert_eq!(with_gpu(gpu(50., 50)), Cause::Unknown);
        assert_eq!(with_gpu(gpu(99., 50)), Cause::Gpu);
        assert_eq!(with_gpu(gpu(99., 98)), Cause::GpuMemory);
        assert_eq!(lag(|s| (s.stall.mem, s.gpu) = (Some(40.), Some(Gpu { busy: 99., ..Default::default() })), 5), Cause::Memory);
        // Kernels without pressure info still get a processor answer.
        assert_eq!(lag(|s| (s.cpu, s.stall.cpu) = (99., None), 5), Cause::Processor);
        // Short on memory also hammers the disk: memory is the real cause.
        assert_eq!(lag(|s| (s.stall.mem, s.stall.io) = (Some(40.), Some(90.)), 5), Cause::Memory);
        // Busy but nothing had to wait, so it wasn't lag.
        assert_eq!(lag(|s| (s.cpu, s.stall.cpu) = (99., Some(0.)), 5), Cause::Unknown);
        // One-second spike.
        assert_eq!(lag(|s| s.stall.io = Some(60.), 1), Cause::Unknown);
        assert_eq!(diagnose(&[], false).cause, Cause::Unknown);
    }

    #[test]
    fn attributes_cpu_to_the_leader_across_the_peak() {
        let sample = |name: &str, cpu: f32| Sample {
            cpu: 100.,
            stall: Stall { cpu: Some(80.), ..Default::default() },
            apps: vec![AppUse { name: name.into(), cpu, ..Default::default() }],
            ..Default::default()
        };
        let samples = [sample("Compiler", 99.), sample("Compiler", 99.), sample("Terminal", 1.)];
        let result = diagnose(&samples, false);
        assert_eq!(result.cause, Cause::Processor);
        assert_eq!(result.app.as_deref(), Some("Compiler"));
        assert!(result.detail.contains("averaging 66%"));
    }

    #[test]
    fn reports_unavailable_readings() {
        let sample = Sample { mem_used: 100, mem_total: 100, ..Default::default() };
        let result = diagnose(&[sample.clone(), sample.clone(), sample], false);
        assert_eq!(result.cause, Cause::Unknown);
        assert!(result.detail.contains("Too few readings to assess memory pressure"));
        assert!(result.detail.contains("processor temperature"));
    }

    #[test]
    fn process_rate_needs_an_existing_baseline() {
        assert_eq!(process_rate(None, 9, 8_000, 0.5), 0);
        assert_eq!(process_rate(Some(8), 9, 8_000, 0.5), 0);
        assert_eq!(process_rate(Some(9), 9, 8_000, 0.5), 16_000);
    }

    #[test]
    fn disk_rate_ignores_new_and_removed_devices() {
        let before = HashMap::from([("disk:1".into(), 100), ("disk:2".into(), 500)]);
        let after = HashMap::from([("disk:1".into(), 120), ("disk:3".into(), 9_000)]);
        assert_eq!(sector_delta(&before, &after), 20);
    }

    #[test]
    fn pausing_stays_within_one_app() {
        let p = |pid, parent: u32, name: &str| Proc {
            pid: Pid::from_u32(pid), parent: Some(Pid::from_u32(parent)), name: name.into(),
            start: 0, cpu: 0., mem: 0, io: 0, mine: true, paused: false,
        };
        let all = [
            p(10, 1, "electron"), p(11, 10, "electron"), p(12, 11, "electron"), p(13, 10, "helper"),
            p(20, 1, "electron"),
        ];
        let pids = |t| same_app(&all, t).iter().map(|p| p.pid.as_u32()).collect::<Vec<_>>();
        assert_eq!(pids(&all[2]), [10, 11, 12]);
        assert_eq!(pids(&all[4]), [20]);

        assert!(set_paused(&[p(5, 1, "Mango")], &p(5, 1, "Mango"), true).unwrap_err().contains("desktop"));
        let me = p(std::process::id(), 7, "rofiant");
        let shell = p(7, 1, "kitty");
        assert!(set_paused(&[me, shell.clone()], &shell, true).unwrap_err().contains("opened from"));
    }

    #[test]
    fn heaviest_adds_up_an_apps_processes() {
        let p = |name: &str, mem| Proc { pid: Pid::from_u32(1), start: 0, name: name.into(), cpu: 0., mem, io: 0, mine: true, paused: false, parent: None };
        let top = heaviest(&[p("one", 50), p("tabs", 30), p("tabs", 30), p("tiny", 1)], 100, 2);
        assert_eq!(top.iter().map(|a| (a.name.as_str(), a.mem)).collect::<Vec<_>>(), [("tabs", 60), ("one", 50)]);
    }

    #[test]
    fn reads_pressure() {
        let t = "some avg10=0.00 avg60=0.16 avg300=0.79 total=314734022\nfull avg10=0.00 total=7\n";
        assert_eq!(pressure_total(t), Some(314734022));
        assert_eq!(pressure_total(""), None);
    }

    #[test]
    fn pauses_apps_during_a_game() {
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let pid = Pid::from_u32(child.id());
        let sleep = Proc {
            pid, start: process_start(pid).unwrap(), name: "sleep".into(), cpu: 0., mem: 0, io: 0, mine: true, paused: false, parent: None,
        };
        let state = || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
            stat.rsplit_once(") ").unwrap().1.chars().next().unwrap()
        };
        let freeze = Freeze::new(std::slice::from_ref(&sleep), &["sleep"], "");
        assert_eq!(state(), 'T');
        drop(freeze);
        assert_eq!(state(), 'S');
        // As if Rofiant had crashed.
        let mut freeze = Freeze::new(std::slice::from_ref(&sleep), &["sleep"], "");
        assert_eq!(state(), 'T');
        freeze.procs.clear();
        drop(freeze);
        assert_eq!(state(), 'S');
        child.kill().unwrap();
        child.wait().unwrap();

        let p = |pid, parent, name: &str| Proc { pid: Pid::from_u32(pid), parent: Some(Pid::from_u32(parent)), name: name.into(), ..sleep.clone() };
        // A launcher nobody's heard of, with a game open in it.
        let procs = [p(5, 1, "launcher"), p(6, 5, "wineserver64"), p(7, 1, "firefox"), p(8, 1, "mango"), p(9, 1, "steam"), p(std::process::id(), 10, "me"), p(10, 1, "kitty")];
        let names = |games| pausable(&procs, games).iter().map(|p| p.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names(""), ["firefox"]);
        assert!(names("java,firefox").is_empty(), "the user says it's a game");
        assert!(!game_running(&procs[2..], ""));
        assert!(game_running(&procs[2..], "java,firefox"));
    }

    #[test]
    fn ends_only_the_chosen_process() {
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let pid = Pid::from_u32(child.id());
        let start = process_start(pid).unwrap();
        let mut p = Proc { pid, start: start + 100, name: "sleep".into(), cpu: 0., mem: 0, io: 0, mine: true, paused: false, parent: None };
        assert!(end_process(&p, false).is_err(), "reused pid must be refused");
        assert!(child.try_wait().unwrap().is_none());
        p.start = start;
        assert!(end_process(&p, false).is_ok());
        child.wait().unwrap();
    }
}

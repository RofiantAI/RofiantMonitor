use std::{collections::BTreeMap, env, ffi::{CString, OsStr}, fs, io, os::unix::ffi::OsStrExt, path::{Path, PathBuf}, process::{ChildStdin, Command, Stdio}};

#[derive(Clone, Default)]
pub struct State {
    /// Power modes this PC offers, and the active one. Empty if unsupported.
    pub modes: Vec<String>,
    pub mode: String,
    pub startup: Vec<Startup>,
    pub services: Vec<Service>,
    pub battery: Option<Battery>,
    /// Whether the graphics card is kept at full speed. None if it can't be.
    pub gpu_fast: Option<bool>,
    pub checks: Vec<Check>,
    /// Boot time as systemd words it, and what took longest.
    pub boot: String,
    pub slow_starts: Vec<(String, String)>,
}

#[derive(Clone)]
pub struct Check {
    pub name: &'static str,
    pub good: bool,
    pub detail: String,
    /// A command that fixes it, for an administrator.
    pub command: Option<&'static str>,
}

impl Check {
    /// What this takes off the score: more for what slows a PC down more.
    pub fn points(&self) -> u32 {
        match self.name {
            "Disk space" => 25,
            "Processor speed" | "Power mode" => 20,
            "Memory speed" | "Graphics card slot" | "Swap space" => 15,
            "Screen speed" | "SSD upkeep" | "Restart" => 10,
            _ => 5,
        }
    }
}

/// Out of 100, and what that means.
pub fn score(problems: &[&Check]) -> (u32, &'static str) {
    let score = 100u32.saturating_sub(problems.iter().map(|c| c.points()).sum());
    let word = match score {
        90.. => "Great",
        70.. => "Good",
        50.. => "Could be better",
        _ => "Needs work",
    };
    (score, word)
}

/// A laptop's battery.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Battery {
    name: String,
    /// Such as Charging or Discharging.
    pub status: String,
    pub percent: u32,
    /// Percent of what it held when it was new.
    pub health: Option<u32>,
    /// How many times it's been charged.
    pub cycles: Option<u32>,
    /// Whether charging stops early. None if this laptop can't do that.
    pub limited: Option<bool>,
}

#[derive(Clone)]
pub struct Startup {
    pub name: String,
    pub enabled: bool,
    pub source: PathBuf,
}

pub fn load() -> State {
    let list = run("powerprofilesctl", &["list"]).unwrap_or_default();
    let (modes, mode) = parse_modes(&list);
    let (boot, slow_starts) = boot_times();
    State {
        checks: checkup(&mode),
        boot,
        slow_starts,
        modes,
        mode,
        startup: startup_apps(),
        services: services(),
        battery: battery(Path::new("/sys/class/power_supply")),
        gpu_fast: gpu_fast(&gpu_levels(Path::new("/sys/class/drm"))),
    }
}

pub fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd).args(args).env("LC_ALL", "C").output().map_err(|e| format!("{cmd}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Comes before the command in an error, so that it can be copied.
pub const NO_POPUP: &str = "Your PC couldn't ask for your password. Paste this copied command in a terminal: ";

/// Asks for the user's password in a popup, then runs a shell script.
pub fn as_admin(script: &str) -> Result<(), String> {
    if cfg!(test) {
        // Tests must not change the developer's own system.
        return Err(by_hand(script));
    }
    let Ok(done) = Command::new("pkexec").args(["/bin/sh", "-c", script]).output() else { return Err(by_hand(script)) };
    match done.status.code() {
        Some(0) => Ok(()),
        Some(126) => Err("Nothing on your system changed, because you didn't enter your password.".into()),
        // Often because a window manager has no password popup.
        Some(127) => Err(by_hand(script)),
        _ => Err(format!("That didn't work: {}", String::from_utf8_lossy(&done.stderr).trim())),
    }
}

fn by_hand(script: &str) -> String {
    format!("{NO_POPUP}sudo sh -c '{}'", script.replace('\'', r"'\''"))
}

fn parse_modes(list: &str) -> (Vec<String>, String) {
    let (mut modes, mut active) = (Vec::new(), String::new());
    for line in list.lines() {
        let on = line.starts_with('*');
        let name = line.trim_start_matches('*').trim();
        let Some(name) = name.strip_suffix(':') else { continue };
        if !["power-saver", "balanced", "performance"].contains(&name) {
            continue;
        }
        if on {
            active = name.into();
        }
        modes.push(name.into());
    }
    modes.reverse();
    (modes, active)
}

fn checkup(mode: &str) -> Vec<Check> {
    let mut out = Vec::new();
    let mut add = |name, good, detail: &str, command| out.push(Check { name, good, detail: detail.into(), command });

    if let Some(percent) = run("df", &["-P", "/"]).ok().and_then(|t| percent_full(&t)) {
        let note = if percent < 90 { "Plenty of room." } else { "A nearly full disk can slow your PC down." };
        add("Disk space", percent < 90, &format!("{percent}% full. {note}"), None);
    }
    if let Some(trimmed) = disk_is_trimmed() {
        add(
            "SSD upkeep",
            trimmed,
            if trimmed { "Your SSD is tidied automatically." } else { "Without regular tidying, SSDs can slow down over time." },
            Some("systemctl enable --now fstrim.timer"),
        );
    }
    if let Some(full) = gpu_fully_visible(Path::new("/sys/class/drm")) {
        add(
            "Resizable BAR",
            full,
            if full { "On." } else { "Off. If your PC supports it, turning it on in the BIOS can make some games faster." },
            None,
        );
    }
    let cpu = Path::new("/sys/devices/system/cpu");
    if let Some(limit) = processor_limit(cpu) {
        let (good, detail, fix) = match limit {
            Limit::None => (true, "Nothing is limiting it.", None),
            Limit::Boost => (
                false,
                "Boost is off, so your processor can't reach its top speed.",
                Some("echo 1 | tee /sys/devices/system/cpu/cpufreq/boost"),
            ),
            Limit::Turbo => (
                false,
                "Turbo is off, so your processor can't reach its top speed.",
                Some("echo 0 | tee /sys/devices/system/cpu/intel_pstate/no_turbo"),
            ),
            Limit::Capped => (false, "A power setting or app is holding it below its top speed.", None),
        };
        add("Processor speed", good, detail, fix);
    }
    // Where the system keeps what the BIOS says about the memory sticks.
    if let Some((now, rated)) = memory_speed(&fs::read_to_string("/run/udev/data/+dmi:id").unwrap_or_default()) {
        // Sticks are often a few off from their advertised speed.
        let good = now + 100 >= rated;
        let detail = if good {
            format!("Running at {now} MT/s.")
        } else {
            format!("Running at {now} of {rated} MT/s. Turning on XMP or EXPO in the BIOS can make games faster.")
        };
        add("Memory speed", good, &detail, None);
    }
    if let Some((now, best)) = screen_speed() {
        let good = now * 1.1 >= best;
        let detail = if good {
            "As smooth as it can be at this resolution.".to_string()
        } else {
            format!("A screen is at {now:.0} Hz, but can do {best:.0}. Change it in your display settings for smoother motion.")
        };
        add("Screen speed", good, &detail, None);
    }
    if let Some(full) = gpu_slot(Path::new("/sys/class/drm")) {
        add(
            "Graphics card slot",
            full,
            if full { "Fast enough." } else { "Your graphics card has a slow connection. Make sure it's in the top slot and pushed all the way in." },
            None,
        );
    }
    if let Some(maps) = fs::read_to_string("/proc/sys/vm/max_map_count").ok().and_then(|t| t.trim().parse::<u64>().ok()) {
        let good = maps >= 1_048_576;
        add(
            "Windows games",
            good,
            if good { "Your PC gives them enough room to run." } else { "A low system limit can make some of them crash." },
            Some("echo vm.max_map_count=1048576 | tee /etc/sysctl.d/99-rofiant.conf && sysctl -p /etc/sysctl.d/99-rofiant.conf"),
        );
    }
    let swap = fs::read_to_string("/proc/swaps").is_ok_and(|t| t.lines().count() > 1);
    add(
        "Swap space",
        swap,
        if swap { "There's room to spill over when memory fills up." } else { "Without it, apps may freeze or close when memory fills up." },
        None,
    );
    // Arch deletes the running kernel's modules when it updates the kernel.
    let modules = Path::new("/lib/modules");
    if let (true, Ok(kernel)) = (modules.is_dir(), fs::read_to_string("/proc/sys/kernel/osrelease")) {
        let current = modules.join(kernel.trim()).is_dir();
        add("Restart", current, if current { "Not needed." } else { "Restart to finish a system update." }, None);
    }
    if !mode.is_empty() {
        // On battery, saving power is usually on purpose.
        let fast = mode != "power-saver" || crate::gpu::on_battery(Path::new("/sys"));
        add("Power mode", fast, if fast { "Not holding your PC back." } else { "Save power is on, which slows your PC down." }, None);
    }
    out.sort_by_key(|c| c.good);
    out
}

fn percent_full(df: &str) -> Option<u32> {
    df.lines().nth(1)?.split_whitespace().nth(4)?.strip_suffix('%')?.parse().ok()
}

/// None when there's no SSD that needs it.
fn disk_is_trimmed() -> Option<bool> {
    let read = |p: PathBuf| fs::read_to_string(p).unwrap_or_default().trim().to_string();
    let ssd = fs::read_dir("/sys/block").ok()?.flatten().any(|d| {
        let name = d.file_name().to_string_lossy().into_owned();
        (name.starts_with("nvme") || name.starts_with("sd"))
            && read(d.path().join("queue/rotational")) == "0"
            && read(d.path().join("queue/discard_granularity")) != "0"
    });
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let while_running = mounts.lines().any(|l| {
        let f: Vec<&str> = l.split(' ').collect();
        f.get(1) == Some(&"/") && f.get(3).is_some_and(|o| o.split(',').any(|o| o.starts_with("discard")))
    });
    ssd.then(|| while_running || run("systemctl", &["is-enabled", "fstrim.timer"]).is_ok())
}

/// Whether the processor can reach all of an AMD card's memory. None if there's no such card.
fn gpu_fully_visible(drm: &Path) -> Option<bool> {
    let read = |p: PathBuf| fs::read_to_string(p).ok()?.trim().parse::<u64>().ok();
    let (total, visible) = fs::read_dir(drm)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let dev = e.path().join("device");
            Some((read(dev.join("mem_info_vram_total"))?, read(dev.join("mem_info_vis_vram_total"))?))
        })
        .max()?;
    // Graphics built into the processor has little memory of its own, so it doesn't apply.
    (total >= 2 << 30).then_some(visible >= total / 10 * 9)
}

#[derive(Debug, PartialEq)]
enum Limit {
    None,
    Boost,
    Turbo,
    Capped,
}

/// What's holding the processor back. None if this PC doesn't say.
fn processor_limit(cpu: &Path) -> Option<Limit> {
    let read = |p: PathBuf| fs::read_to_string(p).ok()?.trim().parse::<u64>().ok();
    let speeds: Vec<(u64, u64)> = fs::read_dir(cpu.join("cpufreq"))
        .ok()?
        .flatten()
        .filter_map(|e| Some((read(e.path().join("scaling_max_freq"))?, read(e.path().join("cpuinfo_max_freq"))?)))
        .collect();
    if read(cpu.join("intel_pstate/no_turbo")) == Some(1) {
        Some(Limit::Turbo)
    } else if read(cpu.join("cpufreq/boost")) == Some(0) {
        Some(Limit::Boost)
    } else if speeds.is_empty() {
        None
    } else if speeds.iter().any(|(now, top)| now * 10 < top * 9) {
        Some(Limit::Capped)
    } else {
        Some(Limit::None)
    }
}

/// How fast the slowest memory stick runs, and how fast it says it can.
// shortcut: some BIOSes report the current speed as the top one, which hides the problem.
fn memory_speed(dmi: &str) -> Option<(u32, u32)> {
    let get = |key: String| dmi.lines().find_map(|l| l.strip_prefix(&key)?.parse::<u32>().ok()).filter(|n| *n > 0);
    (0..32)
        .filter_map(|i| {
            Some((
                get(format!("E:MEMORY_DEVICE_{i}_CONFIGURED_SPEED_MTS="))?,
                get(format!("E:MEMORY_DEVICE_{i}_SPEED_MTS="))?,
            ))
        })
        .min()
}

/// The refresh rate of the screen furthest below its best, and that best.
// shortcut: wlroots window managers and X11 only. KDE and GNOME need their own tools.
fn screen_speed() -> Option<(f32, f32)> {
    let wayland = env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
    let text = if wayland { run("timeout", &["5", "wlr-randr"]) } else { run("timeout", &["5", "xrandr", "--current"]) };
    slowest_screen(&text.ok()?)
}

fn slowest_screen(text: &str) -> Option<(f32, f32)> {
    // Every screen's modes, as resolution, refresh rate and whether it's the one in use.
    let mut screens: Vec<Vec<(&str, f32, bool)>> = Vec::new();
    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) {
            screens.push(Vec::new());
            continue;
        }
        let Some(modes) = screens.last_mut() else { continue };
        let mut words = line.split_whitespace();
        let Some(size) = words.next().filter(|w| w.starts_with(|c: char| c.is_ascii_digit()) && w.contains('x')) else {
            continue;
        };
        if let Some((rate, rest)) = line.split_once(" px, ").and_then(|(_, r)| r.split_once(" Hz")) {
            if let Ok(rate) = rate.trim().parse() {
                modes.push((size, rate, rest.contains("current")));
            }
            continue;
        }
        // xrandr lists every rate on one line, and marks the one in use with a star.
        for word in words {
            if let Ok(rate) = word.trim_end_matches(['*', '+']).parse() {
                modes.push((size, rate, word.contains('*')));
            }
        }
    }
    screens
        .iter()
        .filter_map(|modes| {
            let (size, now, _) = modes.iter().find(|m| m.2)?;
            let best = modes.iter().filter(|m| m.0 == *size).map(|m| m.1).fold(*now, f32::max);
            Some((*now, best))
        })
        .max_by(|a, b| (a.1 / a.0).total_cmp(&(b.1 / b.0)))
}

/// Whether every graphics card that can use 8 or more lanes has more than 4. None if none can.
fn gpu_slot(drm: &Path) -> Option<bool> {
    let read = |p: PathBuf| fs::read_to_string(p).ok()?.trim().parse::<u32>().ok();
    let mut lanes = Vec::new();
    for e in fs::read_dir(drm).ok()?.flatten().filter(|e| !e.file_name().to_string_lossy().contains('-')) {
        let Ok(device) = e.path().join("device").canonicalize() else { continue };
        // Cards can have several parts in a row. The last is the motherboard's, which may be wider than the card.
        let parts: Vec<(u32, u32)> = device
            .ancestors()
            .map_while(|d| Some((read(d.join("current_link_width"))?, read(d.join("max_link_width"))?)))
            .collect();
        lanes.extend(parts.split_last().into_iter().flat_map(|(_, card)| card).filter(|(_, max)| *max >= 8).copied());
    }
    (!lanes.is_empty()).then(|| lanes.iter().all(|(now, _)| *now > 4))
}

fn boot_times() -> (String, Vec<(String, String)>) {
    let boot = run("systemd-analyze", &["time", "--no-pager"]).unwrap_or_default();
    let boot = boot.lines().next().and_then(|l| l.rsplit_once(" = ")).map_or(String::new(), |(_, t)| t.trim().into());
    let blame = run("systemd-analyze", &["blame", "--no-pager"]).unwrap_or_default();
    (boot, parse_blame(&blame))
}

/// Services that took a second or longer, slowest first.
fn parse_blame(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.trim().rsplit_once(' '))
        .filter(|(time, unit)| unit.ends_with(".service") && !time.ends_with("ms"))
        .map(|(time, unit)| (unit.trim_end_matches(".service").to_string(), time.to_string()))
        .take(5)
        .collect()
}

/// The files that set how AMD graphics cards choose their speed.
fn gpu_levels(drm: &Path) -> Vec<PathBuf> {
    let cards = fs::read_dir(drm).into_iter().flatten().flatten().filter(|e| {
        let name = e.file_name();
        name.to_str().and_then(|n| n.strip_prefix("card")).is_some_and(|n| n.parse::<u32>().is_ok())
    });
    cards.map(|e| e.path().join("device/power_dpm_force_performance_level")).filter(|p| p.exists()).collect()
}

fn gpu_fast(levels: &[PathBuf]) -> Option<bool> {
    let levels: Vec<_> = levels.iter().map(|p| fs::read_to_string(p).unwrap_or_default().trim().to_string()).collect();
    // Anything else was set by another app, such as for overclocking.
    let known = !levels.is_empty() && levels.iter().all(|l| l == "auto" || l == "high");
    known.then(|| levels.iter().all(|l| l == "high"))
}

pub fn set_gpu_fast(on: bool) -> Result<(), String> {
    let files: Vec<_> = gpu_levels(Path::new("/sys/class/drm")).iter().map(|p| p.display().to_string()).collect();
    as_admin(&format!("echo {} | tee {}", if on { "high" } else { "auto" }, files.join(" ")))
}

/// Something the system runs that not everyone needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub name: &'static str,
    pub detail: &'static str,
    units: Vec<&'static str>,
    pub on: bool,
}

const WAIT_ONLINE: &str = "NetworkManager-wait-online.service";
const BLUETOOTH: &str = "bluetooth.service";
const SERVICES: [(&str, &str, &[&str]); 6] = [
    ("Bluetooth", "For wireless headphones, controllers, mice and keyboards", &[BLUETOOTH]),
    ("Printing", "For printers", &["cups.service", "cups.socket", "cups.path", "cups-browsed.service"]),
    ("Find nearby devices", "For printers, casting and sharing on your network", &["avahi-daemon.service", "avahi-daemon.socket"]),
    ("Mobile internet", "For SIM cards and USB modems", &["ModemManager.service"]),
    ("Docker", "For running containers", &["docker.service", "docker.socket"]),
    ("Wait for internet at startup", "Only needed for things like network drives. Your PC may start faster without it.", &[WAIT_ONLINE]),
];

fn services() -> Vec<Service> {
    let mut args = vec!["show", "-p", "Id,UnitFileState"];
    args.extend(SERVICES.iter().flat_map(|s| s.2));
    parse_services(&run("systemctl", &args).unwrap_or_default())
}

/// Leaves out what isn't installed.
fn parse_services(text: &str) -> Vec<Service> {
    let mut states = BTreeMap::new();
    for unit in text.split("\n\n") {
        let get = |key| unit.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='));
        if let (Some(id), Some(state @ ("enabled" | "disabled"))) = (get("Id"), get("UnitFileState")) {
            states.insert(id, state == "enabled");
        }
    }
    let known = SERVICES.iter().map(|&(name, detail, units)| {
        let units: Vec<_> = units.iter().copied().filter(|u| states.contains_key(u)).collect();
        let on = units.iter().any(|u| states[u]);
        Service { name, detail, units, on }
    });
    known.filter(|s| !s.units.is_empty()).collect()
}

pub fn set_service(service: &Service, on: bool) -> Result<(), String> {
    // Open connections have a colon in their name. One may be the mouse or keyboard in use.
    let connected = || fs::read_dir("/sys/class/bluetooth").is_ok_and(|d| d.flatten().any(|e| e.file_name().to_string_lossy().contains(':')));
    if !on && service.units.contains(&BLUETOOTH) && connected() {
        return Err("A Bluetooth device is connected. Disconnect it first.".into());
    }
    let verb = if on { "enable" } else { "disable" };
    // Starting this one now would only make the user wait.
    let now = if service.units.contains(&WAIT_ONLINE) { "" } else { " --now" };
    as_admin(&format!("systemctl {verb}{now} {}", service.units.join(" ")))
}

/// Keeps a power mode on until this is dropped. The mode from before then comes back by itself.
#[allow(dead_code)] // Only kept to be dropped.
pub struct Hold(Option<ChildStdin>);

impl Hold {
    pub fn new(mode: &str) -> Option<Self> {
        // `cat` runs until its input closes, which happens even if Rofiant crashes.
        let mut child = Command::new("powerprofilesctl")
            .args(["launch", "-p", mode, "-i", "Rofiant", "-r", "Automatic power mode", "cat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let input = child.stdin.take();
        // Finished programs stay in the process list until they're waited for.
        std::thread::spawn(move || child.wait());
        Some(Self(input))
    }
}

fn battery(supplies: &Path) -> Option<Battery> {
    let text = |p: PathBuf| fs::read_to_string(p).unwrap_or_default().trim().to_string();
    let device = fs::read_dir(supplies).ok()?.flatten().map(|e| e.path()).find(|d| {
        // Mice and headsets have batteries too, which are marked as a device's.
        text(d.join("type")) == "Battery" && text(d.join("scope")) != "Device" && d.join("capacity").exists()
    })?;
    let number = |name: &str| text(device.join(name)).parse::<u64>().ok().filter(|n| *n > 0);
    // Laptops measure in either energy or charge.
    let health = ["energy", "charge"].iter().find_map(|kind| {
        Some((number(&format!("{kind}_full"))? * 100 / number(&format!("{kind}_full_design"))?).min(100) as u32)
    });
    let mut battery = Battery {
        name: device.file_name()?.to_string_lossy().into_owned(),
        status: text(device.join("status")),
        percent: number("capacity").unwrap_or(0) as u32,
        health,
        cycles: number("cycle_count").map(|n| n as u32),
        limited: None,
    };
    let asks = |what: &str| {
        let answer = run("busctl", &["get-property", UPOWER, &battery.address(), UPOWER_DEVICE, what]).ok()?;
        Some(answer.trim() == "b true")
    };
    if asks("ChargeThresholdSupported") == Some(true) {
        battery.limited = asks("ChargeThresholdEnabled");
    }
    Some(battery)
}

const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_DEVICE: &str = "org.freedesktop.UPower.Device";

impl Battery {
    fn address(&self) -> String {
        let name: String = self.name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        format!("/org/freedesktop/UPower/devices/battery_{name}")
    }

    /// Stops charging early, usually at about 80%, which makes batteries last more years.
    pub fn set_limited(&self, on: bool) -> Result<(), String> {
        let on = if on { "true" } else { "false" };
        run("busctl", &["call", UPOWER, &self.address(), UPOWER_DEVICE, "EnableChargeThreshold", "b", on])
            .map(drop)
            .map_err(|e| format!("Couldn't change the charge limit: {e}"))
    }
}

pub fn set_mode(mode: &str) -> Result<(), String> {
    run("powerprofilesctl", &["set", mode]).map(drop)
}

pub fn xdg(var: &str, fallback: &str) -> Option<PathBuf> {
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::home_dir().filter(|h| h.is_absolute()).map(|h| h.join(fallback)))
}

fn startup_apps() -> Vec<Startup> {
    // Later folders override earlier ones that have the same file name.
    let dirs = env::var("XDG_CONFIG_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or("/etc/xdg".into());
    let mut dirs: Vec<PathBuf> = dirs.split(':').rev().map(PathBuf::from).collect();
    dirs.extend(xdg("XDG_CONFIG_HOME", ".config"));
    let mut found = BTreeMap::new();
    for dir in dirs {
        for e in fs::read_dir(dir.join("autostart")).into_iter().flatten().flatten() {
            if e.path().extension().is_some_and(|x| x == "desktop") {
                found.insert(e.file_name(), e.path());
            }
        }
    }
    let desktops = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let path = env::var_os("PATH").unwrap_or_default();
    found.into_values().filter_map(|p| {
        parse_startup(&fs::read_to_string(&p).ok()?, p, &desktops, &path)
    }).collect()
}

pub fn main_group(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines()
        .skip_while(|l| l.trim() != "[Desktop Entry]")
        .skip(1)
        .take_while(|l| !l.trim_start().starts_with('['))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
}

fn parse_startup(text: &str, source: PathBuf, desktops: &str, path: &OsStr) -> Option<Startup> {
    let get = |key| main_group(text).find(|(k, _)| *k == key).map(|(_, v)| v);
    // NoDisplay marks desktop plumbing such as the keyring. Turning it off breaks things.
    if get("NoDisplay") == Some("true") || get("Exec").is_none() {
        return None;
    }
    let matches_desktop = |allowed: &str| {
        desktops.split(':').filter(|d| !d.is_empty()).any(|d| allowed.split(';').any(|item| item == d))
    };
    if get("OnlyShowIn").is_some_and(|allowed| !matches_desktop(allowed))
        || get("NotShowIn").is_some_and(matches_desktop)
        || get("TryExec").is_some_and(|program| !can_execute(Path::new(program), path))
    {
        return None;
    }
    let off = get("Hidden") == Some("true") || get("X-GNOME-Autostart-enabled") == Some("false");
    Some(Startup { name: get("Name")?.to_string(), enabled: !off, source })
}

fn can_execute(program: &Path, path: &OsStr) -> bool {
    let executable = |p: &Path| {
        p.is_file() && CString::new(p.as_os_str().as_bytes()).is_ok_and(|path| {
            // Check execution permission for the current effective user.
            unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0 }
        })
    };
    if program.is_absolute() {
        executable(program)
    } else {
        program.file_name() == Some(program.as_os_str())
            && env::split_paths(path).any(|dir| executable(&dir.join(program)))
    }
}

fn with_enabled(text: &str, enabled: bool) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed == "[Desktop Entry]";
        }
        let key = line.split('=').next().unwrap_or("").trim();
        if inside && (key == "Hidden" || key == "X-GNOME-Autostart-enabled") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if trimmed == "[Desktop Entry]" {
            out.push_str(&format!("Hidden={}\n", !enabled));
        }
    }
    out
}

/// Writes a copy in the user's own folder, so system files are never touched.
pub fn set_startup(app: &Startup, enabled: bool) -> Result<(), String> {
    let dir = xdg("XDG_CONFIG_HOME", ".config").ok_or("Couldn't find your settings folder.")?.join("autostart");
    let write = || -> io::Result<()> {
        let text = with_enabled(&fs::read_to_string(&app.source)?, enabled);
        let name = app.source.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(&dir)?;
        let tmp = dir.join(".rofiant.tmp");
        fs::write(&tmp, text)?;
        fs::rename(tmp, dir.join(name))
    };
    write().map_err(|e| format!("Couldn't change {}: {e}", app.name))
}

/// Rofiant's own entry in the list of apps that open at login.
fn login_entry() -> Option<PathBuf> {
    let config = if cfg!(test) {
        // Tests must not change what opens on the developer's own PC.
        env::temp_dir().join(format!("rofiant-test-{}", std::process::id()))
    } else {
        xdg("XDG_CONFIG_HOME", ".config")?
    };
    Some(config.join("autostart/ca.rofiant.performance.desktop"))
}

pub fn opens_at_login() -> bool {
    let off = |text: &str| {
        main_group(text).any(|e| e == ("Hidden", "true") || e == ("X-GNOME-Autostart-enabled", "false"))
    };
    login_entry().and_then(|p| fs::read_to_string(p).ok()).is_some_and(|text| !off(&text))
}

pub fn open_at_login(on: bool) -> Result<(), String> {
    let path = login_entry().ok_or("Couldn't find your settings folder.")?;
    let write = || -> io::Result<()> {
        if !on {
            return fs::remove_file(&path);
        }
        // A percent sign has a meaning of its own here.
        let program = crate::update::program().map_err(io::Error::other)?.display().to_string().replace('%', "%%");
        fs::create_dir_all(path.parent().ok_or(io::ErrorKind::NotFound)?)?;
        fs::write(
            &path,
            format!(
                "[Desktop Entry]\nType=Application\nName=Rofiant\nExec=\"{program}\"\nIcon=ca.rofiant.performance\n"
            ),
        )
    };
    write().map_err(|e| format!("Couldn't change what opens at login: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_switch_round_trips() {
        let src = "[Desktop Entry]\nName=Chat\nExec=chat\nX-GNOME-Autostart-enabled=true\n[Desktop Action x]\nName=Other\nHidden=keep\n";
        let on = |t: &str| parse_startup(t, PathBuf::new(), "", OsStr::new("")).unwrap().enabled;
        assert!(on(src));
        let off = with_enabled(src, false);
        assert!(!on(&off));
        assert!(off.contains("Hidden=keep"), "other groups are left alone");
        assert!(on(&with_enabled(&off, true)));
        assert!(parse_startup("[Desktop Entry]\nName=Keys\nExec=k\nNoDisplay=true\n", PathBuf::new(), "", OsStr::new("")).is_none());
    }

    #[test]
    fn respects_desktop_and_executable_requirements() {
        let entry = "[Desktop Entry]\nName=Example\nExec=example\n";
        let parse = |extra: &str, desktops: &str| {
            parse_startup(&format!("{entry}{extra}"), PathBuf::new(), desktops, OsStr::new("/usr/bin"))
        };
        assert!(parse("OnlyShowIn=KDE;\n", "GNOME").is_none());
        assert!(parse("OnlyShowIn=KDE;\n", "Plasma:KDE").is_some());
        assert!(parse("NotShowIn=GNOME;\n", "GNOME").is_none());
        assert!(parse("TryExec=missing-rofiant-test-executable\n", "KDE").is_none());
    }

    #[test]
    fn reads_graphics_speed() {
        let dir = tempfile::tempdir().unwrap();
        let put = |card: &str, level: &str| {
            let device = dir.path().join(card).join("device");
            fs::create_dir_all(&device).unwrap();
            fs::write(device.join("power_dpm_force_performance_level"), level).unwrap();
        };
        let read = || gpu_fast(&gpu_levels(dir.path()));
        assert_eq!(read(), None);
        put("card1", "auto\n");
        put("card1-DP-1", "manual\n");
        assert_eq!(read(), Some(false));
        put("card1", "high\n");
        assert_eq!(read(), Some(true));
        put("card2", "manual\n");
        assert_eq!(read(), None, "overclocked");
    }

    #[test]
    fn reads_services() {
        let text = "Id=bluetooth.service\nUnitFileState=\n\nUnitFileState=disabled\nId=cups.service\n\nId=cups.socket\nUnitFileState=enabled\n\nId=docker.service\nUnitFileState=disabled\n";
        let found = parse_services(text);
        assert_eq!(found.iter().map(|s| (s.name, s.on)).collect::<Vec<_>>(), [("Printing", true), ("Docker", false)]);
        assert_eq!(found[0].units, ["cups.service", "cups.socket"]);
        assert!(set_service(&found[0], false).unwrap_err().ends_with("'systemctl disable --now cups.service cups.socket'"));
    }

    #[test]
    fn writes_commands_for_a_terminal() {
        let error = by_hand("echo 'it works'");
        let command = error.strip_prefix(NO_POPUP).unwrap().strip_prefix("sudo ").unwrap();
        assert_eq!(run("sh", &["-c", command]).unwrap(), "it works\n");
    }

    #[test]
    fn reads_checkup_tools() {
        let blame = "1min 2.5s update.service\n   5.1s dev-sda.device\n   2.345s net.service\n   900ms tiny.service\n";
        assert_eq!(parse_blame(blame), [("update".into(), "1min 2.5s".into()), ("net".into(), "2.345s".into())]);
        assert_eq!(percent_full("Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 9 8 1 93% /\n"), Some(93));
        assert_eq!(percent_full(""), None);
    }

    #[test]
    fn spots_a_limited_processor() {
        let dir = tempfile::tempdir().unwrap();
        let put = |path: &str, text: &str| {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        assert_eq!(processor_limit(dir.path()), None);
        put("cpufreq/policy0/cpuinfo_max_freq", "4000000\n");
        put("cpufreq/policy0/scaling_max_freq", "4000000\n");
        put("cpufreq/boost", "1\n");
        assert_eq!(processor_limit(dir.path()), Some(Limit::None));
        put("cpufreq/policy0/scaling_max_freq", "2000000\n");
        assert_eq!(processor_limit(dir.path()), Some(Limit::Capped));
        put("cpufreq/boost", "0\n");
        assert_eq!(processor_limit(dir.path()), Some(Limit::Boost));
        put("intel_pstate/no_turbo", "1\n");
        assert_eq!(processor_limit(dir.path()), Some(Limit::Turbo));
    }

    #[test]
    fn reads_memory_and_screen_speed() {
        let dmi = "E:MEMORY_DEVICE_0_SPEED_MTS=3600\nE:MEMORY_DEVICE_0_CONFIGURED_SPEED_MTS=2133\nE:MEMORY_DEVICE_1_PRESENT=0\n";
        assert_eq!(memory_speed(dmi), Some((2133, 3600)));
        assert_eq!(memory_speed(""), None);

        let wlr = "DP-1 \"A\"\n  Enabled: yes\n  Modes:\n    1920x1080 px, 60.000000 Hz (preferred, current)\n    1920x1080 px, 144.001007 Hz\n    1280x720 px, 240.000000 Hz\nDP-2 \"B\"\n  Modes:\n    800x600 px, 75.000000 Hz (current)\n";
        assert_eq!(slowest_screen(wlr), Some((60., 144.001007)));
        let x11 = "Screen 0: minimum 320 x 200\nDP-1 connected 2560x1440+0+0\n   2560x1440    164.83*+ 143.97    59.95\n   1920x1080     60.00\n";
        assert_eq!(slowest_screen(x11), Some((164.83, 164.83)));
        assert_eq!(slowest_screen("DP-1 off\n  Modes:\n    1920x1080 px, 60.0 Hz\n"), None);
    }

    #[test]
    fn spots_a_slow_slot() {
        let dir = tempfile::tempdir().unwrap();
        let link = |path: &str, now: &str, max: &str| {
            let path = dir.path().join(path);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("current_link_width"), now).unwrap();
            fs::write(path.join("max_link_width"), max).unwrap();
        };
        let drm = dir.path().join("drm");
        fs::create_dir_all(drm.join("card1")).unwrap();
        link("pci/board/port", "16\n", "16\n");
        link("pci/board/port/card", "16\n", "16\n");
        std::os::unix::fs::symlink(dir.path().join("pci/board/port/card"), drm.join("card1/device")).unwrap();
        link("pci/board", "4\n", "16\n");
        assert_eq!(gpu_slot(&drm), Some(true), "the board being wider is fine");
        link("pci/board/port", "4\n", "16\n");
        assert_eq!(gpu_slot(&drm), Some(false));
    }

    #[test]
    #[ignore = "changes the power mode for a moment"]
    fn holds_the_fastest_mode() {
        let mode = || run("powerprofilesctl", &["get"]).unwrap().trim().to_string();
        let wait = || std::thread::sleep(std::time::Duration::from_secs(2));
        let before = mode();
        let hold = Hold::new("performance");
        wait();
        assert_eq!(mode(), "performance");
        drop(hold);
        wait();
        assert_eq!(mode(), before);
    }

    #[test]
    fn scores_problems() {
        let check = |name| Check { name, good: false, detail: String::new(), command: None };
        let (bar, disk, power) = (check("Resizable BAR"), check("Disk space"), check("Power mode"));
        assert_eq!(score(&[]), (100, "Great"));
        assert_eq!(score(&[&bar]), (95, "Great"));
        assert_eq!(score(&[&bar, &disk]), (70, "Good"));
        assert_eq!(score(&[&disk, &power]), (55, "Could be better"));
        assert_eq!(score(&[&disk; 9]).0, 0);
    }

    #[test]
    fn reads_batteries() {
        let dir = tempfile::tempdir().unwrap();
        let put = |path: &str, text: &str| {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        for (file, value) in [("type", "Battery"), ("scope", "Device"), ("capacity", "50")] {
            put(&format!("mouse/{file}"), value);
        }
        assert_eq!(battery(dir.path()), None, "a mouse isn't a laptop");
        for (file, value) in [
            ("type", "Battery\n"),
            ("status", "Discharging\n"),
            ("capacity", "76\n"),
            ("charge_full", "4100000\n"),
            ("charge_full_design", "5000000\n"),
            ("cycle_count", "0\n"),
        ] {
            put(&format!("rofiant-test/{file}"), value);
        }
        let found = battery(dir.path()).unwrap();
        assert_eq!((found.percent, found.health, found.cycles), (76, Some(82), None));
        assert_eq!(found.address(), "/org/freedesktop/UPower/devices/battery_rofiant_test");
    }

    #[test]
    fn reads_power_modes() {
        let t = "* performance:\n    CpuDriver:\tamd_pstate\n\n  balanced:\n    PlatformDriver:\tplaceholder\n\n  power-saver:\n";
        let (modes, mode) = parse_modes(t);
        assert_eq!(modes, ["power-saver", "balanced", "performance"]);
        assert_eq!(mode, "performance");
        assert!(parse_modes("").0.is_empty());
    }
}

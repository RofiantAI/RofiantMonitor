//! Reading the graphics card. Each maker's driver shares different things.
use crate::monitor::{Gpu, number};
use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, c_char, c_int, c_uint, c_void},
    fs, mem,
    path::{Path, PathBuf},
    time::Instant,
};

pub struct Reader {
    nvidia: Option<Nvidia>,
    /// Seconds until trying again, after it didn't work.
    nvidia_wait: u32,
    intel: Intel,
}

impl Reader {
    pub fn new() -> Self {
        Self { nvidia: None, nvidia_wait: 0, intel: Intel::default() }
    }

    /// The card with the most memory, which skips the one built into the processor.
    pub fn read(&mut self) -> Option<Gpu> {
        let cards = cards(Path::new("/sys/class/drm"));
        let awake = |c: &&PathBuf| !asleep(c);
        let amd = cards.iter().filter(awake).filter_map(|c| read_amd(c));
        let nvidia = self.read_nvidia();
        let intel = cards.iter().filter(awake).any(|c| text(&c.join("vendor")) == "0x8086");
        let intel = if intel { self.intel.read(Path::new("/proc")) } else { None };
        amd.chain(nvidia).chain(intel).max_by_key(|g| g.mem_total)
    }

    fn read_nvidia(&mut self) -> Option<Gpu> {
        if !may_read_nvidia(Path::new("/sys")) {
            // Dropping it lets go of the card, so that it can sleep.
            self.nvidia = None;
            return None;
        }
        if self.nvidia_wait > 0 {
            self.nvidia_wait -= 1;
            return None;
        }
        if self.nvidia.is_none() {
            self.nvidia = Nvidia::load(c"libnvidia-ml.so.1");
        }
        let found = self.nvidia.as_ref().and_then(Nvidia::read);
        if found.is_none() {
            // A missing driver rarely turns up, but one can fail for a moment.
            (self.nvidia, self.nvidia_wait) = (None, 60);
        }
        found
    }
}

/// Names for problem reports.
pub fn names() -> String {
    let mut all: Vec<String> = cards(Path::new("/sys/class/drm"))
        .iter()
        .filter_map(|c| match text(&c.join("vendor")).as_str() {
            "0x1002" => Some("AMD".into()),
            "0x8086" => Some("Intel".into()),
            _ => None,
        })
        .collect();
    for gpu in list(Path::new("/proc/driver/nvidia/gpus")) {
        let info = text(&gpu.join("information"));
        let model = info.lines().find_map(|l| l.strip_prefix("Model:"));
        all.push(format!("NVIDIA {}", model.unwrap_or("").trim().trim_start_matches("NVIDIA ")));
    }
    all.join(", ")
}

fn list(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default().trim().to_string()
}

fn cards(drm: &Path) -> Vec<PathBuf> {
    list(drm)
        .into_iter()
        // Monitors are listed here too, as card1-DP-1. They'd count the card twice. So would renderD128.
        .filter(|p| p.file_name().is_some_and(|n| {
            let n = n.to_string_lossy();
            n.starts_with("card") && !n.contains('-')
        }))
        .map(|p| p.join("device"))
        .collect()
}

/// Reading a sleeping laptop card would wake it and drain the battery.
fn asleep(device: &Path) -> bool {
    text(&device.join("power/runtime_status")) == "suspended"
}

fn read_amd(device: &Path) -> Option<Gpu> {
    let temp = list(&device.join("hwmon")).iter().find_map(|h| number(&h.join("temp1_input")));
    Some(Gpu {
        busy: number(&device.join("gpu_busy_percent"))? as f32,
        mem_used: number(&device.join("mem_info_vram_used"))?,
        mem_total: number(&device.join("mem_info_vram_total"))?,
        temp: temp.map(|t| t as f32 / 1000.),
    })
}

/// Whether there's an NVIDIA card that's fine to read.
fn may_read_nvidia(sys: &Path) -> bool {
    let cards: Vec<PathBuf> = list(&sys.join("bus/pci/devices"))
        .into_iter()
        .filter(|d| text(&d.join("vendor")) == "0x10de" && text(&d.join("class")).starts_with("0x03"))
        .collect();
    // Reading a card every second stops it from going to sleep.
    let sleepy = cards.iter().any(|d| text(&d.join("power/control")) == "auto");
    !cards.is_empty() && !cards.iter().any(|d| asleep(d)) && !(sleepy && on_battery(sys))
}

pub fn on_battery(sys: &Path) -> bool {
    list(&sys.join("class/power_supply")).iter().any(|p| {
        // Mice and headsets have batteries too, which are marked as a device's.
        text(&p.join("type")) == "Battery"
            && text(&p.join("scope")) != "Device"
            && text(&p.join("status")) == "Discharging"
    })
}

/// NVIDIA's driver library, as used by nvidia-smi. Every call returns 0 if it worked.
/// Cards are pointers that are only handed back to the library.
struct Nvidia {
    shutdown: unsafe extern "C" fn() -> c_int,
    count: unsafe extern "C" fn(*mut c_uint) -> c_int,
    card: unsafe extern "C" fn(c_uint, *mut *mut c_void) -> c_int,
    /// Percent busy: the card, then its memory.
    usage: unsafe extern "C" fn(*mut c_void, *mut [c_uint; 2]) -> c_int,
    /// Bytes: total, free, then used.
    memory: unsafe extern "C" fn(*mut c_void, *mut [u64; 3]) -> c_int,
    temp: unsafe extern "C" fn(*mut c_void, c_uint, *mut c_uint) -> c_int,
}

impl Nvidia {
    fn load(library: &CStr) -> Option<Self> {
        // The types match nvml.h, and the library is never unloaded, so the functions stay valid.
        unsafe {
            let library = libc::dlopen(library.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if library.is_null() {
                return None;
            }
            let find = |name: &CStr| {
                let found = libc::dlsym(library, name.as_ptr() as *const c_char);
                (!found.is_null()).then_some(found)
            };
            let this = Self {
                shutdown: mem::transmute::<*mut c_void, unsafe extern "C" fn() -> c_int>(find(c"nvmlShutdown")?),
                count: mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_uint) -> c_int>(
                    find(c"nvmlDeviceGetCount_v2")?,
                ),
                card: mem::transmute::<*mut c_void, unsafe extern "C" fn(c_uint, *mut *mut c_void) -> c_int>(
                    find(c"nvmlDeviceGetHandleByIndex_v2")?,
                ),
                usage: mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut [c_uint; 2]) -> c_int>(
                    find(c"nvmlDeviceGetUtilizationRates")?,
                ),
                memory: mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, *mut [u64; 3]) -> c_int>(
                    find(c"nvmlDeviceGetMemoryInfo")?,
                ),
                temp: mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void, c_uint, *mut c_uint) -> c_int>(
                    find(c"nvmlDeviceGetTemperature")?,
                ),
            };
            let start = mem::transmute::<*mut c_void, unsafe extern "C" fn() -> c_int>(find(c"nvmlInit_v2")?);
            if start() != 0 {
                // It never started, so it mustn't be shut down.
                mem::forget(this);
                return None;
            }
            Some(this)
        }
    }

    fn read(&self) -> Option<Gpu> {
        let mut count = 0;
        // Each call only writes to the variable it's given, which is the size it expects.
        unsafe {
            if (self.count)(&mut count) != 0 {
                return None;
            }
            (0..count)
                .filter_map(|i| {
                    let mut card = std::ptr::null_mut();
                    let (mut usage, mut memory, mut temp) = ([0; 2], [0; 3], 0);
                    if (self.card)(i, &mut card) != 0
                        || (self.usage)(card, &mut usage) != 0
                        || (self.memory)(card, &mut memory) != 0
                    {
                        return None;
                    }
                    let hot = (self.temp)(card, 0, &mut temp) == 0;
                    Some(Gpu {
                        busy: usage[0] as f32,
                        mem_total: memory[0],
                        mem_used: memory[2],
                        temp: hot.then_some(temp as f32),
                    })
                })
                .max_by_key(|g| g.mem_total)
        }
    }
}

impl Drop for Nvidia {
    fn drop(&mut self) {
        // Only exists if it started.
        unsafe { (self.shutdown)() };
    }
}

/// Intel only says how long each app has kept each part of the card busy, so those get added up.
/// Other users' apps can't be seen, and neither can the card's memory.
#[derive(Default)]
struct Intel {
    files: Vec<PathBuf>,
    reads: usize,
    last: Option<(Instant, HashMap<Part, Work>)>,
}

/// Card, app and part of the card.
type Part = (String, String, String);

#[derive(Clone, Copy)]
struct Work {
    busy: u64,
    /// What `busy` is out of. None if it's in nanoseconds.
    total: Option<u64>,
    /// How many of this part the card has.
    copies: u64,
}

impl Intel {
    fn read(&mut self, proc: &Path) -> Option<Gpu> {
        // Looking through every app's open files is slow, and they rarely change.
        if self.reads.is_multiple_of(5) {
            self.files = list(proc)
                .iter()
                .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().bytes().all(|b| b.is_ascii_digit())))
                .flat_map(|p| list(&p.join("fd")))
                .filter(|fd| fs::read_link(fd).is_ok_and(|to| to.starts_with("/dev/dri")))
                .filter_map(|fd| Some(fd.parent()?.with_file_name("fdinfo").join(fd.file_name()?)))
                .collect();
        }
        self.reads += 1;
        let now = Instant::now();
        // An app can list the same work more than once, which the map removes.
        let work: HashMap<Part, Work> =
            self.files.iter().filter_map(|f| fs::read_to_string(f).ok()).flat_map(|t| parse_work(&t)).collect();
        let nothing = work.is_empty();
        let (before, old) = self.last.replace((now, work))?;
        if nothing {
            return None;
        }
        let (_, work) = self.last.as_ref()?;
        Some(Gpu { busy: busiest(&old, work, (now - before).as_nanos() as f64), ..Default::default() })
    }
}

/// Percent use of the busiest part of any card.
fn busiest(old: &HashMap<Part, Work>, new: &HashMap<Part, Work>, nanoseconds: f64) -> f32 {
    let mut parts: HashMap<(&str, &str), f64> = HashMap::new();
    for (key, now) in new {
        let Some(then) = old.get(key) else { continue };
        let time = match (now.total, then.total) {
            (Some(now), Some(then)) => now.saturating_sub(then) as f64,
            _ => nanoseconds,
        };
        if time > 0. {
            *parts.entry((&key.0, &key.2)).or_default() +=
                now.busy.saturating_sub(then.busy) as f64 / time / now.copies as f64;
        }
    }
    (parts.into_values().fold(0., f64::max) * 100.).min(100.) as f32
}

fn parse_work(text: &str) -> Vec<(Part, Work)> {
    let lines: HashMap<&str, &str> =
        text.lines().filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim(), v.trim())).collect();
    let get = |key: &str| lines.get(key).copied();
    let value = |key: &str| get(key)?.split_whitespace().next()?.parse::<u64>().ok();
    let prefix = match get("drm-driver") {
        Some("i915") => "drm-engine-",
        // Newer cards count clock cycles instead of time.
        Some("xe") => "drm-cycles-",
        _ => return Vec::new(),
    };
    let names: HashSet<&str> = lines
        .keys()
        .filter_map(|k| k.strip_prefix(prefix))
        .filter(|name| !name.starts_with("capacity-"))
        .collect();
    names
        .into_iter()
        .filter_map(|name| {
            let total = if prefix == "drm-cycles-" { Some(value(&format!("drm-total-cycles-{name}"))?) } else { None };
            let copies = value(&format!("drm-engine-capacity-{name}")).unwrap_or(1).max(1);
            let part = (get("drm-pdev").unwrap_or("").into(), get("drm-client-id")?.into(), name.into());
            Some((part, Work { busy: value(&format!("{prefix}{name}"))?, total, copies }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::CString, os::unix::fs::symlink, process::Command};

    fn put(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn reads_nvidia() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "fake.c", r#"
            static int on;
            int nvmlInit_v2(void) { on = 1; return 0; }
            int nvmlShutdown(void) { on = 0; return 0; }
            int nvmlDeviceGetCount_v2(unsigned *n) { *n = 3; return on ? 0 : 1; }
            int nvmlDeviceGetHandleByIndex_v2(unsigned i, void **d) { *d = (void *)(long)(i + 1); return 0; }
            int nvmlDeviceGetUtilizationRates(void *d, struct { unsigned gpu, memory; } *u) {
                u->gpu = 40 + (long)d; u->memory = 7; return (long)d == 3;
            }
            int nvmlDeviceGetMemoryInfo(void *d, struct { unsigned long long total, free, used; } *m) {
                m->total = 1000 * (long)d; m->free = 600; m->used = 400; return 0;
            }
            int nvmlDeviceGetTemperature(void *d, int sensor, unsigned *t) { *t = 61; return sensor; }
        "#);
        let library = dir.path().join("fake.so");
        let mut build = Command::new("cc");
        build.args(["-w", "-shared", "-fPIC", "-o"]).arg(&library).arg(dir.path().join("fake.c"));
        assert!(build.status().unwrap().success());
        let nvidia = Nvidia::load(&CString::new(library.to_str().unwrap()).unwrap()).unwrap();
        // The third is the biggest, but doesn't share its use.
        let gpu = nvidia.read().unwrap();
        assert_eq!((gpu.busy, gpu.mem_total, gpu.mem_used, gpu.temp), (42., 2000, 400, Some(61.)));
        unsafe { (nvidia.shutdown)() };
        assert!(nvidia.read().is_none(), "a driver that stopped");
        assert!(Nvidia::load(c"no-such-library.so").is_none());
    }

    #[test]
    fn lets_nvidia_sleep_on_battery() {
        let dir = tempfile::tempdir().unwrap();
        let sys = dir.path();
        assert!(!may_read_nvidia(sys), "no card");
        let card = "bus/pci/devices/0000:01:00.0";
        put(sys, &format!("{card}/vendor"), "0x10de\n");
        put(sys, &format!("{card}/class"), "0x040300\n");
        assert!(!may_read_nvidia(sys), "that's its sound output");
        put(sys, &format!("{card}/class"), "0x030000\n");
        assert!(may_read_nvidia(sys));
        put(sys, &format!("{card}/power/control"), "auto\n");
        put(sys, "class/power_supply/mouse/type", "Battery\n");
        put(sys, "class/power_supply/mouse/scope", "Device\n");
        put(sys, "class/power_supply/mouse/status", "Discharging\n");
        assert!(may_read_nvidia(sys));
        put(sys, "class/power_supply/BAT0/type", "Battery\n");
        put(sys, "class/power_supply/BAT0/status", "Discharging\n");
        assert!(!may_read_nvidia(sys));
        put(sys, "class/power_supply/BAT0/status", "Charging\n");
        assert!(may_read_nvidia(sys));
        put(sys, &format!("{card}/power/runtime_status"), "suspended\n");
        assert!(!may_read_nvidia(sys));
    }

    #[test]
    fn adds_up_intel_apps() {
        let app = |client: u32, render: u64, video: u64| {
            parse_work(&format!(
                "drm-driver:\ti915\ndrm-client-id:\t{client}\ndrm-pdev:\t0000:00:02.0\ndrm-engine-render:\t{render} ns\n\
                 drm-engine-video:\t{video} ns\ndrm-engine-capacity-video:\t2\n"
            ))
        };
        let all = |apps: Vec<Vec<(Part, Work)>>| apps.into_iter().flatten().collect::<HashMap<_, _>>();
        let old = all(vec![app(1, 0, 0), app(2, 500, 0)]);
        // The third just opened, so there's nothing to compare it with. The first is listed twice.
        let new = all(vec![app(1, 300, 800), app(1, 300, 800), app(2, 800, 0), app(3, 900, 0)]);
        assert_eq!(busiest(&old, &new, 1000.).round(), 60.);

        let xe = |cycles: u64, total: u64| {
            all(vec![parse_work(&format!(
                "drm-driver:\txe\ndrm-client-id:\t1\ndrm-pdev:\tx\ndrm-cycles-rcs:\t{cycles}\ndrm-total-cycles-rcs:\t{total}\n"
            ))])
        };
        assert_eq!(busiest(&xe(0, 0), &xe(75, 100), 1.).round(), 75.);
        assert!(parse_work("drm-driver:\tamdgpu\ndrm-client-id:\t1\ndrm-engine-gfx:\t5 ns\n").is_empty());
    }

    #[test]
    fn finds_intel_apps() {
        let dir = tempfile::tempdir().unwrap();
        let proc = dir.path();
        let info = "drm-driver:\ti915\ndrm-client-id:\t1\ndrm-engine-render:\t";
        put(proc, "42/fdinfo/7", &format!("{info}0 ns\n"));
        fs::create_dir_all(proc.join("42/fd")).unwrap();
        symlink("/dev/dri/renderD128", proc.join("42/fd/7")).unwrap();
        symlink("/dev/null", proc.join("42/fd/8")).unwrap();
        let mut intel = Intel::default();
        assert!(intel.read(proc).is_none(), "needs two readings");
        assert_eq!(intel.files.len(), 1);
        put(proc, "42/fdinfo/7", &format!("{info}{} ns\n", u64::MAX / 2));
        assert_eq!(intel.read(proc).unwrap().busy, 100.);
        put(proc, "42/fdinfo/7", "drm-driver:\ti915\n");
        assert!(intel.read(proc).is_none(), "old drivers don't say");
    }
}

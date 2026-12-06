use std::{collections::BTreeMap, env, ffi::{CString, OsStr}, fs, io, os::unix::ffi::OsStrExt, path::{Path, PathBuf}, process::Command};

#[derive(Clone, Default)]
pub struct State {
    /// Power modes this PC offers, and the active one. Empty if unsupported.
    pub modes: Vec<String>,
    pub mode: String,
    pub startup: Vec<Startup>,
    pub trash: u64,
    pub thumbnails: u64,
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
    /// A command that fixes it.
    pub command: Option<&'static str>,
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
        trash: trash_dir().map_or(0, |p| size(&p)),
        thumbnails: thumbnail_dir().map_or(0, |p| size(&p)),
    }
}

fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd).args(args).env("LC_ALL", "C").output().map_err(|e| format!("{cmd}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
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
            Some("sudo systemctl enable --now fstrim.timer"),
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
        let fast = mode != "power-saver";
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

pub fn set_mode(mode: &str) -> Result<(), String> {
    run("powerprofilesctl", &["set", mode]).map(drop)
}

pub fn xdg(var: &str, fallback: &str) -> Option<PathBuf> {
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::home_dir().filter(|h| h.is_absolute()).map(|h| h.join(fallback)))
}

fn trash_dir() -> Option<PathBuf> {
    Some(xdg("XDG_DATA_HOME", ".local/share")?.join("Trash/files"))
}

fn thumbnail_dir() -> Option<PathBuf> {
    Some(xdg("XDG_CACHE_HOME", ".cache")?.join("thumbnails"))
}

fn size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else { return 0 };
    entries
        .flatten()
        .filter_map(|e| Some((e.path(), e.metadata().ok()?)))
        // DirEntry::metadata doesn't follow links, so this can't leave the folder.
        .map(|(p, m)| if m.is_dir() { size(&p) } else { m.len() })
        .sum()
}

pub fn empty_trash() -> Result<(), String> {
    run("gio", &["trash", "--empty"]).map(drop)
}

pub fn clear_thumbnails() -> Result<(), String> {
    let dir = thumbnail_dir().ok_or("Couldn't find your cache folder.")?;
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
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
    fn reads_checkup_tools() {
        let blame = "1min 2.5s update.service\n   5.1s dev-sda.device\n   2.345s net.service\n   900ms tiny.service\n";
        assert_eq!(parse_blame(blame), [("update".into(), "1min 2.5s".into()), ("net".into(), "2.345s".into())]);
        assert_eq!(percent_full("Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 9 8 1 93% /\n"), Some(93));
        assert_eq!(percent_full(""), None);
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


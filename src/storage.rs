//! What's using disk space, and what's safe to clear.
use crate::optimize::{run, xdg};
use std::{
    cmp::Reverse,
    collections::HashSet,
    env, fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};

/// Smaller files aren't worth listing.
const BIG: u64 = 100 << 20;

#[derive(Clone, Default)]
pub struct State {
    /// Name, bytes used and bytes in total.
    pub drives: Vec<(&'static str, u64, u64)>,
    /// Biggest first.
    pub games: Vec<(String, u64)>,
    pub leftovers: Vec<(Leftover, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Leftover {
    Trash,
    Previews,
    /// Downloaded packages, by what manages them.
    Paccache,
    Apt,
    Crashes,
    Flatpak,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub size: u64,
    pub folder: bool,
}

pub fn load() -> State {
    let bytes = crate::monitor::bytes;
    let exists = |p: &str| Path::new(p).exists();
    let mut leftovers = vec![
        (Leftover::Trash, trash_dir().map_or(0, |p| size(&p))),
        (Leftover::Previews, previews_dir().map_or(0, |p| size(&p))),
    ]
    .into_iter()
    .map(|(kind, size)| (kind, bytes(size)))
    .collect::<Vec<_>>();
    if exists("/usr/bin/paccache") {
        if let Some(size) = run("paccache", &["-dk1"]).ok().and_then(|t| reclaimable(&t)) {
            leftovers.push((Leftover::Paccache, size));
        }
    } else if exists("/usr/bin/apt-get") {
        leftovers.push((Leftover::Apt, bytes(size(Path::new("/var/cache/apt/archives")))));
    }
    let crashes = size(Path::new(CRASHES));
    if crashes > 0 {
        leftovers.push((Leftover::Crashes, bytes(crashes)));
    }
    if exists("/usr/bin/flatpak") {
        // It won't say how big they are.
        leftovers.push((Leftover::Flatpak, String::new()));
    }
    let home = home();
    State {
        drives: drives(&run("df", &["-P", "-k", "/", &home.to_string_lossy()]).unwrap_or_default()),
        games: games(&home),
        leftovers,
    }
}

const CRASHES: &str = "/var/lib/systemd/coredump";

impl Leftover {
    pub fn title(self) -> &'static str {
        match self {
            Self::Trash => "Trash",
            Self::Previews => "Picture previews",
            Self::Paccache | Self::Apt => "Old updates",
            Self::Crashes => "Crash reports",
            Self::Flatpak => "Unused Flatpak parts",
        }
    }

    /// What to ask before clearing it.
    pub fn question(self) -> (&'static str, &'static str) {
        match self {
            Self::Trash => (
                "Empty the trash?",
                "This permanently deletes everything in it, including trash on connected drives.",
            ),
            Self::Previews => {
                ("Clear picture previews?", "Your pictures stay. Previews are made again when you open a folder.")
            }
            Self::Paccache => (
                "Clear old updates?",
                "Keeps the newest copy of each package. The older ones are only for undoing an update.",
            ),
            Self::Apt => ("Clear old updates?", "These are already installed. They download again if they're needed."),
            Self::Crashes => {
                ("Clear crash reports?", "They're only useful for working out why an app crashed in the past.")
            }
            Self::Flatpak => {
                ("Remove unused Flatpak parts?", "Apps you still have keep everything they need. Your files stay.")
            }
        }
    }

    pub fn clear(self) -> Result<(), String> {
        if cfg!(test) {
            // Tests must not delete the developer's own files.
            return Err("Not while testing".into());
        }
        match self {
            Self::Trash => run("gio", &["trash", "--empty"]).map(drop),
            Self::Previews => match fs::remove_dir_all(previews_dir().ok_or("Couldn't find your cache folder.")?) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
            Self::Paccache => as_admin(&["/usr/bin/paccache", "-rk1"]),
            Self::Apt => as_admin(&["/usr/bin/apt-get", "clean"]),
            Self::Crashes => as_admin(&["/usr/bin/find", CRASHES, "-type", "f", "-name", "core.*", "-delete"]),
            Self::Flatpak => run("flatpak", &["uninstall", "--unused", "-y", "--noninteractive"]).map(drop),
        }
    }
}

/// Asks for your password first.
fn as_admin(command: &[&str]) -> Result<(), String> {
    let done = Command::new("pkexec").args(command).output().map_err(|_| "This needs pkexec. Install polkit.")?;
    match done.status.code() {
        Some(0) => Ok(()),
        Some(126 | 127) => Err("It wasn't allowed, so nothing was cleared.".into()),
        _ => Err(format!("Couldn't clear it: {}", String::from_utf8_lossy(&done.stderr).trim())),
    }
}

pub fn home() -> PathBuf {
    if cfg!(test) {
        // The developer's own files would take a while to look through.
        return env::temp_dir().join(format!("rofiant-test-{}", std::process::id()));
    }
    env::home_dir().unwrap_or("/".into())
}

fn trash_dir() -> Option<PathBuf> {
    Some(xdg("XDG_DATA_HOME", ".local/share")?.join("Trash/files"))
}

fn previews_dir() -> Option<PathBuf> {
    Some(xdg("XDG_CACHE_HOME", ".cache")?.join("thumbnails"))
}

/// What paccache says it would free.
fn reclaimable(text: &str) -> Option<String> {
    let size = text.split_once("disk space saved: ")?.1.split_once(')')?.0;
    Some(size.replace("iB", "B"))
}

fn drives(df: &str) -> Vec<(&'static str, u64, u64)> {
    let mut seen = HashSet::new();
    ["Your PC", "Your files"]
        .into_iter()
        .zip(df.lines().skip(1))
        .filter_map(|(name, line)| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let used = f.get(2)?.parse::<u64>().ok()? * 1024;
            let free = f.get(3)?.parse::<u64>().ok()? * 1024;
            // The same drive when your files aren't on one of their own.
            seen.insert(f[0]).then_some((name, used, used + free))
        })
        .collect()
}

fn games(home: &Path) -> Vec<(String, u64)> {
    let mut libraries = HashSet::new();
    for steam in [".local/share/Steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam"] {
        let list = fs::read_to_string(home.join(steam).join("steamapps/libraryfolders.vdf")).unwrap_or_default();
        libraries.extend(values(&list, "path").into_iter().filter_map(|p| Path::new(p).canonicalize().ok()));
    }
    let mut found: Vec<(String, u64)> = libraries
        .iter()
        .filter_map(|l| fs::read_dir(l.join("steamapps")).ok())
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "acf"))
        .filter_map(|e| {
            let text = fs::read_to_string(e.path()).ok()?;
            let name = values(&text, "name").first()?.to_string();
            // Steam's own tools for running games.
            let tool = ["Proton ", "Steam Linux Runtime", "Steamworks "].iter().any(|t| name.starts_with(t));
            let size = values(&text, "SizeOnDisk").first()?.parse().ok()?;
            (!tool && size > 0).then_some((name, size))
        })
        .collect();
    found.sort_by_key(|g| Reverse(g.1));
    found
}

/// Every value of a key in one of Steam's files.
fn values<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.split('"').skip(1).step_by(2);
            (parts.next()? == key).then(|| parts.next())?
        })
        .collect()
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

/// What's in a folder, and the big files anywhere inside it. Both start with the biggest.
pub fn scan(folder: &Path) -> (Vec<Item>, Vec<Item>) {
    let (mut items, mut files) = (Vec::new(), Vec::new());
    let Ok(drive) = fs::metadata(folder).map(|m| m.dev()) else { return (items, files) };
    let mut counted = HashSet::new();
    for e in fs::read_dir(folder).into_iter().flatten().flatten() {
        let mut item = Item { path: e.path(), size: 0, folder: false };
        let mut left = vec![e];
        while let Some(e) = left.pop() {
            // Doesn't follow links. Other drives have space of their own.
            let Ok(m) = e.metadata() else { continue };
            if m.dev() != drive {
                continue;
            }
            let path = e.path();
            if m.is_dir() {
                item.folder |= path == item.path;
                left.extend(fs::read_dir(&path).into_iter().flatten().flatten());
            }
            // A file can be in several places at once while only taking up space once.
            if m.nlink() > 1 && !m.is_dir() && !counted.insert(m.ino()) {
                continue;
            }
            let size = m.blocks() * 512;
            item.size += size;
            if m.is_file() && size >= BIG && is_personal(path.strip_prefix(folder).unwrap_or(&path)) {
                files.push(Item { path, size, folder: false });
            }
        }
        items.push(item);
    }
    for list in [&mut items, &mut files] {
        list.sort_by_key(|i| Reverse(i.size));
        list.truncate(10);
    }
    items.retain(|i| i.size >= 1 << 20);
    (items, files)
}

/// Deleting an app's or game's files by hand would break it.
fn is_personal(path: &Path) -> bool {
    path.iter().all(|part| !part.to_string_lossy().starts_with('.') && part != "steamapps")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_uses_space() {
        let dir = tempfile::tempdir().unwrap();
        let put = |path: &str, mb: usize| {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, vec![1; mb << 20]).unwrap();
        };
        put("videos/holiday/beach.mp4", 101);
        put("videos/short.mp4", 2);
        put(".cache/app/data", 102);
        put("tiny.txt", 0);
        fs::hard_link(dir.path().join("videos/holiday/beach.mp4"), dir.path().join("videos/again.mp4")).unwrap();
        std::os::unix::fs::symlink("/usr", dir.path().join("videos/link")).unwrap();
        let (items, files) = scan(dir.path());
        let names: Vec<_> = items.iter().map(|i| i.path.file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(names, ["videos", ".cache"]);
        assert!(items.iter().all(|i| i.folder));
        assert!((102 << 20..106 << 20).contains(&items[0].size), "counted once, without the link");
        assert_eq!(files.len(), 1, "hidden files are left out");
        assert!(scan(Path::new("/no-such-folder")).0.is_empty());
    }

    #[test]
    fn finds_games() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join(".local/share/Steam/steamapps");
        fs::create_dir_all(&apps).unwrap();
        let root = apps.parent().unwrap().display();
        fs::write(apps.join("libraryfolders.vdf"), format!("\"0\"\n{{\n\t\"path\"\t\t\"{root}\"\n}}\n")).unwrap();
        let game = |id: &str, name: &str, size: &str| {
            let text = format!("\"AppState\"\n{{\n\t\"name\"\t\t\"{name}\"\n\t\"SizeOnDisk\"\t\t\"{size}\"\n}}\n");
            fs::write(apps.join(format!("appmanifest_{id}.acf")), text).unwrap();
        };
        game("1", "Small", "5");
        game("2", "Big", "500");
        game("3", "Proton 9.0", "900");
        assert_eq!(games(dir.path()), [("Big".to_string(), 500), ("Small".to_string(), 5)]);
    }

    #[test]
    fn reads_space() {
        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/a 100 40 50 45% /\n";
        assert_eq!(drives(&format!("{df}/dev/a 100 40 50 45% /\n")), [("Your PC", 40960, 92160)]);
        assert_eq!(drives(&format!("{df}/dev/b 100 10 80 12% /home\n")).len(), 2);
        let text = "==> finished dry run: 56 candidates (disk space saved: 1.07 GiB)\n";
        assert_eq!(reclaimable(text).as_deref(), Some("1.07 GB"));
        assert_eq!(reclaimable("==> no candidate packages found for pruning\n"), None);
    }
}

//! Friendly names and icons for running programs, from the installed apps' menu entries.
use crate::optimize::{main_group, xdg};
use std::{collections::HashMap, env, fs, path::{Path, PathBuf}};

#[derive(Clone)]
pub struct App {
    pub name: String,
    pub icon: Option<PathBuf>,
}

/// Keyed by lowercase program name.
pub fn installed() -> HashMap<String, App> {
    let system = env::var("XDG_DATA_DIRS").ok().filter(|s| !s.is_empty());
    let system = system.unwrap_or("/usr/local/share:/usr/share".into());
    let mut dirs: Vec<PathBuf> = xdg("XDG_DATA_HOME", ".local/share").into_iter().collect();
    dirs.extend(system.split(':').map(PathBuf::from));

    let mut best: HashMap<String, (usize, App)> = HashMap::new();
    for dir in &dirs {
        for e in fs::read_dir(dir.join("applications")).into_iter().flatten().flatten() {
            let Ok(text) = fs::read_to_string(e.path()) else { continue };
            let Some(entry) = parse(&text) else { continue };
            // The plainest command is the app itself. Longer ones open a game or a page in it.
            if best.get(&entry.program).is_none_or(|(words, _)| entry.words < *words) {
                let icon = entry.icon.and_then(|i| find_icon(&dirs, &i));
                best.insert(entry.program, (entry.words, App { name: entry.name, icon }));
            }
        }
    }
    best.into_iter().map(|(program, (_, app))| (program, app)).collect()
}

struct Entry {
    program: String,
    words: usize,
    name: String,
    icon: Option<String>,
}

fn parse(text: &str) -> Option<Entry> {
    // These run many different apps, so the name would be wrong.
    const LAUNCHERS: [&str; 10] =
        ["flatpak", "sh", "bash", "python", "python3", "electron", "java", "wine", "xdg-open", "gtk-launch"];
    let get = |key| main_group(text).find(|(k, _)| *k == key).map(|(_, v)| v);
    if get("NoDisplay") == Some("true") {
        return None;
    }
    let words: Vec<&str> = get("Exec")?
        .split_whitespace()
        .filter(|w| !w.starts_with('%') && *w != "env" && !w.contains('='))
        .collect();
    let program = Path::new(words.first()?.trim_matches('"')).file_name()?.to_str()?.to_lowercase();
    if LAUNCHERS.contains(&program.as_str()) {
        return None;
    }
    Some(Entry {
        program,
        words: words.len(),
        name: get("Name")?.to_string(),
        icon: get("Icon").map(str::to_string),
    })
}

fn find_icon(dirs: &[PathBuf], icon: &str) -> Option<PathBuf> {
    if icon.starts_with('/') {
        return Some(PathBuf::from(icon)).filter(|p| p.is_file());
    }
    let places = dirs.iter().flat_map(|d| {
        ["128x128", "256x256", "64x64", "512x512", "scalable", "48x48"]
            .map(|size| d.join("icons/hicolor").join(size).join("apps"))
            .into_iter()
            .chain([d.join("pixmaps")])
    });
    places
        .flat_map(|p| [p.join(format!("{icon}.png")), p.join(format!("{icon}.svg"))])
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_menu_entries() {
        let e = parse("[Desktop Entry]\nName=Firefox\nExec=env A=1 /usr/lib/firefox/Firefox %u\nIcon=firefox\n").unwrap();
        assert_eq!((e.program.as_str(), e.words, e.name.as_str()), ("firefox", 1, "Firefox"));
        assert!(parse("[Desktop Entry]\nName=X\nExec=flatpak run x\n").is_none());
        assert!(parse("[Desktop Entry]\nName=X\nExec=x\nNoDisplay=true\n").is_none());
    }
}

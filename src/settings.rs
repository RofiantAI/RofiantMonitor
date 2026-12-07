use std::{fs, io::{self, Write}, path::PathBuf};

macro_rules! settings {
    ($($key:ident: $kind:ty = $default:expr,)*) => {
        #[derive(Clone, Debug, PartialEq)]
        pub struct Settings { $(pub $key: $kind,)* }

        impl Default for Settings {
            fn default() -> Self { Self { $($key: $default,)* } }
        }

        /// Anything missing or unreadable keeps its default.
        fn parse(text: &str) -> Settings {
            let mut s = Settings::default();
            for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
                match key.trim() {
                    $(stringify!($key) => if let Ok(v) = value.trim().parse() { s.$key = v },)*
                    _ => {}
                }
            }
            s
        }

        fn format(s: &Settings) -> String {
            [$(format!("{}={}\n", stringify!($key), s.$key),)*].concat()
        }
    };
}

// Numbers are the position of the chosen option on the Settings page.
settings! {
    sidebar_open: bool = true,
    theme: usize = 0,
    size: usize = 1,
    animations: bool = true,
    start_on_processes: bool = false,
    fahrenheit: bool = false,
    overview_apps: usize = 5,
    memory_percent: bool = false,
    show_graphics: bool = true,
    sort: usize = 0,
    hide_system: bool = false,
    show_pid: bool = true,
    shade: bool = true,
    compact: bool = false,
    confirm_end: bool = true,
    notify_app: bool = true,
    notify_desktop: bool = true,
    auto_update_check: bool = true,
    game_mode: bool = true,
    game_mode_on_battery: bool = false,
    save_on_battery: bool = false,
    // Programs to pause while a game is open, separated by commas.
    pause_apps: String = String::new(),
    // Programs the user says are games, separated by commas.
    games: String = String::new(),
    // Names of checks that don't count, separated by commas.
    ignored: String = String::new(),
}

/// Adds a name to a list separated by commas, or takes it out if it's there.
pub fn toggle(list: &mut String, name: &str) {
    let mut names: Vec<&str> = list.split(',').filter(|n| !n.is_empty() && *n != name).collect();
    if !list.split(',').any(|n| n == name) {
        names.push(name);
    }
    *list = names.join(",");
}

fn path() -> Option<PathBuf> {
    if cfg!(test) {
        // Tests must not change the developer's own settings.
        return Some(std::env::temp_dir().join(format!("rofiant-test-{}", std::process::id())).join("settings"));
    }
    Some(crate::optimize::xdg("XDG_CONFIG_HOME", ".config")?.join("rofiant-monitor/settings"))
}

/// Whether Rofiant hasn't been used on this PC before.
pub fn first_time() -> bool {
    !path().is_some_and(|p| p.exists()) && !crate::history::path().is_some_and(|p| p.exists())
}

pub fn load() -> Settings {
    path().and_then(|p| fs::read_to_string(p).ok()).map_or_else(Settings::default, |t| parse(&t))
}

pub fn save(s: &Settings) -> Result<(), String> {
    let write = || -> io::Result<()> {
        let path = path().ok_or(io::ErrorKind::NotFound)?;
        let directory = path.parent().ok_or(io::ErrorKind::NotFound)?;
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(format(s).as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    };
    write().map_err(|e| format!("Couldn't save your settings: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip() {
        let s = Settings { sidebar_open: false, fahrenheit: true, overview_apps: 10, ignored: "Restart,Swap space".into(), ..Default::default() };
        assert_eq!(parse(&format(&s)), s);
        let mut list = String::new();
        toggle(&mut list, "a");
        toggle(&mut list, "b");
        assert_eq!(list, "a,b");
        toggle(&mut list, "a");
        assert_eq!(list, "b");
        assert_eq!(parse("junk\nfahrenheit=maybe\nsize=-1\n"), Settings::default());
    }
}

//! The list of slowdowns Rofiant noticed by itself.
use crate::monitor::Cause;
use std::{fs, io::{self, Write}, path::PathBuf};

const KEEP: usize = 200;
/// Seconds of calm before trouble counts as a new slowdown instead of the same one.
const CALM: usize = 30;

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// Seconds since 1970.
    pub time: i64,
    pub cause: Cause,
    pub app: Option<String>,
}

const CAUSES: [(Cause, &str, &str); 4] = [
    (Cause::Memory, "memory", "Ran short of memory"),
    (Cause::Processor, "processor", "Processor maxed out"),
    (Cause::Disk, "disk", "Apps waited for the disk"),
    (Cause::Heat, "heat", "Processor got very hot"),
];

/// None for causes that aren't slowdowns. Games max out the graphics card on purpose.
pub fn title(cause: Cause) -> Option<&'static str> {
    CAUSES.iter().find(|c| c.0 == cause).map(|c| c.2)
}

/// Turns second-by-second readings into separate slowdowns.
pub struct Spotter {
    calm: usize,
    /// Seconds of trouble left to see before reporting it.
    wait: usize,
}

impl Spotter {
    pub fn new() -> Self {
        Self { calm: CALM, wait: 0 }
    }

    /// Whether to report a slowdown now. That's a few seconds in: the diagnosis averages three
    /// readings, and any from before it started would point at the wrong app.
    pub fn see(&mut self, trouble: bool) -> bool {
        if !trouble {
            self.calm = self.calm.saturating_add(1);
            return false;
        }
        if self.calm >= CALM {
            self.wait = 3;
        }
        self.calm = 0;
        let reporting = self.wait == 1;
        self.wait = self.wait.saturating_sub(1);
        reporting
    }
}

pub fn path() -> Option<PathBuf> {
    if cfg!(test) {
        // Tests must not change the developer's own history.
        return Some(std::env::temp_dir().join(format!("rofiant-test-{}", std::process::id())).join("history"));
    }
    Some(crate::optimize::xdg("XDG_STATE_HOME", ".local/state")?.join("rofiant-monitor/history"))
}

/// Oldest first.
pub fn load() -> Vec<Event> {
    path().and_then(|p| fs::read_to_string(p).ok()).map_or_else(Vec::new, |t| parse(&t))
}

fn parse(text: &str) -> Vec<Event> {
    let event = |line: &str| {
        let mut parts = line.splitn(3, '\t');
        let time = parts.next()?.parse().ok()?;
        let key = parts.next()?;
        let cause = CAUSES.iter().find(|c| c.1 == key)?.0;
        Some(Event { time, cause, app: parts.next().filter(|a| !a.is_empty()).map(str::to_string) })
    };
    text.lines().filter_map(event).collect()
}

fn format(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|e| {
            let key = CAUSES.iter().find(|c| c.0 == e.cause)?.1;
            let app = e.app.as_deref().unwrap_or("").replace(['\t', '\n', '\r'], " ");
            Some(format!("{}\t{key}\t{app}\n", e.time))
        })
        .collect()
}

pub fn save(events: &mut Vec<Event>) -> Result<(), String> {
    events.drain(..events.len().saturating_sub(KEEP));
    let write = || -> io::Result<()> {
        let path = path().ok_or(io::ErrorKind::NotFound)?;
        let directory = path.parent().ok_or(io::ErrorKind::NotFound)?;
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(format(events).as_bytes())?;
        file.persist(path)?;
        Ok(())
    };
    write().map_err(|e| format!("Couldn't save your history: {e}"))
}

/// The app that was using the most in the most slowdowns, if there's a pattern.
pub fn usual_suspect(events: &[Event]) -> Option<(&str, usize)> {
    let mut best: Option<(&str, usize)> = None;
    for app in events.iter().filter_map(|e| e.app.as_deref()) {
        let count = events.iter().filter(|e| e.app.as_deref() == Some(app)).count();
        if count >= 3 && best.is_none_or(|b| count > b.1) {
            best = Some((app, count));
        }
    }
    best
}

pub fn now() -> i64 {
    unsafe { libc::time(std::ptr::null_mut()) }
}

fn local(time: i64) -> libc::tm {
    // All zeroes is a valid tm, and localtime_r only writes to the one it's given.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&time, &mut tm);
        tm
    }
}

/// Such as "Today, 3:42 PM" or "Dec 4, 9:05 AM".
pub fn when(time: i64, now: i64) -> String {
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (t, today, yesterday) = (local(time), local(now), local(now - 24 * 60 * 60));
    let same_day = |d: &libc::tm| (t.tm_year, t.tm_yday) == (d.tm_year, d.tm_yday);
    let day = if same_day(&today) {
        "Today".to_string()
    } else if same_day(&yesterday) {
        "Yesterday".into()
    } else {
        format!("{} {}", MONTHS[t.tm_mon.clamp(0, 11) as usize], t.tm_mday)
    };
    let hour = if t.tm_hour % 12 == 0 { 12 } else { t.tm_hour % 12 };
    format!("{day}, {hour}:{:02} {}", t.tm_min, if t.tm_hour < 12 { "AM" } else { "PM" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(app: &str) -> Event {
        Event { time: 1_700_000_000, cause: Cause::Memory, app: Some(app.into()) }
    }

    #[test]
    fn one_slowdown_is_listed_once() {
        let mut s = Spotter::new();
        let mut starts = |pattern: &[(bool, usize)]| {
            pattern.iter().flat_map(|&(hit, n)| vec![hit; n]).filter(|hit| s.see(*hit)).count()
        };
        // Flickers within half a minute are the same slowdown.
        assert_eq!(starts(&[(true, 5), (false, 10), (true, 3), (false, 29), (true, 1)]), 1);
        assert_eq!(starts(&[(false, 30), (true, 9)]), 1);
        // Too short to be sure about.
        assert_eq!(starts(&[(false, 30), (true, 2), (false, 30)]), 0);
    }

    #[test]
    fn history_round_trips() {
        let all = vec![event("fire\tfox"), Event { app: None, cause: Cause::Heat, ..event("") }];
        let back = parse(&format(&all));
        assert_eq!(back[0].app.as_deref(), Some("fire fox"));
        assert_eq!(back[1], all[1]);
        assert!(parse("junk\n12\tnonsense\tapp\n").is_empty());
        assert!(title(Cause::Gpu).is_none());
    }

    #[test]
    fn needs_a_pattern_to_name_a_suspect() {
        let all = ["a", "b", "b", "a", "b"].map(event);
        assert_eq!(usual_suspect(&all), Some(("b", 3)));
        assert_eq!(usual_suspect(&all[..3]), None);
    }

    #[test]
    fn words_times() {
        let now = now();
        assert!(when(now, now).starts_with("Today, "));
        assert!(when(now - 86_400, now).starts_with("Yesterday, "));
        assert!(!when(now - 40 * 86_400, now).contains("day"));
    }
}

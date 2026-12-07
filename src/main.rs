mod apps;
mod gpu;
mod history;
mod monitor;
mod notify;
mod optimize;
mod settings;
mod storage;
mod update;

use gpui::{
    Animation, AnimationExt, AnyElement, App, Application, AssetSource, Bounds, Context, Div, ElementId, FocusHandle,
    FontWeight, Image, ImageFormat, KeyBinding, KeyDownEvent, MouseButton, Pixels,
    Point, ResizeEdge, ScrollStrategy, SharedString, Size, Stateful, TitlebarOptions, UniformListScrollHandle, Window, WindowBounds,
    WindowDecorations, WindowOptions, actions, div, img, prelude::*, rgba,
    size, svg, uniform_list,
};
use monitor::{Diagnosis, Monitor, Proc, Sample, WINDOW, bytes};
use settings::Settings;
use storage::Leftover;
use update::Update;
use std::{borrow::Cow, cmp::Reverse, collections::{BTreeMap, HashMap, HashSet, VecDeque}, path::PathBuf, sync::{Arc, atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}}, time::{Duration, Instant}};
use sysinfo::Pid;

actions!(rofiant, [Tab, TabPrev]);

// Rofiant desktop's dark palette (Desktop/apps/desktop/src/index.css).
const BG: u32 = 0x242424;
const SIDEBAR: u32 = 0x141414;
const CARD: u32 = 0x303030;
const SECONDARY: u32 = 0x383838;
const ACCENT: u32 = 0x424242;
const LINE: u32 = 0x2f2f2f;
const BORDER: u32 = 0x3d3d3d;
const FG: u32 = 0xf7f7f7;
const MUTED: u32 = 0xa6a6a6;
const RING: u32 = 0xbfbfbf;
const RED: u32 = 0xdc2828;
/// The logo's color, for the main button and whatever is selected or switched on.
const BRAND: u32 = 0xff6f61;
/// A good score.
const GREEN: u32 = 0x62d08a;
/// Marks trouble, so nothing calm may use it.
const HOT: u32 = 0xffb547;

static LIGHT: AtomicBool = AtomicBool::new(false);
/// Whether the keyboard was used last. Outlines help there, but clutter things for a mouse.
static KEYBOARD: AtomicBool = AtomicBool::new(false);
static ZOOM: AtomicU32 = AtomicU32::new(100);

/// Every size in the app goes through here, so the size setting scales all of it.
fn px(v: f32) -> Pixels {
    gpui::px(v * ZOOM.load(Relaxed) as f32 / 100.)
}

/// Every color is written as its dark version. The light theme swaps it here.
fn rgb(dark: u32) -> gpui::Rgba {
    gpui::rgb(if LIGHT.load(Relaxed) { light(dark) } else { dark })
}

fn focus_ring(s: gpui::StyleRefinement, color: u32) -> gpui::StyleRefinement {
    if KEYBOARD.load(Relaxed) { s.border_color(rgb(color)) } else { s }
}

fn light(dark: u32) -> u32 {
    match dark {
        BG => 0xffffff,
        SIDEBAR => 0xf0f0f0,
        CARD => 0xf2f2f2,
        SECONDARY => 0xe8e8e8,
        ACCENT => 0xe0e0e0,
        LINE => 0xe5e5e5,
        BORDER => 0xdedede,
        FG => 0x171717,
        MUTED | RING => 0x666666,
        HOT => 0x8f5600,
        GREEN => 0x1f8a4c,
        // Panels, hovered rows, and the current and hovered sidebar items.
        0x2b2b2b => 0xf6f6f6,
        0x363636 => 0xebebeb,
        0x2a2a2a => 0xe2e2e2,
        0x1e1e1e => 0xe8e8e8,
        // A switch that's off.
        0x4a4a4a => 0xc4c4c4,
        other => other,
    }
}

const SIDEBAR_W: f32 = 208.;
const RAIL_W: f32 = 54.;
const RECHECK_SECS: usize = 10;
/// Seconds that messages stay up.
const ALERT_SECS: usize = 12;
const NOTICE_TIME: Duration = Duration::from_secs(8);
/// A PC that keeps struggling shouldn't fill the desktop with notifications.
const DESKTOP_GAP: Duration = Duration::from_secs(5 * 60);

// Lucide icons, the set Rofiant desktop uses (ISC license).
struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let body = match path {
            "minimize" => r#"<path d="M5 12h14"/>"#,
            "maximize" => r#"<rect width="18" height="18" x="3" y="3" rx="2"/>"#,
            "close" => r#"<path d="M18 6 6 18M6 6l12 12"/>"#,
            "overview" => r#"<path d="M3 12h4l3 8 4-16 3 8h4"/>"#,
            "processes" => r#"<path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/>"#,
            "history" => r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5M12 7v5l4 2"/>"#,
            "optimize" => r#"<path d="M13 2 3 14h9l-1 8 10-12h-9l1-8z"/>"#,
            "storage" => r#"<path d="M10 16h.01M6 16h.01M21.946 12.013H2.054M2.212 11.577a2 2 0 0 0-.212.896V18a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-5.527a2 2 0 0 0-.212-.896L18.55 5.11A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/>"#,
            "folder" => r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#,
            "file" => r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>"#,
            "settings" => r#"<path d="M21 4h-7M10 4H3M21 12h-9M8 12H3M21 20h-5M12 20H3M14 2v4M8 10v4M16 18v4"/>"#,
            "about" => r#"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4M12 8h.01"/>"#,
            "trash" => r#"<path d="M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2M10 11v6M14 11v6"/>"#,
            "sidebar" => r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M9 3v18"/>"#,
            "closed" => r#"<path d="m9 18 6-6-6-6"/>"#,
            "open" => r#"<path d="m6 9 6 6 6-6"/>"#,
            "search" => r#"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"#,
            _ => return Ok(None),
        };
        Ok(Some(Cow::Owned(
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
            )
            .into_bytes(),
        )))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

fn icon(name: &'static str, side: f32, color: u32) -> gpui::Svg {
    svg().path(name).size(px(side)).flex_none().text_color(rgb(color))
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Overview,
    Processes,
    History,
    Optimize,
    Storage,
    Settings,
    About,
}

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Name,
    Cpu,
    Memory,
    Disk,
}

impl Sort {
    fn from_setting(n: usize) -> Self {
        match n {
            1 => Self::Memory,
            2 => Self::Disk,
            3 => Self::Name,
            _ => Self::Cpu,
        }
    }
}

#[derive(Clone)]
enum Confirm {
    End(Proc, bool),
    /// Only asked if it includes the trash.
    Clean,
    Reset,
    History,
    Welcome,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cleanup {
    Ready,
    Scanning,
    Found,
    Cleaning,
    /// Bytes freed.
    Done(u64),
}

enum Dupes {
    Ready,
    Scanning,
    Found(Vec<storage::Copies>),
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Primary,
    Outline,
    Ghost,
    Destructive,
}

/// Spots what changed since the last frame, and how far along each change's animation is.
struct Motion {
    page: (Page, Option<Instant>),
    sidebar: (bool, Option<Instant>),
    dialog: (bool, Option<Instant>),
    notice: (Option<SharedString>, Option<Instant>),
    alert: (bool, Option<Instant>),
    /// The switch last clicked in Settings.
    flip: Option<(&'static str, Instant)>,
    now: Progress,
}

/// 0 when a change starts, 1 once it's done.
#[derive(Clone, Copy)]
struct Progress {
    page: f32,
    sidebar: f32,
    dialog: f32,
    notice: f32,
    alert: f32,
    flip: f32,
}

fn track<T: PartialEq>(seen: &mut (T, Option<Instant>), value: T) -> Option<Instant> {
    if seen.0 != value {
        *seen = (value, Some(Instant::now()));
    }
    seen.1
}

/// Starts fast and settles, so the app never feels like it's waiting on an animation.
fn ease(elapsed: Duration, ms: f32) -> f32 {
    let left = 1. - (elapsed.as_secs_f32() * 1000. / ms).min(1.);
    1. - left.powi(3)
}

struct Recheck {
    requested: Instant,
    baseline: Option<Instant>,
    samples: usize,
    seconds_left: usize,
}

impl Recheck {
    fn new(requested: Instant) -> Self {
        Self { requested, baseline: None, samples: 0, seconds_left: RECHECK_SECS }
    }

    fn observe(&mut self, started: Instant) -> Option<usize> {
        if started < self.requested {
            return None;
        }
        let Some(baseline) = self.baseline else {
            self.baseline = Some(started);
            return None;
        };
        self.samples += 1;
        let remaining = Duration::from_secs(RECHECK_SECS as u64)
            .saturating_sub(started.duration_since(baseline));
        self.seconds_left = remaining.as_secs_f64().ceil() as usize;
        (remaining.is_zero() && self.samples >= 3).then_some(self.samples)
    }
}

/// A line on the Processes page.
#[derive(Clone)]
struct Line {
    /// For an app with several processes, their totals.
    proc: Proc,
    count: usize,
    /// Listed under its app.
    child: bool,
}

impl Line {
    fn pick(&self) -> Pick {
        if self.count > 1 {
            Pick::App(self.proc.name.clone())
        } else {
            Pick::Process((self.proc.pid, self.proc.start))
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Pick {
    App(String),
    Process((Pid, u64)),
}

struct Rofiant {
    focus: FocusHandle,
    search_focus: FocusHandle,
    process_focus: FocusHandle,
    process_scroll: UniformListScrollHandle,
    logo: Arc<Image>,
    big_logo: Arc<Image>,
    pc: Vec<(&'static str, String)>,
    /// Window managers handle minimizing and maximizing themselves.
    window_manager: bool,
    installed: HashMap<String, apps::App>,
    page: Page,
    settings: Settings,
    history: VecDeque<Sample>,
    procs: Vec<Proc>,
    shown: Vec<Line>,
    /// Apps whose processes are listed.
    opened: HashSet<String>,
    search: String,
    /// The whole search is selected, so the next edit replaces it.
    search_selected: bool,
    sort: Sort,
    descending: bool,
    selected: Option<Pick>,
    /// Asked to end politely already, so the next attempt may force it.
    asked: Option<(Pid, u64)>,
    diagnosis: Option<Diagnosis>,
    recheck: Option<Recheck>,
    opt: Option<optimize::State>,
    busy: bool,
    confirm: Option<Confirm>,
    notice: Option<SharedString>,
    motion: Motion,
    /// Oldest first.
    events: Vec<history::Event>,
    spotter: history::Spotter,
    update: Update,
    /// Whether the user chose to update later.
    update_later: bool,
    /// Whether the user is in Rofiant, not another app.
    active: bool,
    /// What to say about a slowdown, and the seconds left to show it.
    alert: Option<(SharedString, usize)>,
    last_desktop: Option<Instant>,
    /// The power mode that's on for now, because of a game or the battery.
    hold: Option<(&'static str, optimize::Hold)>,
    /// What's paused for the game that's open.
    freeze: Option<monitor::Freeze>,
    storage: Option<storage::State>,
    /// The folder being looked through, and what's in it once that's known.
    folder: PathBuf,
    items: Option<Vec<storage::Item>>,
    big_files: Vec<storage::Item>,
    dupes: Dupes,
    /// Files moved to the trash, latest last, with the copies each was listed with.
    trashed: Vec<(PathBuf, storage::Copies)>,
    cleanup: Cleanup,
    /// What's switched on to be cleaned up.
    cleaning: Vec<Leftover>,
}

impl Rofiant {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        cx.spawn(async move |this, cx| {
            let mut mon = cx.background_spawn(async { Monitor::new() }).await;
            loop {
                let ((sample, procs), started, back) = cx
                    .background_spawn(async move {
                        let started = Instant::now();
                        (mon.sample(), started, mon)
                    })
                    .await;
                mon = back;
                if this.update(cx, |t, cx| t.tick(sample, procs, started, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let installed = cx.background_spawn(async { apps::installed() }).await;
            let _ = this.update(cx, |t, cx| {
                t.installed = installed;
                cx.notify();
            });
        })
        .detach();

        let settings = settings::load();
        let mut this = Self {
            focus,
            search_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            process_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            process_scroll: UniformListScrollHandle::new(),
            logo: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../assets/logo.png").to_vec(),
            )),
            big_logo: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../assets/logo-large.png").to_vec(),
            )),
            pc: monitor::pc_details(),
            window_manager: is_window_manager(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()),
            installed: HashMap::new(),
            page: if settings.start_on_processes { Page::Processes } else { Page::Overview },
            history: VecDeque::new(),
            procs: Vec::new(),
            shown: Vec::new(),
            opened: HashSet::new(),
            search: String::new(),
            search_selected: false,
            sort: Sort::from_setting(settings.sort),
            descending: settings.sort != 3,
            selected: None,
            asked: None,
            diagnosis: None,
            recheck: None,
            opt: None,
            busy: false,
            confirm: settings::first_time().then_some(Confirm::Welcome),
            notice: None,
            events: history::load(),
            spotter: history::Spotter::new(),
            update: Update::NotChecked,
            update_later: false,
            active: true,
            alert: None,
            last_desktop: None,
            hold: None,
            freeze: None,
            storage: None,
            folder: storage::home(),
            items: None,
            big_files: Vec::new(),
            dupes: Dupes::Ready,
            trashed: Vec::new(),
            cleanup: Cleanup::Ready,
            cleaning: Vec::new(),
            motion: Motion {
                page: (if settings.start_on_processes { Page::Processes } else { Page::Overview }, None),
                sidebar: (settings.sidebar_open, None),
                dialog: (false, None),
                notice: (None, None),
                alert: (false, None),
                flip: None,
                now: Progress { page: 1., sidebar: 1., dialog: 1., notice: 1., alert: 1., flip: 1. },
            },
            settings,
        };
        cx.observe_window_activation(window, |t, window, _| t.active = window.is_window_active()).detach();
        // The sidebar shows what the checkup finds.
        this.work(|| Ok(()), cx);
        // Tests shouldn't depend on the internet.
        if this.settings.auto_update_check && !cfg!(test) {
            this.check_for_updates(cx);
        }
        this
    }

    fn tick(&mut self, sample: Sample, procs: Vec<Proc>, started: Instant, cx: &mut Context<Self>) {
        self.history.push_back(sample);
        if self.history.len() > WINDOW {
            self.history.pop_front();
        }
        self.procs = procs;
        self.auto_power();
        self.auto_pause();
        // Counts down in the background too: on a tiled desktop it's often in view but not in use.
        self.alert = self.alert.take().filter(|a| a.1 > 1).map(|(text, left)| (text, left - 1));
        self.spot(cx);
        let (seen, since) = &self.motion.notice;
        if self.active && *seen == self.notice && since.is_some_and(|s| s.elapsed() > NOTICE_TIME) {
            self.notice = None;
        }
        if let Some(count) = self.recheck.as_mut().and_then(|check| check.observe(started)) {
            self.recheck = None;
            self.diagnose(count);
        }
        cx.notify();
    }

    /// Picks a power mode for what's going on, if the user wants that.
    fn auto_power(&mut self) {
        // Tests must not change the developer's own power mode.
        if cfg!(test) {
            return;
        }
        let s = &self.settings;
        let on_battery = gpu::on_battery(std::path::Path::new("/sys"));
        let playing = s.game_mode && monitor::game_running(&self.procs, &s.games);
        let wanted = auto_mode(s, playing, on_battery).filter(|mode| self.has_mode(mode));
        if self.hold.as_ref().map(|h| h.0) != wanted {
            // Lets go of the old one first.
            self.hold = None;
            self.hold = wanted.and_then(|mode| Some((mode, optimize::Hold::new(mode)?)));
        }
    }

    /// Pauses the chosen apps when a game opens, and wakes them when it closes.
    fn auto_pause(&mut self) {
        let names: Vec<&str> = self.settings.pause_apps.split(',').filter(|n| !n.is_empty()).collect();
        // Tests must not pause the developer's own apps.
        if cfg!(test) || names.is_empty() || !monitor::game_running(&self.procs, &self.settings.games) {
            self.freeze = None;
        } else if self.freeze.is_none() {
            self.freeze = Some(monitor::Freeze::new(&self.procs, &names, &self.settings.games));
        }
    }

    fn pause_card(&self, cx: &mut Context<Self>) -> Div {
        let chosen: Vec<&str> = self.settings.pause_apps.split(',').filter(|n| !n.is_empty()).collect();
        let running = monitor::pausable(&self.procs, &self.settings.games).into_iter().map(|p| p.name.as_str());
        // Background helpers would only be confusing here.
        let apps = running.filter(|n| self.installed.contains_key(&n.to_lowercase()) && !n.contains(','));
        let names: std::collections::HashSet<&str> = apps.chain(chosen.iter().copied()).collect();
        let mut apps: Vec<(String, String)> = names.into_iter().map(|n| (self.app_name(n), n.to_string())).collect();
        apps.sort_by_cached_key(|(name, program)| (name.to_lowercase(), program.clone()));
        let rows = apps.into_iter().enumerate().map(|(i, (name, program))| {
            let on = chosen.contains(&program.as_str());
            let flip = switch(("pause-app", i), on, on as u8 as f32, self.confirm.is_none())
                .debug_selector(move || format!("pause-app-{i}"))
                .on_click(cx.listener(move |t, _, _, cx| {
                    t.change(|s| settings::toggle(&mut s.pause_apps, &program), cx);
                    // Starts over with the new choice.
                    t.freeze = None;
                    t.auto_pause();
                }));
            row(name, "", flip).border_t_1().border_color(rgb(BORDER))
        });
        let detail = "They freeze when a game opens and wake when you close it. Calls and music in them stop too.";
        card().child(row("Pick apps you don't need while playing", detail, div())).children(rows)
    }

    fn has_mode(&self, mode: &str) -> bool {
        self.opt.as_ref().is_some_and(|o| o.modes.iter().any(|m| m == mode))
    }

    /// Adds a slowdown to the history when one starts.
    fn spot(&mut self, cx: &mut Context<Self>) {
        let all = self.history.make_contiguous();
        let Some(recent) = all.len().checked_sub(5).map(|start| &all[start..]) else { return };
        let found = monitor::diagnose(recent, false);
        if self.spotter.see(history::title(found.cause).is_some()) {
            let mut text = format!("{}.", history::title(found.cause).unwrap_or_default());
            if let Some(app) = &found.app {
                text.push_str(&format!(" {} was using the most.", self.app_name(app)));
            }
            let due = self.last_desktop.is_none_or(|last| last.elapsed() >= DESKTOP_GAP);
            if self.settings.notify_desktop && !self.active && due {
                self.last_desktop = Some(Instant::now());
                self.notify_desktop(text.clone(), false, cx);
            }
            if self.settings.notify_app {
                self.alert = Some((text.into(), ALERT_SECS));
            }
            self.events.push(history::Event { time: history::now(), cause: found.cause, app: found.app });
            if let Err(e) = history::save(&mut self.events) {
                self.notice = Some(e.into());
            }
        }
    }

    fn notify_desktop(&mut self, text: String, report_problems: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let sent = cx.background_spawn(async move { notify::send("Your PC slowed down", &text) }).await;
            if let (Err(e), true) = (sent, report_problems) {
                let _ = this.update(cx, |t, cx| {
                    t.notice = Some(e.into());
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn diagnose(&mut self, count: usize) {
        let all = self.history.make_contiguous();
        self.diagnosis = Some(monitor::diagnose(&all[all.len().saturating_sub(count)..], self.settings.fahrenheit));
    }

    fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        if page == Page::Optimize {
            self.work(|| Ok(()), cx);
        }
        if page == Page::Storage {
            self.tidy(None, cx);
            self.look_in(self.folder.clone(), cx);
        }
        cx.notify();
    }

    fn animate(&mut self, window: &Window) {
        let m = &mut self.motion;
        let starts = [
            (track(&mut m.page, self.page), 140.),
            (track(&mut m.sidebar, self.settings.sidebar_open), 200.),
            (track(&mut m.dialog, self.confirm.is_some()), 160.),
            (track(&mut m.notice, self.notice.clone()), 180.),
            (track(&mut m.alert, self.alert.is_some()), 180.),
            (m.flip.map(|f| f.1), 140.),
        ];
        let on = self.settings.animations;
        let [page, sidebar, dialog, notice, alert, flip] = starts.map(|(start, ms)| match start {
            Some(start) if on => ease(start.elapsed(), ms),
            _ => 1.,
        });
        m.now = Progress { page, sidebar, dialog, notice, alert, flip };
        // Only redraw while something is moving: this app shouldn't slow the PC down.
        if [page, sidebar, dialog, notice, alert, flip].iter().any(|p| *p < 1.) {
            window.request_animation_frame();
        }
    }

    fn change(&mut self, edit: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let sort = self.settings.sort;
        edit(&mut self.settings);
        if self.settings.sort != sort {
            self.sort = Sort::from_setting(self.settings.sort);
            self.descending = self.sort != Sort::Name;
        }
        if let Err(e) = settings::save(&self.settings) {
            self.notice = Some(e.into());
        }
        cx.notify();
    }

    /// Runs a slow job off the UI thread, then reloads the Optimize page.
    fn work(
        &mut self,
        job: impl FnOnce() -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let (result, state) =
                cx.background_spawn(async move { (job(), optimize::load()) }).await;
            let _ = this.update(cx, |t, cx| {
                t.busy = false;
                t.opt = Some(state);
                if let Err(e) = result {
                    t.fail(e, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Says what went wrong, and copies the command if there's one to run by hand.
    fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some((_, command)) = error.split_once(optimize::NO_POPUP) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(command.into()));
        }
        self.notice = Some(error.into());
    }

    /// Like `work`, for the Storage page.
    fn tidy(&mut self, clean: Option<Vec<Leftover>>, cx: &mut Context<Self>) {
        self.busy = true;
        let cleaned = clean.is_some();
        cx.spawn(async move |this, cx| {
            let (result, state) = cx
                .background_spawn(async move { (clean.map_or(Ok(()), |what| storage::clean(&what)), storage::load()) })
                .await;
            let _ = this.update(cx, |t, cx| {
                t.busy = false;
                let known = |s: &storage::State| -> HashMap<Leftover, u64> {
                    s.leftovers.iter().map(|(what, size)| (*what, size.unwrap_or(0))).collect()
                };
                match t.cleanup {
                    Cleanup::Scanning => {
                        // People sometimes want things back from the trash, so that's up to them.
                        let found = state.leftovers.iter().map(|l| l.0);
                        t.cleaning = found.filter(|what| *what != Leftover::Trash).collect();
                        t.cleanup = Cleanup::Found;
                    }
                    // Opening the page reloads it too, which mustn't end a cleanup that's still going.
                    Cleanup::Cleaning if cleaned => {
                        let before = t.storage.as_ref().map(known).unwrap_or_default();
                        let after = known(&state);
                        let freed = t.cleaning.iter().map(|what| {
                            let size = |sizes: &HashMap<Leftover, u64>| sizes.get(what).copied().unwrap_or(0);
                            size(&before).saturating_sub(size(&after))
                        });
                        let freed = freed.sum();
                        t.cleanup = if result.is_err() && freed == 0 { Cleanup::Found } else { Cleanup::Done(freed) };
                    }
                    Cleanup::Cleaning => {
                        // Keeps the sizes from before, to compare with once it's done.
                        cx.notify();
                        return;
                    }
                    _ => {}
                }
                t.storage = Some(state);
                if let Err(e) = result {
                    t.fail(e, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn clean(&mut self, cx: &mut Context<Self>) {
        if self.cleanup == Cleanup::Found {
            self.cleanup = Cleanup::Cleaning;
            self.tidy(Some(self.cleaning.clone()), cx);
        }
    }

    fn find_dupes(&mut self, cx: &mut Context<Self>) {
        self.dupes = Dupes::Scanning;
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async { storage::duplicates(&storage::home()) }).await;
            let _ = this.update(cx, |t, cx| {
                t.dupes = Dupes::Found(found);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn trash_copy(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        let Dupes::Found(groups) = &self.dupes else { return };
        let Some(group) = groups.iter().find(|g| g.files.contains(&file)) else { return };
        let group = group.clone();
        let others: Vec<PathBuf> = group.files.iter().filter(|f| **f != file).cloned().collect();
        // One at a time, or two clicks could get rid of each other's last copy.
        if self.busy {
            return;
        }
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let path = file.clone();
            let done = cx.background_spawn(async move { storage::trash_copy(&path, &others) }).await;
            let _ = this.update(cx, |t, cx| {
                t.busy = false;
                match done {
                    Ok(()) => {
                        if let Dupes::Found(groups) = &mut t.dupes {
                            groups.iter_mut().for_each(|g| g.files.retain(|f| *f != file));
                            groups.retain(|g| g.files.len() > 1);
                        }
                        t.trashed.push((file, group));
                        t.notice = Some("Moved to the trash.".into());
                    }
                    Err(e) => t.notice = Some(e.into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn undo_trash(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some((file, group)) = self.trashed.pop() else { return };
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let done = cx.background_spawn(async move { storage::restore(&file) }).await;
            let _ = this.update(cx, |t, cx| {
                t.busy = false;
                match done {
                    Ok(()) => {
                        if let Dupes::Found(groups) = &mut t.dupes {
                            groups.retain(|g| !g.files.iter().any(|f| group.files.contains(f)));
                            groups.push(group);
                            groups.sort_by_key(|g| std::cmp::Reverse(g.wasted()));
                        }
                        t.notice = Some("Put back where it was.".into());
                    }
                    Err(e) => t.notice = Some(e.into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn look_in(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.folder = folder.clone();
        self.items = None;
        cx.spawn(async move |this, cx| {
            let place = folder.clone();
            let (items, files) = cx.background_spawn(async move { storage::scan(&place) }).await;
            let _ = this.update(cx, |t, cx| {
                // Another folder may have been opened since.
                if t.folder == folder {
                    t.items = Some(items);
                    if folder == storage::home() {
                        t.big_files = files;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn ask(&mut self, what: Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm = Some(what);
        window.focus(&self.focus);
        cx.notify();
    }

    fn confirmed(&mut self, cx: &mut Context<Self>) {
        match self.confirm.take() {
            Some(Confirm::End(p, force)) => match monitor::end_process(&p, force) {
                Ok(()) => {
                    self.asked = Some((p.pid, p.start));
                    self.notice = Some(
                        if force {
                            format!("Force closed {}.", p.name)
                        } else {
                            format!("Asked {} to close.", p.name)
                        }
                        .into(),
                    );
                }
                Err(e) => self.notice = Some(e.into()),
            },
            Some(Confirm::Clean) => self.clean(cx),
            Some(Confirm::History) => {
                self.events.clear();
                if let Err(e) = history::save(&mut self.events) {
                    self.notice = Some(e.into());
                }
            }
            Some(Confirm::Reset) => self.change(|s| *s = Settings::default(), cx),
            // Saving is also what stops it from showing again.
            Some(Confirm::Welcome) => self.change(|_| (), cx),
            None => {}
        }
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key != "escape" {
            return;
        }
        if matches!(self.confirm, Some(Confirm::Welcome)) {
            self.confirmed(cx);
        } else if self.confirm.take().is_some() {
            cx.notify();
        }
    }

    // shortcut: edits at the end or all at once, use gpui-component's Input if people need a
    // movable cursor or non-Latin input.
    fn on_search_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.is_some() {
            return;
        }
        let k = &e.keystroke;
        let command = k.modifiers.control && !k.modifiers.alt && !k.modifiers.shift;
        let typed = match k.key.as_str() {
            "a" if command => {
                self.search_selected = !self.search.is_empty();
                cx.notify();
                return;
            }
            key @ ("c" | "x") if command => {
                if !self.search_selected {
                    return;
                }
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(self.search.clone()));
                if key == "c" {
                    return;
                }
                String::new()
            }
            "v" if command => match cx.read_from_clipboard().and_then(|c| c.text()) {
                Some(text) => text.chars().filter(|c| !c.is_control()).collect(),
                None => return,
            },
            "backspace" | "delete" if self.search_selected => String::new(),
            "backspace" => {
                self.search.pop();
                String::new()
            }
            "escape" => {
                self.search.clear();
                String::new()
            }
            "left" | "right" | "home" | "end" => {
                self.search_selected = false;
                cx.notify();
                return;
            }
            _ if k.modifiers.control || k.modifiers.alt || k.modifiers.platform => return,
            _ => match &k.key_char {
                Some(c) if !c.chars().any(char::is_control) => c.clone(),
                _ => return,
            },
        };
        if std::mem::take(&mut self.search_selected) {
            self.search.clear();
        }
        self.search.push_str(&typed);
        cx.notify();
    }

    /// Background controls leave the tab order while a dialog is open.
    fn button(&self, id: impl Into<ElementId>, label: impl Into<SharedString>, kind: Kind) -> Stateful<Div> {
        button(id, label, kind, self.confirm.is_none())
    }

    fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let color = if window.is_window_active() { FG } else { MUTED };
        let control = |name: &'static str, hover: u32| {
            div()
                .id(name)
                .size(px(30.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .hover(move |s| s.bg(rgb(hover)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(name, if name == "maximize" { 12. } else { 15. }, color))
        };
        drag_area("titlebar")
            .px(px(8.))
            .gap(px(4.))
            .child(div().flex_1())
            .when(self.busy, |d| {
                d.child(
                    div().px(px(12.)).child(spinner("busy", MUTED, self.settings.animations)),
                )
            })
            .when(!self.window_manager, |d| {
                d.child(control("minimize", SECONDARY).on_click(|_, w, _| w.minimize_window()))
                    .child(control("maximize", SECONDARY).on_click(|_, w, _| w.zoom_window()))
            })
            .child(
                control("close", RED).on_click(cx.listener(|_, _, window, _| window.remove_window())),
            )
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.settings.sidebar_open;
        let problems = self.problems().len();
        let item = |page: Page, name: &'static str, label: &'static str| {
            let on = self.page == page;
            div()
                .id(label)
                .debug_selector(move || label.into())
                .h(px(34.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(gpui::transparent_black())
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(if on { FG } else { MUTED }))
                .cursor_pointer()
                .when(on, |d| d.bg(rgb(0x2a2a2a)))
                .when(!on, |d| d.hover(|s| s.bg(rgb(0x1e1e1e)).text_color(rgb(FG))))
                .when(self.confirm.is_none(), |d| {
                    d.tab_index(0).focus(|s| focus_ring(s, RING))
                })
                .child(icon(name, 16., if on { BRAND } else { MUTED }))
                .map(|d| if open { d.child(div().flex_1().child(label)) } else { d.tooltip(tip(label)) })
                .when(page == Page::Optimize && problems > 0, |d| {
                    if open {
                        d.child(div().text_size(px(12.)).text_color(rgb(HOT)).child(problems.to_string()))
                    } else {
                        // No room for a number on the icon strip.
                        d.relative().child(
                            div().absolute().top(px(5.)).right(px(5.)).size(px(6.)).rounded_full().bg(rgb(HOT)),
                        )
                    }
                })
                .on_click(cx.listener(move |t, _, _, cx| t.go(page, cx)))
        };
        div()
            .w(px({
                let wide = if open { self.motion.now.sidebar } else { 1. - self.motion.now.sidebar };
                RAIL_W + (SIDEBAR_W - RAIL_W) * wide
            }))
            .overflow_hidden()
            .whitespace_nowrap()
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.))
            .px(px(8.))
            .child(
                drag_area("brand")
                    .mb(px(8.))
                    .map(|d| if open {
                        d.pl(px(8.))
                            .gap(px(10.))
                            .child(img(self.logo.clone()).size(px(22.)))
                            .child(
                                div().flex_1().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child("Rofiant"),
                            )
                    } else {
                        d.justify_center()
                    })
                    .child(
                        div()
                            .id("sidebar")
                            .debug_selector(|| "sidebar".into())
                            .size(px(30.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgba(0))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(0x2a2a2a)))
                            .when(self.confirm.is_none(), |d| d.tab_index(0).focus(|s| focus_ring(s, RING)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .tooltip(tip(if open { "Close sidebar" } else { "Open sidebar" }))
                            .child(icon("sidebar", 16., MUTED))
                            .on_click(cx.listener(|t, _, _, cx| {
                                t.change(|s| s.sidebar_open = !s.sidebar_open, cx)
                            })),
                    ),
            )
            .child(item(Page::Overview, "overview", "Overview"))
            .child(item(Page::Processes, "processes", "Processes"))
            .child(item(Page::History, "history", "History"))
            .child(item(Page::Optimize, "optimize", "Optimize"))
            .child(item(Page::Storage, "storage", "Storage"))
            .child(div().flex_1())
            .child(item(Page::Settings, "settings", "Settings"))
            .child(item(Page::About, "about", "About").mb(px(8.)))
    }

    /// What the checkup found, apart from what's ignored.
    fn problems(&self) -> Vec<&optimize::Check> {
        let checks = self.opt.as_ref().map(|o| &o.checks);
        checks.into_iter().flatten().filter(|c| !c.good && !self.ignored(c.name)).collect()
    }

    fn ignored(&self, name: &str) -> bool {
        self.settings.ignored.split(',').any(|n| n == name)
    }

    fn score_face(&self) -> Div {
        let problems = self.problems();
        let (score, word) = optimize::score(&problems);
        let known = self.opt.is_some();
        let detail = match problems[..] {
            _ if !known => "Looking for what could be better".to_string(),
            [] => "Nothing to improve".into(),
            [one] => format!("1 thing to improve: {}", one.name),
            _ => format!("{} things to improve", problems.len()),
        };
        let color = if score >= 70 { GREEN } else { HOT };
        card()
            .flex_row()
            .items_center()
            .gap(px(20.))
            .child(
                div()
                    .relative()
                    .size(px(96.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ring(if known { score as f32 / 100. } else { 0. }, color).absolute().inset_0())
                    .when(known, |d| {
                        d.text_size(px(32.)).font_weight(FontWeight::SEMIBOLD).child(score.to_string())
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(13.)).text_color(rgb(MUTED)).child("PC score"))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if known { word } else { "Checking" }),
                    )
                    .child(div().mt(px(4.)).text_size(px(13.)).text_color(rgb(MUTED)).child(detail)),
            )
    }

    fn app_name(&self, program: &str) -> String {
        self.installed.get(&program.to_lowercase()).map_or(program.to_string(), |k| k.name.clone())
    }

    /// An app's friendly name and icon, or its first letter if it has none.
    fn app_face(&self, program: &str, side: f32) -> (String, AnyElement) {
        let known = self.installed.get(&program.to_lowercase());
        let name = self.app_name(program);
        let picture = match known.and_then(|k| k.icon.clone()) {
            Some(path) => img(path).size(px(side)).flex_none().into_any_element(),
            None => tile(side, name.chars().next().unwrap_or('?').to_uppercase().to_string()).into_any_element(),
        };
        (name, picture)
    }

    fn overview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let ready = self.history.len() >= 5;
        let now = self.history.back().cloned().unwrap_or_default();

        let (title, detail, advice) = match (&self.diagnosis, self.recheck.as_ref()) {
            (_, Some(check)) => (
                "Checking again".to_string(),
                if check.seconds_left == 0 {
                    "Collecting the last readings.".into()
                } else {
                    format!("Use your PC normally for {} more seconds.", check.seconds_left)
                },
                String::new(),
            ),
            (Some(d), _) => (d.title.clone(), d.detail.clone(), d.advice.clone()),
            _ => {
                use monitor::Cause::*;
                let recent: Vec<Sample> = self.history.iter().rev().take(5).rev().cloned().collect();
                let status = match monitor::diagnose(&recent, self.settings.fahrenheit).cause {
                    _ if !ready => "Getting to know your PC",
                    Unknown => "No overload detected",
                    OneApp | Gpu => "Working hard",
                    Memory | Processor | Disk | Heat | GpuMemory => "Under strain",
                };
                (
                    status.into(),
                    "Felt it lag? Rofiant remembers the last minute and can look back.".into(),
                    String::new(),
                )
            }
        };
        let mut actions = div().flex().flex_none().items_center().gap(px(8.));
        if self.recheck.is_none() {
            let label = if !ready {
                "Getting ready"
            } else if self.diagnosis.is_some() {
                "Look again"
            } else {
                "Find out why it lagged"
            };
            actions = actions.child(
                self.button("why", label, Kind::Primary)
                    .when(!ready, |d| {
                        d.opacity(0.5).gap(px(10.)).child(spinner("ready", 0x171717, self.settings.animations))
                    })
                    .when(ready, |d| {
                        d.on_click(cx.listener(|t, _, _, cx| {
                            t.diagnose(WINDOW);
                            cx.notify();
                        }))
                    }),
            );
            if let Some(d) = &self.diagnosis {
                if let Some(app) = d.app.clone() {
                    actions = actions.child(
                        self.button("show", format!("Show {app}"), Kind::Outline).on_click(
                            cx.listener(move |t, _, _, cx| {
                                t.search = app.clone();
                                t.search_selected = false;
                                t.go(Page::Processes, cx);
                            }),
                        ),
                    );
                }
                if d.cause != monitor::Cause::Unknown {
                    actions = actions.child(
                        self.button("fixed", "I tried that", Kind::Ghost).on_click(cx.listener(
                            |t, _, _, cx| {
                                t.recheck = Some(Recheck::new(Instant::now()));
                                cx.notify();
                            },
                        )),
                    );
                }
            }
        }

        let apps = monitor::heaviest(&self.procs, now.mem_total, self.settings.overview_apps.clamp(1, 10));
        let rows: Vec<_> = apps
            .into_iter()
            .enumerate()
            .map(|(i, app)| {
                let program = app.name.clone();
                let (name, picture) = self.app_face(&app.name, 28.);
                div()
                    .id(("app", i))
                    .debug_selector(move || format!("app-{i}"))
                    .h(px(50.))
                    .px(px(11.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgba(0))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0x363636)))
                    .when(self.confirm.is_none(), |d| d.tab_index(0).focus(|s| focus_ring(s, RING)))
                    .child(picture)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(name))
                            .child(
                                div().text_size(px(12.)).text_color(rgb(MUTED)).child(format!("{} memory", bytes(app.mem))),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("{:.0}%", app.cpu)),
                    )
                    .on_click(cx.listener(move |t, _, _, cx| {
                        t.search = program.clone();
                        t.search_selected = false;
                        t.go(Page::Processes, cx);
                    }))
            })
            .collect();

        let heat = |t: Option<f32>| t.map_or(String::new(), |t| format!(", {}", monitor::degrees(t, self.settings.fahrenheit)));
        let filled = |used: u64, total: u64| {
            if self.settings.memory_percent {
                format!("{:.0}%", used as f64 / total.max(1) as f64 * 100.)
            } else {
                format!("{} of {}", bytes(used), bytes(total))
            }
        };
        // The same limits the diagnosis uses.
        let mut meters = vec![
            meter(
                "Processor",
                format!("{:.0}%{}", now.cpu, heat(now.temp)),
                now.cpu / 100.,
                now.cpu >= 85. && now.stall.cpu.unwrap_or(100.) >= 10.,
            ),
            meter(
                "Memory",
                filled(now.mem_used, now.mem_total),
                now.mem_used as f32 / now.mem_total.max(1) as f32,
                now.stall.mem.is_some_and(|v| v >= 10.),
            ),
        ];
        if let Some(g) = now.gpu.filter(|_| self.settings.show_graphics) {
            let share = g.mem_used as f32 / g.mem_total.max(1) as f32;
            // A fully used card is how games should run, so usage alone is never marked.
            meters.push(meter("Graphics", format!("{:.0}%{}", g.busy, heat(g.temp)), g.busy / 100., false));
            // Intel doesn't say, and most of its cards share the PC's memory anyway.
            if g.mem_total > 0 {
                meters.push(meter("Graphics memory", filled(g.mem_used, g.mem_total), share, share >= 0.95));
            }
        }
        // Disks have no fixed top speed, so the bar compares with the busiest second lately.
        let disk_top = self.history.iter().map(|s| s.disk).max().unwrap_or(0).max(100 << 20) as f32;
        meters.push(meter(
            "Disk",
            if now.disk < 100 << 10 { "Idle".into() } else { format!("{}/s", bytes(now.disk)) },
            now.disk as f32 / disk_top,
            now.stall.io.is_some_and(|v| v >= 25.),
        ));

        let share = |used: u64, total: u64| used as f32 / total.max(1) as f32;
        let line = |f: &dyn Fn(&Sample) -> f32| self.history.iter().map(f).collect::<Vec<f32>>();
        let mut lines = vec![
            ("Processor", BRAND, line(&|s| s.cpu / 100.)),
            ("Memory", FG, line(&|s| share(s.mem_used, s.mem_total))),
        ];
        if now.gpu.is_some() && self.settings.show_graphics {
            lines.push(("Graphics", 0x8a8a8a, line(&|s| s.gpu.map_or(0., |g| g.busy / 100.))));
        }
        let see = |id: &'static str, label: &'static str, page: Page| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .mr(px(6.))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(6.))
                .border_1()
                .border_color(rgba(0))
                .text_size(px(13.))
                .text_color(rgb(MUTED))
                .cursor_pointer()
                .hover(|s| s.text_color(rgb(FG)))
                .when(self.confirm.is_none(), |d| d.tab_index(0).focus(|s| focus_ring(s, RING)))
                .child(label)
                .on_click(cx.listener(move |t, _, _, cx| t.go(page, cx)))
        };
        let quiet = |text: &'static str| div().px(px(12.)).pb(px(8.)).text_size(px(14.)).child(text);
        let item = |left: String, right: String, color: u32| {
            div()
                .px(px(12.))
                .py(px(6.))
                .flex()
                .justify_between()
                .gap(px(12.))
                .text_size(px(14.))
                .child(div().min_w_0().truncate().child(left))
                .child(div().flex_none().text_size(px(13.)).text_color(rgb(color)).child(right))
        };
        let clock = history::now();
        let slowdowns: Vec<_> = self
            .events
            .iter()
            .rev()
            .take(3)
            .map(|e| item(history::title(e.cause).unwrap_or_default().into(), history::when(e.time, clock), MUTED))
            .collect();
        let checks = self.opt.as_ref().map(|o| &o.checks);
        let problems: Vec<_> = self
            .problems()
            .into_iter()
            .take(3)
            .map(|c| item(c.name.into(), "Needs a look".into(), HOT))
            .collect();

        let answered = self.diagnosis.is_some() && self.recheck.is_none();
        let trouble = matches!(title.as_str(), "Under strain")
            || self.diagnosis.as_ref().is_some_and(|d| answered && d.cause != monitor::Cause::Unknown);
        let panel_title = |text| {
            div().px(px(12.)).pt(px(8.)).pb(px(8.)).text_size(px(13.)).text_color(rgb(MUTED)).child(text)
        };

        page()
            .gap(px(16.))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(16.))
                    .child(
                        card()
                            .flex_1()
                            .min_w_0()
                            .p(px(24.))
                            .gap(px(20.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(28.))
                                            .line_height(px(34.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .when(trouble, |d| d.text_color(rgb(HOT)))
                                            .child(title),
                                    )
                                    .child(div().mt(px(6.)).max_w(px(560.)).text_size(px(14.)).text_color(rgb(MUTED)).child(detail))
                                    .when(!advice.is_empty(), |d| {
                                        d.child(div().mt(px(4.)).max_w(px(560.)).text_size(px(14.)).child(advice))
                                    }),
                            )
                            .child(actions),
                    )
                    .child(
                        self.score_face()
                            .id("score")
                            .debug_selector(|| "score".into())
                            .w(px(320.))
                            .p(px(24.))
                            .border_1()
                            .border_color(rgba(0))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(0x363636)))
                            .when(self.confirm.is_none(), |d| d.tab_index(0).focus(|s| focus_ring(s, RING)))
                            .on_click(cx.listener(|t, _, _, cx| t.go(Page::Optimize, cx))),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(16.))
                    .child(
                        card()
                            .flex_1()
                            .min_w_0()
                            .p(px(8.))
                            .child(panel_title("Using the most right now"))
                            .map(|d| {
                                if !self.loading() {
                                    return d.children(rows);
                                }
                                let count = self.settings.overview_apps.clamp(1, 10);
                                let lines = (0..count).map(|i| {
                                    div()
                                        .h(px(50.))
                                        .px(px(12.))
                                        .flex()
                                        .items_center()
                                        .gap(px(12.))
                                        .child(bone(28., 28.))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(6.))
                                                .child(bone([120., 88., 140., 104.][i % 4], 12.))
                                                .child(bone(72., 10.)),
                                        )
                                });
                                d.child(skeleton(div().children(lines), self.settings.animations))
                            }),
                    )
                    .child(
                        card()
                            .w(px(320.))
                            .p(px(8.))
                            .pb(px(16.))
                            .child(panel_title("Your PC"))
                            .child(
                                div()
                                    .flex_1()
                                    .px(px(12.))
                                    .flex()
                                    .flex_col()
                                    .justify_between()
                                    .gap(px(12.))
                                    .map(|d| {
                                        if !self.loading() {
                                            return d.children(meters);
                                        }
                                        let lines = (0..5).map(|_| {
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(8.))
                                                .child(div().flex().justify_between().child(bone(84., 12.)).child(bone(56., 12.)))
                                                .child(bone(0., 8.).w_full())
                                        });
                                        d.child(skeleton(
                                            div().flex().flex_col().gap(px(24.)).children(lines),
                                            self.settings.animations,
                                        ))
                                    }),
                            ),
                    ),
            )
            .child(
                card()
                    // Takes whatever height is left, so a tall window isn't half empty.
                    .flex_grow()
                    .min_h(px(200.))
                    .p(px(8.))
                    .child(
                        div().flex().flex_none().items_center().justify_between().child(panel_title("The last minute")).child(
                            div().flex().gap(px(16.)).pr(px(12.)).children(lines.iter().map(|(name, color, _)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_size(px(13.))
                                    .text_color(rgb(MUTED))
                                    .child(div().w(px(12.)).h(px(3.)).rounded_full().bg(rgb(*color)))
                                    .child(*name)
                            })),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .px(px(12.))
                            .gap(px(8.))
                            .child(graph(lines))
                            .child(
                                div()
                                    .w(px(36.))
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .justify_between()
                                    .items_end()
                                    .text_size(px(12.))
                                    .line_height(px(12.))
                                    .text_color(rgb(MUTED))
                                    .children(["100%", "50%", "0%"]),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .justify_between()
                            .pl(px(12.))
                            .pr(px(56.))
                            .pt(px(4.))
                            .pb(px(4.))
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child("1 minute ago")
                            .child("Now"),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(16.))
                    .child(
                        card()
                            .flex_1()
                            .min_w_0()
                            .p(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(panel_title("Recent slowdowns"))
                                    .when(!slowdowns.is_empty(), |d| d.child(see("see-history", "See all", Page::History))),
                            )
                            .map(|d| {
                                if slowdowns.is_empty() {
                                    d.child(quiet("None so far"))
                                } else {
                                    d.children(slowdowns)
                                }
                            }),
                    )
                    .child(
                        card()
                            .w(px(320.))
                            .p(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(panel_title("Checkup"))
                                    .child(see("see-optimize", "Open", Page::Optimize)),
                            )
                            .map(|d| match checks {
                                None => d.child(quiet("Checking")),
                                Some(_) if problems.is_empty() => d.child(quiet("Everything looks good")),
                                Some(_) => d.children(problems),
                            }),
                    ),
            )
            .into_any_element()
    }

    /// Processor use is measured between two readings, so the first one means nothing yet.
    fn loading(&self) -> bool {
        self.history.len() < 2
    }

    fn refresh_shown(&mut self) {
        let q = self.search.to_lowercase();
        let found = self.procs.iter().filter(|p| p.mine || !self.settings.hide_system).filter(|p| {
            p.name.to_lowercase().contains(&q)
                || self.app_name(&p.name).to_lowercase().contains(&q)
                || p.pid.to_string() == q
        });
        let mut apps: BTreeMap<&str, Vec<Proc>> = BTreeMap::new();
        for p in found {
            apps.entry(&p.name).or_default().push(p.clone());
        }
        let mut totals: Vec<Proc> = apps
            .values()
            .map(|all| Proc {
                cpu: all.iter().map(|p| p.cpu).sum(),
                mem: all.iter().map(|p| p.mem).sum(),
                io: all.iter().map(|p| p.io).sum(),
                paused: all.iter().any(|p| p.paused),
                ..all[0].clone()
            })
            .collect();
        self.arrange(&mut totals);
        // A chosen process stays in view, even if its app just started a second one.
        if let Some(Pick::Process(key)) = &self.selected
            && let Some(p) = self.procs.iter().find(|p| (p.pid, p.start) == *key)
            && apps.get(p.name.as_str()).is_some_and(|all| all.len() > 1)
        {
            self.opened.insert(p.name.clone());
        }
        let mut lines = Vec::new();
        for proc in totals {
            let mut all = apps.remove(proc.name.as_str()).unwrap_or_default();
            let (count, open) = (all.len(), self.opened.contains(&proc.name));
            lines.push(Line { proc, count, child: false });
            if count > 1 && open {
                self.arrange(&mut all);
                lines.extend(all.into_iter().map(|proc| Line { proc, count: 1, child: true }));
            }
        }
        if self.selected.as_ref().is_some_and(|pick| !lines.iter().any(|l| l.pick() == *pick)) {
            self.selected = None;
        }
        self.shown = lines;
    }

    fn arrange(&self, v: &mut [Proc]) {
        match self.sort {
            Sort::Name => v.sort_by_cached_key(|p| Reverse(self.app_name(&p.name).to_lowercase())),
            Sort::Cpu => v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.mem.cmp(&a.mem))),
            Sort::Memory => v.sort_by_key(|p| Reverse(p.mem)),
            Sort::Disk => v.sort_by_key(|p| (Reverse(p.io), Reverse(p.mem))),
        }
        if !self.descending {
            v.reverse();
        }
    }

    /// What the End button would end. For an app, that's the process that started its others.
    fn chosen(&self) -> Option<Proc> {
        match self.selected.as_ref()? {
            Pick::Process(key) => self.procs.iter().find(|p| (p.pid, p.start) == *key).cloned(),
            Pick::App(name) => {
                let all: Vec<&Proc> = self.procs.iter().filter(|p| p.name == *name).collect();
                let mut first = all.iter().filter(|p| !all.iter().any(|other| Some(other.pid) == p.parent));
                // Several mean it was opened more than once, so there's no telling which to end.
                first.next().filter(|_| first.next().is_none()).map(|p| (*p).clone())
            }
        }
    }

    fn open_app(&mut self, name: &str, open: bool) {
        if open {
            self.opened.insert(name.to_string());
        } else {
            self.opened.remove(name);
        }
        self.selected = Some(Pick::App(name.to_string()));
    }

    fn line_height(&self) -> f32 {
        if self.settings.compact { 28. } else { 40. }
    }

    fn on_process_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.is_some() || self.shown.is_empty() {
            return;
        }
        let last = self.shown.len() - 1;
        let current =
            self.selected.as_ref().and_then(|pick| self.shown.iter().position(|l| l.pick() == *pick));
        if let (Some(Pick::App(name)), "left" | "right" | "enter" | "space") =
            (self.selected.clone(), e.keystroke.key.as_str())
        {
            let open = match e.keystroke.key.as_str() {
                "left" => false,
                "right" => true,
                _ => !self.opened.contains(&name),
            };
            self.open_app(&name, open);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let next = match e.keystroke.key.as_str() {
            "up" => current.map_or(last, |i| i.saturating_sub(1)),
            "down" => current.map_or(0, |i| (i + 1).min(last)),
            "home" => 0,
            "end" => last,
            _ => return,
        };
        self.selected = Some(self.shown[next].pick());
        self.process_scroll.scroll_to_item(next, ScrollStrategy::Top);
        cx.stop_propagation();
        cx.notify();
    }

    fn processes(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        self.refresh_shown();
        let typing = self.search_focus.is_focused(window);
        let chosen = self.chosen();
        let whole_app = matches!(self.selected, Some(Pick::App(_)));
        let pause = chosen.clone().filter(|_| !whole_app).map(|p| {
            let label = if p.paused { "Resume" } else { "Pause" };
            self.button("pause", label, Kind::Outline).on_click(cx.listener(move |t, _, _, cx| {
                t.notice = Some(match monitor::set_paused(&t.procs, &p, !p.paused) {
                    Err(e) => e.into(),
                    Ok(()) if p.paused => format!("Resumed {}.", p.name).into(),
                    Ok(()) => format!("Paused {}. It won't respond until you resume it.", p.name).into(),
                });
                cx.notify();
            }))
        });
        let picked = self.shown.iter().find(|l| self.selected.as_ref() == Some(&l.pick()));
        let game = picked.filter(|l| l.proc.mine && !l.proc.name.contains([',', '\n'])).map(|l| {
            let name = l.proc.name.clone();
            let on = self.settings.games.split(',').any(|n| n == name);
            let label = if on { "Not a game" } else { "Mark as game" };
            self.button("game", label, Kind::Outline).on_click(cx.listener(move |t, _, _, cx| {
                t.change(|s| settings::toggle(&mut s.games, &name), cx);
                // Starts over with the new choice.
                t.freeze = None;
                t.auto_power();
                t.auto_pause();
            }))
        });
        let force = chosen.as_ref().is_some_and(|p| self.asked == Some((p.pid, p.start)));

        let head = |id: &'static str, sort: Sort| {
            let on = self.sort == sort;
            let arrow = match (on, self.descending) {
                (false, _) => "",
                (_, true) => " ↓",
                (_, false) => " ↑",
            };
            let cell = if sort == Sort::Name { div().flex_1() } else { div().w(px(104.)).px(px(10.)).flex().justify_end() };
            cell.id(id)
                .cursor_pointer()
                .text_color(rgb(if on { FG } else { MUTED }))
                .hover(|s| s.text_color(rgb(FG)))
                .when(self.confirm.is_none(), |d| d.tab_index(0).focus(|s| if KEYBOARD.load(Relaxed) { s.underline() } else { s }))
                .child(format!("{id}{arrow}"))
                .on_click(cx.listener(move |t, _, _, cx| {
                    // Names start A to Z, numbers start at the biggest.
                    t.descending = if t.sort == sort { !t.descending } else { sort != Sort::Name };
                    t.sort = sort;
                    cx.notify();
                }))
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .p(px(16.))
                    .gap(px(8.))
                    .child(
                        div()
                            .id("search")
                            .when(self.confirm.is_none(), |d| d.track_focus(&self.search_focus))
                            .on_key_down(cx.listener(Self::on_search_key))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|t, _, _, cx| {
                                    t.search_selected = false;
                                    cx.notify();
                                }),
                            )
                            .flex_1()
                            .h(px(34.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded(px(8.))
                            .bg(rgb(CARD))
                            .border_1()
                            .border_color(rgb(if typing { RING } else { CARD }))
                            .cursor_text()
                            .text_size(px(13.))
                            .child(icon("search", 14., MUTED))
                            .child(if self.search.is_empty() && !typing {
                                div().text_color(rgb(MUTED)).child("Search apps")
                            } else {
                                let selected = typing && self.search_selected;
                                div()
                                    .when(selected, |d| d.bg(rgb(ACCENT)))
                                    .child(format!("{}{}", self.search, if typing && !selected { "|" } else { "" }))
                            }),
                    )
                    .when(!self.search.is_empty(), |d| {
                        d.child(self.button("clear", "Clear", Kind::Ghost).on_click(cx.listener(
                            |t, _, _, cx| {
                                t.search.clear();
                                t.search_selected = false;
                                cx.notify();
                            },
                        )))
                    })
                    .children(game)
                    .children(pause)
                    .child({
                        let b = self.button(
                            "end",
                            if force {
                                "Force close"
                            } else if whole_app {
                                "End app"
                            } else {
                                "End process"
                            },
                            if chosen.is_some() { Kind::Destructive } else { Kind::Outline },
                        );
                        match chosen {
                            Some(p) => b.on_click(cx.listener(move |t, _, window, cx| {
                                t.ask(Confirm::End(p.clone(), force), window, cx);
                                // Force closing always loses work, so it always asks.
                                if !force && !t.settings.confirm_end {
                                    t.confirmed(cx);
                                }
                            })),
                            None => b.opacity(0.5),
                        }
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .pl(px(28.))
                    .pr(px(18.))
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .text_size(px(12.))
                    .child(head("Name", Sort::Name))
                    .child(head("Processor", Sort::Cpu))
                    .child(head("Memory", Sort::Memory))
                    .child(head("Disk", Sort::Disk)),
            )
            .child(if self.loading() {
                let lines = (0..12).map(|i| {
                    div()
                        .h(px(self.line_height()))
                        .pl(px(28.))
                        .pr(px(28.))
                        .flex()
                        .items_center()
                        .gap(px(56.))
                        .child(div().flex_1().child(bone([140., 96., 168., 120.][i % 4], 12.)))
                        .children((0..3).map(|_| bone(48., 12.)))
                });
                skeleton(div().flex_1().min_h_0().overflow_hidden().children(lines), self.settings.animations)
            } else {
                uniform_list(
                    "procs",
                    self.shown.len(),
                    cx.processor(|t, range: std::ops::Range<usize>, _, cx| {
                        let total = t.history.back().map_or(1, |s| s.mem_total.max(1)) as f32;
                        range
                            .filter_map(|i| Some((i, t.shown.get(i)?.clone())))
                            .map(|(i, line)| {
                                let pick = line.pick();
                                let Line { proc: p, count, child } = line;
                                let open = t.opened.contains(&p.name);
                                // Heavier use gets a lighter cell, so the culprit stands out.
                                let cell = |share: f32, idle: bool, text: String| {
                                    let shade = (share.clamp(0., 1.).sqrt() * 80.) as u32;
                                    div().w(px(104.)).h_full().p(px(3.)).flex_none().child(
                                        div()
                                            .size_full()
                                            .px(px(7.))
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .rounded(px(6.))
                                            .when(t.settings.shade && !idle, |d| {
                                                let tint = if LIGHT.load(Relaxed) { 0 } else { 0xffffff00 };
                                                d.bg(rgba(tint | shade))
                                            })
                                            .when(idle || child, |d| d.text_color(rgb(MUTED)))
                                            .child(if idle { "–".to_string() } else { text }),
                                    )
                                };
                                let quiet =
                                    |text: String| div().flex_none().text_size(px(12.)).text_color(rgb(MUTED)).child(text);
                                let name = if child {
                                    div().pl(px(52.)).child(div().truncate().text_color(rgb(MUTED)).child(p.name.clone()))
                                } else {
                                    let (name, picture) =
                                        t.app_face(&p.name, if t.settings.compact { 18. } else { 24. });
                                    div()
                                        .child(div().w(px(14.)).flex_none().when(count > 1, |d| {
                                            d.child(icon(if open { "open" } else { "closed" }, 14., MUTED))
                                        }))
                                        .child(picture)
                                        .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
                                };
                                let name = name
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .when(p.paused, |d| d.child(quiet("Paused".into())))
                                    .when(count > 1, |d| d.child(quiet(format!("{count} processes"))))
                                    // Processes under an app have nothing else to tell them apart.
                                    .when(count == 1 && (child || t.settings.show_pid), |d| d.child(quiet(p.pid.to_string())));
                                let row = div()
                                    .id(i)
                                    .size_full()
                                    .pl(px(10.))
                                    .pr(px(2.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(8.))
                                    .text_size(px(13.))
                                    .map(|d| {
                                        if t.selected.as_ref() == Some(&pick) {
                                            d.bg(rgb(ACCENT))
                                        } else {
                                            d.hover(|s| s.bg(rgb(CARD)))
                                        }
                                    })
                                    .child(name)
                                    .child(cell(p.cpu / 100., p.cpu < 0.05, format!("{:.1}%", p.cpu)))
                                    .child(cell(p.mem as f32 / total, p.mem == 0, bytes(p.mem)))
                                    .child(cell(p.io as f32 / 100e6, p.io == 0, format!("{}/s", bytes(p.io))))
                                    .on_click(cx.listener(move |t, _, window, cx| {
                                        window.focus(&t.process_focus);
                                        match &pick {
                                            Pick::App(name) => t.open_app(name, !open),
                                            _ => t.selected = Some(pick.clone()),
                                        }
                                        cx.notify();
                                    }));
                                div().w_full().h(px(t.line_height())).px(px(16.)).child(row)
                            })
                            .collect()
                    }),
                )
                .track_scroll(self.process_scroll.clone())
                .flex_1()
                .min_h_0()
                .border_1()
                .border_color(rgba(0))
                .when(self.confirm.is_none(), |list| {
                    list.track_focus(&self.process_focus).focus(|s| focus_ring(s, RING))
                })
                .on_key_down(cx.listener(Self::on_process_key))
                .into_any_element()
            })
            .into_any_element()
    }

    fn history_page(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.events.is_empty() {
            return page()
                .child(section("No slowdowns yet"))
                .child(
                    div()
                        .px(px(4.))
                        .max_w(px(480.))
                        .text_size(px(14.))
                        .text_color(rgb(MUTED))
                        .child("Leave Rofiant open. If your PC slows down, it'll show up here with the likely cause."),
                )
                .into_any_element();
        }
        let now = history::now();
        let count = self.events.len();
        let heading = if count == 1 { "1 slowdown".to_string() } else { format!("{count} slowdowns") };
        let suspect = history::usual_suspect(&self.events).map(|(app, times)| {
            let (name, _) = self.app_face(app, 28.);
            format!("{name} was using the most in {times} of them.")
        });
        let rows = self.events.iter().rev().enumerate().map(|(i, e)| {
            let (app, picture) = match &e.app {
                Some(app) => self.app_face(app, 28.),
                None => (String::new(), tile(28., icon("history", 14., MUTED)).into_any_element()),
            };
            row(
                history::title(e.cause).unwrap_or_default(),
                app,
                div().flex_none().text_size(px(13.)).text_color(rgb(MUTED)).child(history::when(e.time, now)),
            )
            .map(|d| {
                div()
                    .flex()
                    .items_center()
                    .pl(px(16.))
                    .when(i > 0, |d| d.border_t_1().border_color(rgb(BORDER)))
                    .child(picture)
                    .child(d.flex_1().min_w_0())
            })
        });
        page()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section(heading))
                    .child(
                        self.button("clear-history", "", Kind::Outline)
                            .w(px(34.))
                            .px_0()
                            .tooltip(tip("Clear history"))
                            .child(icon("trash", 16., FG))
                            .on_click(cx.listener(|t, _, window, cx| t.ask(Confirm::History, window, cx))),
                    ),
            )
            .when_some(suspect, |d, text| d.child(div().px(px(4.)).text_size(px(14.)).text_color(rgb(MUTED)).child(text)))
            .child(card().children(rows))
            .into_any_element()
    }

    fn optimize(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(o) = self.opt.clone() else {
            let group = |rows: usize| {
                div().flex().flex_col().gap(px(12.)).child(bone(160., 16.)).child(card().children((0..rows).map(|i| {
                    div()
                        .p(px(16.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .when(i > 0, |d| d.border_t_1().border_color(rgb(BORDER)))
                        .child(
                            div().flex().flex_col().gap(px(8.)).child(bone(112., 13.)).child(bone(230., 11.)),
                        )
                        .child(bone(64., 14.))
                })))
            };
            let shapes = div().flex().flex_col().gap(px(24.)).child(group(6)).child(group(2));
            return page().child(skeleton(shapes, self.settings.animations)).into_any_element();
        };
        let mut out = page();

        out = out.child(self.score_face().p(px(24.)));
        out = out.child(section("Checkup")).child(card().children(o.checks.into_iter().enumerate().map(|(i, c)| {
            let note = |text: String, color: u32| div().text_size(px(13.)).text_color(rgb(color)).child(text);
            let ignored = self.ignored(c.name);
            let control = div().flex().flex_none().items_center().gap(px(8.)).map(|d| {
                if c.good {
                    return d.child(note("Good".into(), MUTED));
                }
                let name = c.name;
                let label = if ignored { "Count it" } else { "Ignore" };
                let ignore = self.button(("ignore", i), label, Kind::Ghost).on_click(cx.listener(move |t, _, _, cx| {
                    t.change(|s| settings::toggle(&mut s.ignored, name), cx)
                }));
                let lost = if ignored { "Ignored".into() } else { format!("-{} points", c.points()) };
                d.child(note(lost, if ignored { MUTED } else { HOT }))
                    .children(c.command.filter(|_| !ignored).map(|command| {
                        self.button(("fix", i), "Fix", Kind::Outline)
                            .on_click(cx.listener(move |t, _, _, cx| t.work(move || optimize::as_admin(command), cx)))
                    }))
                    .child(ignore)
            });
            row(c.name, c.detail, control).when(i > 0, |d| d.border_t_1().border_color(rgb(BORDER)))
        })));

        if !o.modes.is_empty() {
            let mut seg = div().flex().flex_none().gap(px(4.)).p(px(4.)).rounded(px(12.)).bg(rgb(SECONDARY));
            for mode in o.modes {
                let on = mode == o.mode;
                let label = match mode.as_str() {
                    "power-saver" => "Save power",
                    "balanced" => "Balanced",
                    _ => "Fastest",
                };
                seg = seg.child(
                    self.button(label, label, if on { Kind::Primary } else { Kind::Ghost }).on_click(
                        cx.listener(move |t, _, _, cx| {
                            let mode = mode.clone();
                            t.work(move || optimize::set_mode(&mode), cx)
                        }),
                    ),
                );
            }
            let on = self.settings.game_mode;
            let detail = if self.hold.as_ref().is_some_and(|h| h.0 == "performance") {
                "A game is open, so Fastest is on until you close it"
            } else {
                "Switches to Fastest while a game is open"
            };
            let flip = self.switch("game-mode", on, self.confirm.is_none(), cx, move |t, cx| {
                t.change(|s| s.game_mode = !on, cx);
                t.auto_power();
            });
            out = out.child(section("Speed")).child(
                card()
                    .child(row("Power mode", "Fastest uses more power and makes more heat.", seg))
                    .when(self.has_mode("performance"), |d| {
                        d.child(row("Game mode", detail, flip).border_t_1().border_color(rgb(BORDER)))
                    }),
            );
        }

        // On a laptop, it would drain the battery.
        if let (Some(on), None) = (o.gpu_fast, &o.battery) {
            let flip = self.switch("gpu-fast", on, self.confirm.is_none(), cx, move |t, cx| {
                t.work(move || optimize::set_gpu_fast(!on), cx)
            });
            let detail = "Can help with stutter, but uses more power and runs hotter. Lasts until you restart.";
            out = out.child(section("Graphics")).child(card().child(row("Keep graphics at full speed", detail, flip)));
        }

        out = out.child(section("Pause while gaming")).child(self.pause_card(cx));

        if let Some(battery) = o.battery {
            out = out.child(section("Laptop")).child(self.battery_card(battery, cx));
        }

        let mut list = card();
        if o.startup.is_empty() {
            list = list.child(
                div().p(px(16.)).text_size(px(14.)).text_color(rgb(MUTED)).child("No apps found."),
            );
        }
        for (i, app) in o.startup.into_iter().enumerate() {
            list = list.child(
                row(
                    app.name.clone(),
                    if app.enabled { "Opens when you log in" } else { "Off" },
                    switch(("startup", i), app.enabled, app.enabled as u8 as f32, self.confirm.is_none()).on_click(cx.listener(
                        move |t, _, _, cx| {
                            let app = app.clone();
                            t.work(move || optimize::set_startup(&app, !app.enabled), cx)
                        },
                    )),
                )
                .when(i > 0, |d| d.border_t_1().border_color(rgb(BORDER))),
            );
        }
        out = out.child(section("Apps that open at login")).child(list);

        if !o.services.is_empty() {
            out = out.child(section("Background services")).child(card().children(o.services.into_iter().enumerate().map(
                |(i, service)| {
                    let (name, detail, on) = (service.name, service.detail, service.on);
                    let flip = switch(("service", i), on, on as u8 as f32, self.confirm.is_none()).on_click(cx.listener(
                        move |t, _, _, cx| {
                            let service = service.clone();
                            t.work(move || optimize::set_service(&service, !on), cx)
                        },
                    ));
                    row(name, detail, flip).when(i > 0, |d| d.border_t_1().border_color(rgb(BORDER)))
                },
            )));
        }

        if !o.slow_starts.is_empty() {
            let title = if o.boot.is_empty() { "Startup".to_string() } else { format!("Startup took {}", o.boot) };
            out = out
                .child(section(title))
                .child(card().children(o.slow_starts.into_iter().enumerate().map(|(i, (name, time))| {
                    row(name, "", div().text_size(px(13.)).text_color(rgb(MUTED)).child(time))
                        .when(i > 0, |d| d.border_t_1().border_color(rgb(BORDER)))
                })))
                .child(
                    div()
                        .px(px(4.))
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .child("The slowest services. Some load in the background, so they may not be holding you up."),
                );
        }

        out.into_any_element()
    }

    fn battery_card(&self, battery: optimize::Battery, cx: &mut Context<Self>) -> Div {
        let tab = self.confirm.is_none();
        let line = |d: Div| d.border_t_1().border_color(rgb(BORDER));
        let status = match battery.status.as_str() {
            "Charging" => "Charging",
            "Discharging" => "Running on battery",
            _ => "Plugged in",
        };
        let health = match (battery.health, battery.cycles) {
            (Some(health), Some(1)) => format!(". Holds {health}% of what it did when new, after 1 charge."),
            (Some(health), Some(n)) => format!(". Holds {health}% of what it did when new, after {n} charges."),
            (Some(health), None) => format!(". Holds {health}% of what it did when new."),
            _ => ".".into(),
        };
        let percent = div().flex_none().text_size(px(14.)).child(format!("{}%", battery.percent));
        let mut out = card().child(row("Battery", format!("{status}{health}"), percent));
        if let Some(on) = battery.limited {
            let flip = self.switch("charge-limit", on, tab, cx, move |t, cx| {
                let battery = battery.clone();
                t.work(move || battery.set_limited(!on), cx)
            });
            out = out.child(line(row("Protect the battery", "Stops charging early, usually at 80%, so it lasts more years", flip)));
        }
        if self.has_mode("power-saver") {
            let on = self.settings.save_on_battery;
            let flip = self.switch("save-on-battery", on, tab, cx, move |t, cx| {
                t.change(|s| s.save_on_battery = !on, cx);
                t.auto_power();
            });
            out = out.child(line(row("Save power on battery", "Slower, but lasts longer. Goes back when you plug in.", flip)));
        }
        if self.has_mode("performance") && self.settings.game_mode {
            let on = self.settings.game_mode_on_battery;
            let flip = self.switch("game-mode-battery", on, tab, cx, move |t, cx| {
                t.change(|s| s.game_mode_on_battery = !on, cx);
                t.auto_power();
            });
            out = out.child(line(row("Game mode on battery", "Games run faster, but the battery drains quicker", flip)));
        }
        out
    }

    fn cleanup_card(&self, state: &storage::State, cx: &mut Context<Self>) -> Div {
        let total: u64 =
            state.leftovers.iter().filter(|l| self.cleaning.contains(&l.0)).filter_map(|l| l.1).sum();
        let nothing = state.leftovers.is_empty();
        let (title, detail) = match self.cleanup {
            Cleanup::Ready => ("Find what's safe to remove".to_string(), "Nothing is removed until you say so"),
            Cleanup::Scanning => ("Looking for what's safe to remove".into(), ""),
            Cleanup::Found if nothing => ("Already clean".into(), "There's nothing to remove"),
            Cleanup::Found if total > 0 => (format!("{} to clean up", bytes(total)), "Switch off anything you want to keep"),
            Cleanup::Found => ("Choose what to clean up".into(), "Switch on what you want to remove"),
            Cleanup::Cleaning => ("Cleaning up".into(), "It may ask for your password"),
            Cleanup::Done(0) => ("All cleaned up".into(), ""),
            Cleanup::Done(freed) => (
                format!("Freed {}", bytes(freed)),
                "This only speeds up your PC if the disk was almost full",
            ),
        };
        let scan = |label: &'static str, kind: Kind| {
            self.button("scan", label, kind).on_click(cx.listener(|t, _, _, cx| {
                t.cleanup = Cleanup::Scanning;
                t.tidy(None, cx);
            }))
        };
        let control = match self.cleanup {
            Cleanup::Ready => scan("Scan", Kind::Primary).into_any_element(),
            Cleanup::Done(_) => scan("Scan again", Kind::Outline).into_any_element(),
            Cleanup::Found if nothing => scan("Scan again", Kind::Outline).into_any_element(),
            Cleanup::Found => {
                let on = !self.cleaning.is_empty();
                self.button("clean", "Clean up", Kind::Primary)
                    .when(!on, |d| d.opacity(0.5))
                    .when(on, |d| {
                        d.on_click(cx.listener(|t, _, window, cx| {
                            if t.cleaning.contains(&Leftover::Trash) {
                                t.ask(Confirm::Clean, window, cx)
                            } else {
                                t.clean(cx)
                            }
                        }))
                    })
                    .into_any_element()
            }
            Cleanup::Scanning | Cleanup::Cleaning => spinner("cleaning", MUTED, self.settings.animations),
        };
        let choices = state.leftovers.iter().filter(|_| self.cleanup == Cleanup::Found).map(|&(what, size)| {
            let on = self.cleaning.contains(&what);
            let flip = self.switch(what.title(), on, self.confirm.is_none(), cx, move |t, cx| {
                if on {
                    t.cleaning.retain(|w| *w != what);
                } else {
                    t.cleaning.push(what);
                }
                cx.notify();
            });
            let size = div().flex_none().text_size(px(13.)).text_color(rgb(MUTED)).children(size.map(bytes));
            let control = div().flex().flex_none().items_center().gap(px(16.)).child(size).child(flip);
            row(what.title(), what.detail(), control).border_t_1().border_color(rgb(BORDER))
        });
        card().child(row(title, detail, control)).children(choices)
    }

    fn dupes_card(&self, cx: &mut Context<Self>) -> Div {
        const SHOWN: usize = 20;
        let scan = |label: &'static str, kind: Kind| {
            self.button("find-dupes", label, kind).on_click(cx.listener(|t, _, _, cx| t.find_dupes(cx))).into_any_element()
        };
        let (title, detail, control) = match &self.dupes {
            Dupes::Ready => (
                "Find files you have more than once".to_string(),
                "Checks your pictures, videos, music, documents and downloads".to_string(),
                scan("Scan", Kind::Primary),
            ),
            Dupes::Scanning => (
                "Comparing your files".into(),
                "This can take a few minutes".into(),
                spinner("comparing", MUTED, self.settings.animations),
            ),
            Dupes::Found(groups) if groups.is_empty() => {
                ("No duplicates".into(), "None of your files over 1 MB are the same".into(), scan("Scan again", Kind::Outline))
            }
            Dupes::Found(groups) => {
                let wasted = groups.iter().map(|g| g.wasted()).sum();
                let more = if groups.len() > SHOWN { format!(" Showing the {SHOWN} biggest.") } else { String::new() };
                (
                    format!("{} taken up by duplicates", bytes(wasted)),
                    format!("Some may be there on purpose, so check before removing one.{more}"),
                    scan("Scan again", Kind::Outline),
                )
            }
        };
        let groups = match &self.dupes {
            Dupes::Found(groups) => &groups[..groups.len().min(SHOWN)],
            _ => &[],
        };
        let home = storage::home();
        let list = groups.iter().enumerate().map(|(g, group)| {
            let name = group.files[0].file_name().unwrap_or_default().to_string_lossy().into_owned();
            let count = div().flex_none().text_size(px(13.)).text_color(rgb(MUTED)).child(format!(
                "{} copies, {} each",
                group.files.len(),
                bytes(group.size)
            ));
            let files = group.files.iter().enumerate().map(|(i, file)| {
                let (show, trash) = (file.clone(), file.clone());
                div()
                    .pl(px(16.))
                    // Lines the button's words up with the column above.
                    .pr(px(2.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .text_color(rgb(MUTED))
                            .child(file.strip_prefix(&home).unwrap_or(file).display().to_string()),
                    )
                    .child(
                        self.button(SharedString::from(format!("show-copy-{g}-{i}")), "Show", Kind::Ghost)
                            .text_color(rgb(MUTED))
                            .on_click(cx.listener(move |_, _, _, cx| cx.reveal_path(&show))),
                    )
                    .child(
                        self.button(SharedString::from(format!("trash-copy-{g}-{i}")), "Move to trash", Kind::Ghost)
                            .on_click(cx.listener(move |t, _, _, cx| t.trash_copy(trash.clone(), cx))),
                    )
            });
            div()
                .pb(px(10.))
                .border_t_1()
                .border_color(rgb(BORDER))
                .child(row(name, "", count).pb(px(4.)))
                .children(files)
        });
        // Stays until it's used, since people may only notice the mistake later.
        let undo = self.trashed.last().map(|(file, _)| {
            let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let button = self.button("undo-trash", "Undo", Kind::Outline);
            row(name, "Moved to the trash", button.on_click(cx.listener(|t, _, _, cx| t.undo_trash(cx))))
                .border_t_1()
                .border_color(rgb(BORDER))
        });
        card().child(row(title, detail, control)).children(undo).children(list)
    }

    fn storage_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = &self.storage else {
            let shapes = div().flex().flex_col().gap(px(24.)).children((0..3).map(|_| bone(320., 20.)));
            return page().child(skeleton(shapes, self.settings.animations)).into_any_element();
        };
        let line = |i: usize, d: Div| d.when(i > 0, |d| d.border_t_1().border_color(rgb(BORDER)));
        let amount = |size: u64| div().flex_none().text_size(px(13.)).text_color(rgb(MUTED)).child(bytes(size));
        let name = |path: &std::path::Path| {
            path.file_name().map_or(path.display().to_string(), |n| n.to_string_lossy().into_owned())
        };
        let home = storage::home();

        let mut out = page().child(section("Space used")).child(
            card().p(px(16.)).gap(px(16.)).children(state.drives.iter().map(|&(name, used, total)| {
                let share = used as f32 / total.max(1) as f32;
                meter(name, format!("{} of {}", bytes(used), bytes(total)), share, share >= 0.9)
            })),
        );

        out = out.child(section("Clean up")).child(self.cleanup_card(state, cx));
        out = out.child(section("Duplicate files")).child(self.dupes_card(cx));

        let place = if self.folder == home { "Your home folder".to_string() } else { name(&self.folder) };
        let up = self.folder.parent().filter(|_| self.folder != home).map(|p| p.to_path_buf());
        let folder = self.folder.clone();
        let head = div()
            .flex()
            .gap(px(8.))
            .children(up.map(|up| {
                self.button("folder-up", "Back", Kind::Outline)
                    .on_click(cx.listener(move |t, _, _, cx| t.look_in(up.clone(), cx)))
            }))
            .child(
                self.button("folder-show", "Open folder", Kind::Outline)
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&folder))),
            );
        let mut list = card().child(row(place, "", head));
        match &self.items {
            None => {
                list = list.child(
                    line(1, div())
                        .p(px(16.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .text_size(px(13.))
                        .text_color(rgb(MUTED))
                        .child(spinner("looking", MUTED, self.settings.animations))
                        .child("Adding everything up. This can take a minute."),
                )
            }
            Some(items) if items.is_empty() => {
                list = list
                    .child(line(1, div()).p(px(16.)).text_size(px(13.)).text_color(rgb(MUTED)).child("Nothing big in here."))
            }
            Some(items) => {
                let most = items[0].size.max(1);
                list = list.children(items.iter().enumerate().map(|(i, item)| {
                    let share = item.size as f32 / most as f32;
                    let path = item.path.clone();
                    line(1, div())
                        .id(("item", i))
                        .debug_selector(move || format!("item-{i}"))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(16.))
                        .h(px(44.))
                        .text_size(px(14.))
                        .child(icon(if item.folder { "folder" } else { "file" }, 16., MUTED))
                        .child(div().flex_1().min_w_0().truncate().child(name(&item.path)))
                        .child(
                            div().w(px(140.)).h(px(6.)).flex_none().rounded_full().bg(rgb(BORDER)).child(
                                div().h_full().rounded_full().bg(rgb(BRAND)).w(gpui::relative(share)),
                            ),
                        )
                        .child(amount(item.size).w(px(76.)).flex().justify_end())
                        .child(icon("closed", 14., if item.folder { MUTED } else { 0x2b2b2b }))
                        .when(item.folder, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(rgb(0x363636)))
                                .when(self.confirm.is_none(), |d| d.tab_index(0).focus(|s| focus_ring(s, RING)))
                                .on_click(cx.listener(move |t, _, _, cx| t.look_in(path.clone(), cx)))
                        })
                }));
            }
        }
        out = out.child(section("What's using it")).child(list);

        if !state.games.is_empty() {
            out = out.child(section("Steam games")).child(card().children(
                state.games.iter().take(10).enumerate().map(|(i, (name, size))| line(i, row(name.clone(), "", amount(*size)))),
            ));
        }
        if !self.big_files.is_empty() {
            out = out.child(section("Biggest files")).child(card().children(self.big_files.iter().enumerate().map(
                |(i, file)| {
                    let path = file.path.clone();
                    let place = path.parent().and_then(|p| p.strip_prefix(&home).ok()).map(|p| p.display().to_string());
                    let show = div().flex().flex_none().items_center().gap(px(16.)).child(amount(file.size)).child(
                        self.button(("show-file", i), "Show", Kind::Outline)
                            .on_click(cx.listener(move |_, _, _, cx| cx.reveal_path(&path))),
                    );
                    line(i, row(name(&file.path), place.unwrap_or_default(), show))
                },
            )));
        }
        out.into_any_element()
    }

    fn switch(
        &self,
        id: &'static str,
        on: bool,
        tab: bool,
        cx: &Context<Self>,
        flip: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let moved = match self.motion.flip {
            Some((last, _)) if last == id => self.motion.now.flip,
            _ => 1.,
        };
        switch(id, on, if on { moved } else { 1. - moved }, tab)
            .debug_selector(move || id.into())
            .on_click(cx.listener(move |t, _, _, cx| {
                t.motion.flip = Some((id, Instant::now()));
                flip(t, cx);
            }))
    }

    fn login_row(&self, id: &'static str, tab: bool, cx: &Context<Self>) -> Div {
        let on = optimize::opens_at_login();
        let detail = if self.window_manager {
            "Your window manager may need setting up to allow this"
        } else {
            "So it's already running when your PC lags"
        };
        let flip = self.switch(id, on, tab, cx, move |t, cx| {
            if let Err(e) = optimize::open_at_login(!on) {
                t.notice = Some(e.into());
            }
            cx.notify();
        });
        row("Open when I log in", detail, flip)
    }

    fn welcome(&self, cx: &mut Context<Self>) -> Div {
        let notify = self.settings.notify_app || self.settings.notify_desktop;
        let flip = self.switch("welcome-notify", notify, true, cx, move |t, cx| {
            t.change(|s| (s.notify_app, s.notify_desktop) = (!notify, !notify), cx)
        });
        card()
            .w(px(440.))
            .p(px(24.))
            .child(img(self.big_logo.clone()).size(px(56.)).rounded(px(14.)))
            .child(
                div().mt(px(16.)).text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Welcome to Rofiant"),
            )
            .child(div().mt(px(6.)).text_size(px(14.)).text_color(rgb(MUTED)).child(
                "When your PC lags, click Find out why it lagged. Rofiant remembers the last minute, as long as it's open.",
            ))
            .child(
                div()
                    .mt(px(20.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(self.login_row("welcome-login", true, cx))
                    .child(
                        row("Notify me about slowdowns", "You can change both in Settings", flip)
                            .border_t_1()
                            .border_color(rgb(BORDER)),
                    ),
            )
            .child(
                div().mt(px(20.)).flex().justify_end().child(
                    button("get-started", "Get started", Kind::Primary, true)
                        .on_click(cx.listener(|t, _, _, cx| t.confirmed(cx))),
                ),
            )
    }

    fn settings_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.settings;
        let choice = |options: &[(&'static str, usize)], now: usize, set: fn(&mut Settings, usize)| {
            div().flex().flex_none().gap(px(4.)).p(px(4.)).rounded(px(12.)).bg(rgb(SECONDARY)).children(
                options.iter().map(|&(label, value)| {
                    self.button(label, label, if value == now { Kind::Primary } else { Kind::Ghost })
                        .on_click(cx.listener(move |t, _, _, cx| t.change(|s| set(s, value), cx)))
                }),
            )
        };
        let toggle = |id: &'static str, on: bool, set: fn(&mut Settings, bool)| {
            self.switch(id, on, self.confirm.is_none(), cx, move |t, cx| t.change(|s| set(s, !on), cx))
        };
        let group = |rows: Vec<Div>| {
            card().children(rows.into_iter().enumerate().map(|(i, r)| {
                r.when(i > 0, |d| d.border_t_1().border_color(rgb(BORDER)))
            }))
        };

        page()
            .child(section("Appearance"))
            .child(group(vec![
                row(
                    "Theme",
                    "Match system follows your desktop",
                    choice(&[("Dark", 0), ("Light", 1), ("Match system", 2)], s.theme, |s, v| s.theme = v),
                ),
                row(
                    "Size",
                    "Makes everything in Rofiant bigger or smaller",
                    choice(&[("Small", 0), ("Normal", 1), ("Large", 2), ("Huge", 3)], s.size, |s, v| s.size = v),
                ),
                row(
                    "Animations",
                    "Turn off to make everything change instantly",
                    toggle("animations", s.animations, |s, v| s.animations = v),
                ),
                row(
                    "Temperature",
                    "How heat is shown",
                    choice(&[("°C", 0), ("°F", 1)], s.fahrenheit as usize, |s, v| s.fahrenheit = v == 1),
                ),
                row(
                    "Start page",
                    "What you see when Rofiant opens",
                    choice(&[("Show Overview", 0), ("Show Processes", 1)], s.start_on_processes as usize, |s, v| {
                        s.start_on_processes = v == 1
                    }),
                ),
            ]))
            .child(section("On Overview"))
            .child(group(vec![
                row(
                    "Apps listed",
                    "How many of the heaviest apps to show",
                    choice(&[("3", 3), ("5", 5), ("10", 10)], s.overview_apps, |s, v| s.overview_apps = v),
                ),
                row(
                    "Memory",
                    "How memory use is shown",
                    choice(&[("Amount", 0), ("Percent", 1)], s.memory_percent as usize, |s, v| {
                        s.memory_percent = v == 1
                    }),
                ),
                row(
                    "Graphics card",
                    "Show it with the rest of your PC, if supported",
                    toggle("show-graphics", s.show_graphics, |s, v| s.show_graphics = v),
                ),
            ]))
            .child(section("On Processes"))
            .child(group(vec![
                row(
                    "Sort by",
                    "What comes first in the list",
                    choice(&[("Processor", 0), ("Memory", 1), ("Disk", 2), ("Name", 3)], s.sort, |s, v| s.sort = v),
                ),
                row(
                    "Hide system processes",
                    "Only list what you started",
                    toggle("hide-system", s.hide_system, |s, v| s.hide_system = v),
                ),
                row(
                    "Process numbers",
                    "Show the ID next to each name",
                    toggle("show-pid", s.show_pid, |s, v| s.show_pid = v),
                ),
                row(
                    "Shade heavy use",
                    "Highlight what's using the most",
                    toggle("shade", s.shade, |s, v| s.shade = v),
                ),
                row(
                    "Compact list",
                    "Fit more on screen",
                    toggle("compact", s.compact, |s, v| s.compact = v),
                ),
                row(
                    "Ask before ending a process",
                    "Force closing always asks",
                    toggle("confirm-end", s.confirm_end, |s, v| s.confirm_end = v),
                ),
            ]))
            .child(section("Notifications"))
            .child(group(vec![
                row(
                    "In Rofiant",
                    "Show a message when your PC slows down",
                    toggle("notify-app", s.notify_app, |s, v| s.notify_app = v),
                ),
                row(
                    "On your desktop",
                    "Notify you about slowdowns while you're using another app",
                    toggle("notify-desktop", s.notify_desktop, |s, v| s.notify_desktop = v),
                ),
                row(
                    "Try it",
                    "See what both look like",
                    self.button("test-alert", "Send a test", Kind::Outline).on_click(cx.listener(|t, _, _, cx| {
                        let text = "This is only a test.";
                        t.alert = Some((text.into(), ALERT_SECS));
                        t.notify_desktop(text.into(), true, cx);
                        cx.notify();
                    })),
                ),
            ]))
            .child(section("Rofiant"))
            .child(group(vec![
                self.login_row("login", self.confirm.is_none(), cx),
                self.update_row(cx),
                row(
                    "Check automatically",
                    "Ask GitHub for a newer version when Rofiant opens",
                    toggle("auto-update", s.auto_update_check, |s, v| s.auto_update_check = v),
                ),
                row(
                    "Reset all settings",
                    "Go back to how everything started",
                    self.button("reset", "Reset", Kind::Outline)
                        .on_click(cx.listener(|t, _, window, cx| t.ask(Confirm::Reset, window, cx))),
                ),
            ]))
            .into_any_element()
    }

    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        self.update = Update::Checking;
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async { update::check() }).await;
            let _ = this.update(cx, |t, cx| {
                t.update = found;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        self.update = Update::Installing;
        cx.spawn(async move |this, cx| {
            let done = cx.background_spawn(async { update::install() }).await;
            let _ = this.update(cx, |t, cx| match done.and_then(|()| update::launch()) {
                Ok(()) => {
                    monitor::resume_all();
                    cx.quit();
                }
                Err(e) => {
                    t.update = Update::Available;
                    t.notice = Some(e.into());
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn update_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let installing = self.update == Update::Installing;
        // Other messages use the same corner, and they leave by themselves.
        if self.notice.is_some() || !(installing || self.update == Update::Available && !self.update_later) {
            return None;
        }
        let (title, detail) = if installing {
            ("Updating Rofiant", "This can take a few minutes. Rofiant will restart when it's done.")
        } else {
            ("Update available", "There's a newer version of Rofiant.")
        };
        let toast = card()
            .absolute()
            .bottom(px(16.))
            .right(px(16.))
            .w(px(340.))
            .occlude()
            .p(px(16.))
            .border_1()
            .border_color(rgb(BORDER))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title)
                    .when(installing, |d| d.child(spinner("installing", BRAND, self.settings.animations))),
            )
            .child(div().mt(px(2.)).text_size(px(13.)).text_color(rgb(MUTED)).child(detail))
            .when(!installing, |d| {
                d.child(
                    div()
                        .mt(px(12.))
                        .flex()
                        .gap(px(8.))
                        .child(
                            self.button("toast-update", "Update and restart", Kind::Primary)
                                .on_click(cx.listener(|t, _, _, cx| t.install_update(cx))),
                        )
                        .child(self.button("toast-later", "Later", Kind::Ghost).on_click(cx.listener(
                            |t, _, _, cx| {
                                t.update_later = true;
                                cx.notify();
                            },
                        ))),
                )
            });
        Some(if self.settings.animations {
            toast
                .with_animation("update-toast", Animation::new(Duration::from_millis(180)), |d, t| d.opacity(t))
                .into_any_element()
        } else {
            toast.into_any_element()
        })
    }

    fn update_row(&self, cx: &Context<Self>) -> Div {
        let detail = match &self.update {
            Update::NotChecked => "See if there's a newer version of Rofiant",
            Update::Checking => "Asking GitHub",
            Update::Latest => "You have the latest version",
            Update::Available => "There's a newer version",
            Update::Installing => "Updating. Rofiant will restart when it's done.",
            Update::Failed(why) => why,
        };
        let control = match &self.update {
            Update::Checking | Update::Installing => spinner("updating", MUTED, self.settings.animations),
            Update::Available => self
                .button("update", "Update and restart", Kind::Primary)
                .on_click(cx.listener(|t, _, _, cx| t.install_update(cx)))
                .into_any_element(),
            _ => self
                .button("check-updates", "Check for updates", Kind::Outline)
                .on_click(cx.listener(|t, _, _, cx| t.check_for_updates(cx)))
                .into_any_element(),
        };
        row("Updates", detail.to_string(), control)
    }

    fn about_page(&self, cx: &mut Context<Self>) -> AnyElement {
        const REPO: &str = env!("CARGO_PKG_REPOSITORY");
        const VERSION: &str = concat!("Version ", env!("CARGO_PKG_VERSION"));
        let snail = img(self.big_logo.clone()).size(px(96.)).flex_none().relative();
        let snail = if self.settings.animations {
            // It's a snail, so it takes its time.
            snail
                .with_animation(
                    "snail",
                    Animation::new(Duration::from_millis(1200)).with_easing(gpui::ease_out_quint()),
                    |d, t| d.left(px(-36. * (1. - t))),
                )
                .into_any_element()
        } else {
            snail.into_any_element()
        };
        let link = |id: &'static str, label: &'static str, kind: Kind, path: &'static str| {
            self.button(id, label, kind).on_click(move |_, _, cx| cx.open_url(&format!("{REPO}{path}")))
        };
        let rows = |items: Vec<Div>| {
            card().children(items.into_iter().enumerate().map(|(i, r)| {
                r.when(i > 0, |d| d.border_t_1().border_color(rgb(BORDER)))
            }))
        };
        let quiet = |text: String| div().text_size(px(13.)).text_color(rgb(MUTED)).child(text);

        page()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(24.))
                    .py(px(8.))
                    .child(snail)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(28.))
                                    .line_height(px(34.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Rofiant"),
                            )
                            .child(div().mt(px(2.)).text_size(px(15.)).child("Find out why your PC just lagged."))
                            .child(div().mt(px(6.)).text_size(px(13.)).text_color(rgb(MUTED)).child(VERSION)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(8.))
                    .mb(px(8.))
                    .child(link("github", "View on GitHub", Kind::Primary, ""))
                    .child(link("report", "Report a problem", Kind::Outline, "/issues/new")),
            )
            .child(rows(vec![self.update_row(cx)]))
            .child(section("Good to know"))
            .child(rows(vec![
                row("Private", "Everything stays on your PC. No accounts, ads or tracking.", div()),
                row("Free and open source", "Anyone can use it, change it and share it.", link("license", "Read the license", Kind::Outline, "/blob/main/LICENSE")),
                row("Why a snail?", "It's what a slow PC feels like. Its shell is the last minute, and the dark part is the moment it lagged.", div()),
            ]))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section("Your PC"))
                    .child(self.button("copy-details", "Copy", Kind::Outline).on_click(cx.listener(
                        |t, _, _, cx| {
                            let mut text = format!("Rofiant: {VERSION}\n");
                            for (name, value) in &t.pc {
                                text.push_str(&format!("{name}: {value}\n"));
                            }
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                            t.notice = Some("Copied. Paste it into your report.".into());
                            cx.notify();
                        },
                    ))),
            )
            .child(rows(self.pc.iter().map(|(name, value)| row(*name, "", quiet(value.clone()))).collect()))
            .child(section("Made with"))
            .child(rows(
                [("GPUI", "The interface, from the makers of Zed"), ("Inter", "The font"), ("Lucide", "The icons")]
                    .map(|(name, what)| row(name, "", quiet(what.into())))
                    .into(),
            ))
            .into_any_element()
    }

    fn dialog(&self, what: &Confirm, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match what {
            Confirm::Welcome => self.welcome(cx),
            _ => self.question(what, cx),
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000099))
            .opacity(self.motion.now.dialog)
            .child(content.relative().top(px(8. * (1. - self.motion.now.dialog))))
    }

    fn question(&self, what: &Confirm, cx: &mut Context<Self>) -> Div {
        let (title, detail, yes) = match what {
            Confirm::End(p, false) => (
                format!("End {} (PID {})?", p.name, p.pid),
                "Unsaved work in it may be lost.",
                "End process",
            ),
            Confirm::End(p, true) => (
                format!("Force close {} (PID {})?", p.name, p.pid),
                "It gets no chance to save. Unsaved work will be lost.",
                "Force close",
            ),
            Confirm::Clean => (
                "Empty the trash too?".into(),
                "Everything in it is deleted for good, along with the rest of your cleanup.",
                "Clean up",
            ),
            Confirm::History => (
                "Clear your history?".into(),
                "This removes every slowdown on the list. It can't be undone.",
                "Clear history",
            ),
            Confirm::Reset => (
                "Reset all settings?".into(),
                "Everything on this page goes back to how it started.",
                "Reset settings",
            ),
            Confirm::Welcome => unreachable!("has its own design"),
        };
        card()
            .w(px(340.))
            .p(px(16.))
            .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(title))
            .child(div().mt(px(4.)).text_size(px(13.)).text_color(rgb(MUTED)).child(detail))
            .child(
                div()
                    .mt(px(16.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("cancel", "Cancel", Kind::Ghost, true).on_click(
                        cx.listener(|t, _, _, cx| {
                            t.confirm = None;
                            cx.notify();
                        }),
                    ))
                    .child(
                        button("confirm", yes, Kind::Destructive, true)
                            .on_click(cx.listener(|t, _, _, cx| t.confirmed(cx))),
                    ),
            )
    }
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: Kind, tab: bool) -> Stateful<Div> {
    let (bg, fg, hover) = match kind {
        Kind::Primary => (Some(BRAND), 0x171717, 0xff8a7e),
        Kind::Destructive => (Some(RED), 0xffffff, 0xc42424),
        Kind::Outline | Kind::Ghost => (None, FG, ACCENT),
    };
    let id = id.into();
    let name = id.clone();
    div()
        .id(id)
        .debug_selector(move || name.to_string())
        .h(px(34.))
        .px(px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .border_1()
        .border_color(if kind == Kind::Outline { rgb(BORDER) } else { rgba(0) })
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(fg))
        .cursor_pointer()
        .when_some(bg, |d, c| d.bg(rgb(c)))
        .hover(move |s| s.bg(rgb(hover)))
        .active(|s| s.opacity(0.8))
        .when(tab, |d| d.tab_index(0).focus(|s| focus_ring(s, FG)))
        .child(label.into())
}

/// Rofiant desktop's dot spinner: a lit corner turning around a 3 by 3 grid.
fn spinner(id: &'static str, color: u32, animate: bool) -> AnyElement {
    // Which quarter of the turn lights each dot. The middle one stays dim.
    const TURN: [Option<f32>; 9] =
        [Some(0.), Some(0.), Some(0.25), Some(0.75), None, Some(0.25), Some(0.75), Some(0.5), Some(0.5)];
    let dots = move |time: f32| {
        TURN.chunks(3).map(move |line| {
            div().flex().gap(px(2.5)).children(line.iter().map(move |turn| {
                let glow = match turn.map(|turn| (time - turn).rem_euclid(1.)) {
                    None => 0.,
                    Some(t) if t < 0.25 => 1.,
                    Some(t) if t < 0.5 => (0.5 - t) * 4.,
                    Some(t) if t < 0.75 => 0.,
                    Some(t) => (t - 0.75) * 4.,
                };
                div().size(px(3.)).rounded_full().bg(rgb(color)).opacity(0.15 + 0.75 * glow)
            }))
        })
    };
    let grid = div().flex_none().flex().flex_col().gap(px(2.5));
    if !animate {
        return grid.children(dots(0.)).into_any_element();
    }
    grid.with_animation(id, Animation::new(Duration::from_millis(600)).repeat(), move |d, t| d.children(dots(t)))
        .into_any_element()
}

/// Gently pulses the grey shapes that stand in for content until it's loaded.
fn skeleton(shapes: Div, animate: bool) -> AnyElement {
    let shapes = shapes.debug_selector(|| "loading".into());
    if !animate {
        return shapes.into_any_element();
    }
    shapes
        .with_animation(
            "skeleton",
            Animation::new(Duration::from_secs(2)).repeat().with_easing(gpui::pulsating_between(0.5, 1.)),
            |d, t| d.opacity(t),
        )
        .into_any_element()
}

fn tile(side: f32, content: impl IntoElement) -> Div {
    div()
        .size(px(side))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(side / 4.))
        .bg(rgb(ACCENT))
        .text_size(px(side * 0.46))
        .font_weight(FontWeight::SEMIBOLD)
        .child(content)
}

fn bone(width: f32, height: f32) -> Div {
    div().w(px(width)).h(px(height)).flex_none().rounded(px(6.)).bg(rgb(SECONDARY))
}

fn page() -> Stateful<Div> {
    div().id("page").size_full().overflow_y_scroll().flex().flex_col().gap(px(12.)).p(px(28.))
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .rounded(px(12.))
        .bg(rgb(0x2b2b2b))
}

fn section(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .px(px(4.))
        .mt(px(12.))
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into())
}

fn row(title: impl Into<SharedString>, detail: impl Into<SharedString>, control: impl IntoElement) -> Div {
    let detail = detail.into();
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .p(px(16.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().text_size(px(14.)).child(title.into()))
                .when(!detail.is_empty(), |d| {
                    d.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(detail))
                }),
        )
        .child(control)
}

fn meter(label: &'static str, value: String, share: f32, hot: bool) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .text_size(px(13.))
        .child(
            div().flex().justify_between().child(label).child(
                div().text_color(rgb(if hot { HOT } else { MUTED })).child(value),
            ),
        )
        .child(
            div().w_full().h(px(8.)).rounded_full().bg(rgb(ACCENT)).child(
                div()
                    .h_full()
                    // Never thinner than it is tall, or the round ends break.
                    .min_w(px(8.))
                    .w(gpui::relative(share.clamp(0., 1.)))
                    .rounded_full()
                    .bg(rgb(if hot { HOT } else { FG })),
            ),
        )
}

/// A circle that's filled in clockwise from the top.
fn ring(share: f32, color: u32) -> gpui::Canvas<()> {
    gpui::canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            let width = px(9.);
            let radius = (b.size.width.min(b.size.height) - width) / 2.;
            let mut arc = |share: f32, color: u32| {
                const STEPS: usize = 90;
                let mut path = gpui::PathBuilder::stroke(width);
                for i in 0..=STEPS {
                    let turn = std::f32::consts::TAU * (share * i as f32 / STEPS as f32 - 0.25);
                    let at = b.center() + gpui::point(radius * turn.cos(), radius * turn.sin());
                    if i == 0 { path.move_to(at) } else { path.line_to(at) }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(color));
                }
            };
            arc(1., ACCENT);
            if share > 0. {
                arc(share, color);
            }
        },
    )
}

struct Tip(&'static str);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(rgb(ACCENT))
            .text_color(rgb(FG))
            .text_size(px(12.))
            .font_family("Inter")
            .child(self.0)
    }
}

fn tip(text: &'static str) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    move |_, cx| cx.new(|_| Tip(text)).into()
}

/// Lines from 0 to 1 over the last minute, with the newest reading on the right.
fn graph(lines: Vec<(&'static str, u32, Vec<f32>)>) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            // Lined up with the middle of the labels beside it.
            let (top, bottom) = (b.top() + px(6.), b.bottom() - px(6.));
            for part in [0., 0.5, 1.] {
                let y = top + (bottom - top) * part;
                let rule = Bounds::from_corners(gpui::point(b.left(), y), gpui::point(b.right(), y + gpui::px(1.)));
                window.paint_quad(gpui::fill(rule, rgb(BORDER)));
            }
            let step = b.size.width / (WINDOW - 1) as f32;
            // The first is the most important, so it's drawn last, on top.
            for (_, color, points) in lines.iter().rev() {
                if points.len() < 2 {
                    continue;
                }
                let mut path = gpui::PathBuilder::stroke(px(2.));
                for (i, value) in points.iter().enumerate() {
                    let x = b.right() - step * (points.len() - 1 - i) as f32;
                    let at = gpui::point(x, bottom - (bottom - top) * value.clamp(0., 1.));
                    if i == 0 { path.move_to(at) } else { path.line_to(at) }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(*color));
                }
            }
        },
    )
    .flex_1()
    .h_full()
}

fn drag_area(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(46.))
        .flex_none()
        .flex()
        .items_center()
        .on_mouse_down(MouseButton::Left, |e, window, _| {
            if e.click_count == 2 {
                window.zoom_window();
            } else {
                window.start_window_move();
            }
        })
}

/// `slide` is where the knob sits: 0 is off, 1 is on.
fn switch(id: impl Into<ElementId>, on: bool, slide: f32, tab: bool) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(40.))
        .h(px(24.))
        .p(px(2.))
        .flex_none()
        .flex()
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(rgba(0))
        .cursor_pointer()
        .bg(rgb(if on { BRAND } else { 0x4a4a4a }))
        .when(tab, |d| d.tab_index(0).focus(|s| focus_ring(s, FG)))
        .child(div().size(px(18.)).ml(px(16. * slide)).rounded_full().bg(rgb(0xffffff)))
}

fn auto_mode(s: &Settings, playing: bool, on_battery: bool) -> Option<&'static str> {
    if playing && (!on_battery || s.game_mode_on_battery) {
        Some("performance")
    } else if on_battery && s.save_on_battery {
        Some("power-saver")
    } else {
        None
    }
}

/// Full desktops are few and well known, so any other name is a window manager.
fn is_window_manager(desktop: &str) -> bool {
    const DESKTOPS: [&str; 17] = [
        "gnome", "kde", "xfce", "x-cinnamon", "cinnamon", "mate", "lxqt", "lxde", "budgie", "pantheon", "unity",
        "deepin", "dde", "cosmic", "enlightenment", "ukui", "tde",
    ];
    // Without a name there's no telling, so nothing is taken away.
    !desktop.is_empty() && !desktop.split(':').any(|d| DESKTOPS.contains(&d.to_lowercase().as_str()))
}

fn resize_edge(p: Point<Pixels>, s: Size<Pixels>) -> Option<ResizeEdge> {
    let e = px(5.);
    let (l, r, t, b) = (p.x < e, p.x > s.width - e, p.y < e, p.y > s.height - e);
    Some(match (l, r, t, b) {
        (true, _, true, _) => ResizeEdge::TopLeft,
        (_, true, true, _) => ResizeEdge::TopRight,
        (true, _, _, true) => ResizeEdge::BottomLeft,
        (_, true, _, true) => ResizeEdge::BottomRight,
        (true, ..) => ResizeEdge::Left,
        (_, true, ..) => ResizeEdge::Right,
        (_, _, true, _) => ResizeEdge::Top,
        (_, _, _, true) => ResizeEdge::Bottom,
        _ => return None,
    })
}

impl Render for Rofiant {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        LIGHT.store(
            match self.settings.theme {
                0 => false,
                1 => true,
                _ => matches!(window.appearance(), gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight),
            },
            Relaxed,
        );
        ZOOM.store([90, 100, 115, 130].get(self.settings.size).copied().unwrap_or(100), Relaxed);
        self.animate(window);
        let moving = self.motion.now;
        let body = match self.page {
            Page::Overview => self.overview(cx),
            Page::Processes => self.processes(window, cx),
            Page::History => self.history_page(cx),
            Page::Optimize => self.optimize(cx),
            Page::Storage => self.storage_page(cx),
            Page::Settings => self.settings_page(cx),
            Page::About => self.about_page(cx),
        };
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(|_: &Tab, window, _| {
                KEYBOARD.store(true, Relaxed);
                window.focus_next()
            })
            .on_action(|_: &TabPrev, window, _| {
                KEYBOARD.store(true, Relaxed);
                window.focus_prev()
            })
            .capture_any_mouse_down(|e, window, cx| {
                KEYBOARD.store(false, Relaxed);
                // This window draws its own frame, so it handles its own resize edges.
                let edge = resize_edge(e.position, window.viewport_size());
                if let (MouseButton::Left, Some(edge)) = (e.button, edge) {
                    window.start_window_resize(edge);
                    cx.stop_propagation();
                }
            })
            .relative()
            .size_full()
            .flex()
            .bg(rgb(SIDEBAR))
            .text_color(rgb(FG))
            .font_family("Inter")
            .map(|mut d| {
                let equal_digits = gpui::FontFeatures(Arc::new(vec![("tnum".into(), 1)]));
                d.text_style().get_or_insert_default().font_features = Some(equal_digits);
                d
            })
            .child(self.sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.title_bar(window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .mr(px(8.))
                            .mb(px(8.))
                            .rounded(px(12.))
                            .overflow_hidden()
                            .border_1()
                            .border_color(rgb(LINE))
                            .bg(rgb(BG))
                            .child(
                                div()
                                    .size_full()
                                    .relative()
                                    .top(px(6. * (1. - moving.page)))
                                    .opacity(moving.page)
                                    .child(body),
                            ),
                    ),
            )
            .when_some(self.alert.clone(), |d, (text, left)| {
                let part = |seconds: f32| gpui::relative(seconds / ALERT_SECS as f32);
                let time = div().h_full().rounded_full().bg(rgb(HOT)).w(part(left as f32));
                let time = if self.settings.animations {
                    // Glides through one second, then waits for the next one to be counted.
                    time.with_animation(
                        ("alert-time", left),
                        Animation::new(Duration::from_secs(1)),
                        move |d, t| d.w(part(left as f32 - t)),
                    )
                    .into_any_element()
                } else {
                    time.into_any_element()
                };
                d.child(
                    card()
                        .absolute()
                        .top(px(56. - 8. * (1. - moving.alert)))
                        .right(px(20.))
                        .w(px(420.))
                        .opacity(moving.alert)
                        .occlude()
                        .p(px(16.))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .shadow_lg()
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(HOT))
                                .child("Your PC slowed down"),
                        )
                        .child(div().mt(px(2.)).text_size(px(13.)).child(text))
                        .child(
                            div()
                                .mt(px(12.))
                                .flex()
                                .gap(px(8.))
                                .child(self.button("alert-why", "Find out why", Kind::Primary).on_click(
                                    cx.listener(|t, _, _, cx| {
                                        t.alert = None;
                                        t.diagnose(WINDOW);
                                        t.go(Page::Overview, cx);
                                    }),
                                ))
                                .child(self.button("alert-history", "See history", Kind::Outline).on_click(
                                    cx.listener(|t, _, _, cx| {
                                        t.alert = None;
                                        t.go(Page::History, cx);
                                    }),
                                ))
                                .child(self.button("alert-dismiss", "Dismiss", Kind::Ghost).on_click(
                                    cx.listener(|t, _, _, cx| {
                                        t.alert = None;
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(div().mt(px(14.)).h(px(3.)).rounded_full().bg(rgb(BORDER)).child(time)),
                )
            })
            .children(self.update_toast(cx))
            .when_some(self.notice.clone(), |d, text| {
                d.child(
                    card()
                        .absolute()
                        .bottom(px(16. - 8. * (1. - moving.notice)))
                        .opacity(moving.notice)
                        .right(px(16.))
                        .max_w(px(420.))
                        .occlude()
                        .flex_row()
                        .items_center()
                        .gap(px(12.))
                        .pl(px(16.))
                        .p(px(8.))
                        .shadow_lg()
                        .text_size(px(13.))
                        .child(div().min_w_0().pl(px(8.)).child(text))
                        .child(self.button("dismiss", "Dismiss", Kind::Ghost).on_click(cx.listener(
                            |t, _, _, cx| {
                                t.notice = None;
                                cx.notify();
                            },
                        ))),
                )
            })
            .when_some(self.confirm.clone(), |d, what| d.child(self.dialog(&what, cx)))
    }
}

fn main() {
    // Updates use this to check that a new version runs before switching to it.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("rofiant-monitor {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    Application::new().with_assets(Icons).run(|cx: &mut App| {
        cx.text_system()
            .add_fonts(vec![
                Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Regular.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Medium.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/Inter-SemiBold.ttf").as_slice()),
            ])
            .expect("the bundled Inter font is valid");
        cx.bind_keys([
            KeyBinding::new("tab", Tab, None),
            KeyBinding::new("shift-tab", TabPrev, None),
        ]);
        cx.on_window_closed(|cx| {
            // Nothing should stay frozen once the app that froze it is gone.
            monitor::resume_all();
            cx.quit()
        })
        .detach();
        let bounds = Bounds::centered(None, size(gpui::px(1080.), gpui::px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(gpui::px(900.), gpui::px(600.))),
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some("ca.rofiant.performance".into()),
                titlebar: Some(TitlebarOptions { title: Some("Rofiant".into()), ..Default::default() }),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Rofiant::new(window, cx)),
        )
        .expect("Rofiant couldn't open a window");
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

    fn click(cx: &mut VisualTestContext, name: &'static str) {
        cx.run_until_parked();
        let at = cx.debug_bounds(name).unwrap_or_else(|| panic!("no {name} on screen")).center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    fn wait(cx: &mut VisualTestContext, secs: usize) {
        for _ in 0..secs {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        }
    }

    #[test]
    fn tells_window_managers_from_desktops() {
        for wm in ["mango", "Hyprland", "sway:wlroots", "niri", "i3"] {
            assert!(is_window_manager(wm), "{wm}");
        }
        for desktop in ["KDE", "ubuntu:GNOME", "Budgie:GNOME", "X-Cinnamon", "COSMIC", ""] {
            assert!(!is_window_manager(desktop), "{desktop}");
        }
    }

    #[test]
    fn picks_a_power_mode() {
        let mut s = Settings::default();
        assert_eq!(auto_mode(&s, false, false), None);
        assert_eq!(auto_mode(&s, true, false), Some("performance"));
        assert_eq!(auto_mode(&s, true, true), None);
        s.save_on_battery = true;
        assert_eq!(auto_mode(&s, false, false), None, "plugged in");
        assert_eq!(auto_mode(&s, true, true), Some("power-saver"));
        s.game_mode_on_battery = true;
        assert_eq!(auto_mode(&s, true, true), Some("performance"));
        assert_eq!(auto_mode(&s, false, true), Some("power-saver"));
    }

    #[test]
    fn animations_start_and_finish() {
        assert_eq!(ease(Duration::ZERO, 140.), 0.);
        assert!((0.5..1.).contains(&ease(Duration::from_millis(70), 140.)));
        assert_eq!(ease(Duration::from_secs(9), 140.), 1.);
    }

    #[test]
    fn recheck_counts_only_full_post_click_intervals() {
        let click = Instant::now();
        let mut check = Recheck::new(click);
        assert_eq!(check.observe(click - Duration::from_millis(500)), None);
        let baseline = click + Duration::from_millis(500);
        assert_eq!(check.observe(baseline), None);
        for secs in [1, 3, 7, 9] {
            assert_eq!(check.observe(baseline + Duration::from_secs(secs)), None);
        }
        assert_eq!(check.seconds_left, 1);
        assert_eq!(check.observe(baseline + Duration::from_secs(10)), Some(5));
    }

    // Never confirms the trash or changes settings: this runs on the developer's own PC.
    #[gpui::test]
    fn click_through(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.bind_keys([KeyBinding::new("tab", Tab, None), KeyBinding::new("shift-tab", TabPrev, None)])
        });
        // Left over from a test that happened to have the same number.
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("rofiant-test-{}", std::process::id())));
        let (app, cx) = cx.add_window_view(Rofiant::new);
        assert!(settings::first_time() && !optimize::opens_at_login());
        click(cx, "welcome-login");
        assert!(optimize::opens_at_login());
        click(cx, "welcome-login");
        assert!(!optimize::opens_at_login());
        assert!(settings::first_time(), "nothing to save yet");
        click(cx, "welcome-notify");
        assert!(app.read_with(cx, |t, _| !t.settings.notify_app && !t.settings.notify_desktop));
        click(cx, "welcome-notify");
        click(cx, "get-started");
        assert!(app.read_with(cx, |t, _| t.confirm.is_none()) && !settings::first_time());
        // Real lag during the test would cover the buttons with a message about it.
        app.update(cx, |t, _| t.settings.notify_app = false);
        cx.run_until_parked();
        assert!(cx.debug_bounds("loading").is_some(), "shows a skeleton at first");
        wait(cx, 6);
        assert!(app.read_with(cx, |t, _| !t.loading()), "then the real thing");
        assert!(cx.debug_bounds("app-0").is_some());

        click(cx, "why");
        assert!(app.read_with(cx, |t, _| t.diagnosis.is_some()));

        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        wait(cx, 1);
        click(cx, "Processes");
        let key = app.read_with(cx, |t, _| {
            let p = t.procs.iter().find(|p| p.pid.as_u32() == child.id()).expect("listed");
            (p.pid, p.start)
        });
        app.update(cx, |t, _| {
            let real = t.procs.clone();
            let hog = |pid, parent| Proc {
                pid: Pid::from_u32(pid),
                parent: Some(Pid::from_u32(parent)),
                name: "hog".into(),
                mem: 5,
                mine: true,
                ..real[0].clone()
            };
            t.procs = vec![hog(11, 1), hog(12, 11), hog(13, 11)];
            t.refresh_shown();
            assert_eq!((t.shown.len(), t.shown[0].count, t.shown[0].proc.mem), (1, 3, 15));
            t.open_app("hog", true);
            t.refresh_shown();
            assert_eq!(t.shown.len(), 4);
            assert_eq!(t.chosen().unwrap().pid.as_u32(), 11, "ends the one that started the rest");
            t.procs.push(hog(20, 1));
            assert!(t.chosen().is_none(), "opened twice");
            t.open_app("hog", false);
            t.refresh_shown();
            assert_eq!(t.shown.len(), 1);
            t.selected = Some(Pick::Process((Pid::from_u32(12), real[0].start)));
            t.refresh_shown();
            assert!(t.selected.is_some() && t.shown.len() == 5, "stays in view");
            (t.procs, t.selected) = (real, None);
            t.opened.clear();
            t.refresh_shown();
        });
        app.update_in(cx, |t, window, cx| {
            window.focus(&t.search_focus);
            cx.notify();
        });
        cx.run_until_parked();
        let typed = |cx: &mut VisualTestContext| app.read_with(cx, |t, _| t.search.clone());
        cx.simulate_input("abc");
        cx.simulate_keystrokes("ctrl-a ctrl-x");
        assert_eq!(typed(cx), "");
        cx.simulate_keystrokes("ctrl-v ctrl-v");
        assert_eq!(typed(cx), "abcabc");
        cx.simulate_keystrokes("ctrl-a backspace");
        assert_eq!(typed(cx), "");
        cx.simulate_input("wrong");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(&key.0.to_string());
        app.read_with(cx, |t, _| assert_eq!(t.shown.len(), 1, "search {:?}", t.search));
        // The only row sits under the title bar, search box and column headings.
        let end = cx.debug_bounds("end").unwrap();
        cx.simulate_click(point(px(400.), end.bottom() + px(60.)), Modifiers::default());
        cx.run_until_parked();
        assert_eq!(app.read_with(cx, |t, _| t.selected.clone()), Some(Pick::Process(key)));

        app.update_in(cx, |t, _, cx| {
            t.search = "no-matching-process-for-this-test".into();
            cx.notify();
        });
        click(cx, "end");
        assert!(app.read_with(cx, |t, _| t.selected.is_none() && t.confirm.is_none()));
        assert!(child.try_wait().unwrap().is_none());

        app.update_in(cx, |t, window, cx| {
            t.search = key.0.to_string();
            window.focus(&t.search_focus);
            cx.notify();
        });
        cx.run_until_parked();
        // From search, Tab passes Clear, End, and the four sort headers.
        cx.simulate_keystrokes("tab tab tab tab tab tab tab down");
        assert_eq!(app.read_with(cx, |t, _| t.selected.clone()), Some(Pick::Process(key)));

        let state = || {
            let stat = std::fs::read_to_string(format!("/proc/{}/stat", key.0)).unwrap();
            stat.rsplit_once(") ").unwrap().1.chars().next().unwrap()
        };
        let becomes_paused = |paused: bool| {
            (0..100).any(|_| {
                std::thread::sleep(Duration::from_millis(5));
                (state() == 'T') == paused
            })
        };
        click(cx, "game");
        assert_eq!(settings::load().games, "sleep");
        click(cx, "game");
        assert_eq!(settings::load().games, "");
        click(cx, "pause");
        assert!(becomes_paused(true));
        wait(cx, 1);
        click(cx, "pause");
        assert!(becomes_paused(false), "the same button resumes it");
        wait(cx, 1);
        click(cx, "pause");
        assert!(becomes_paused(true));
        monitor::resume_all();
        assert!(becomes_paused(false), "closing Rofiant resumes it");
        click(cx, "dismiss");
        wait(cx, 1);
        click(cx, "pause");
        assert!(becomes_paused(true));
        // Ending it below also shows that a paused app can still be closed.
        wait(cx, 1);

        click(cx, "end");
        click(cx, "cancel");
        assert!(child.try_wait().unwrap().is_none(), "cancel must not end it");
        click(cx, "end");
        cx.simulate_keystrokes("escape");
        assert!(app.read_with(cx, |t, _| t.confirm.is_none()));
        assert!(child.try_wait().unwrap().is_none(), "escape must not end it");
        click(cx, "end");
        click(cx, "confirm");
        child.wait().unwrap();
        click(cx, "dismiss");
        click(cx, "clear");
        assert!(app.read_with(cx, |t, _| t.search.is_empty() && t.notice.is_none()));

        // Tall enough to reach every button without scrolling.
        cx.simulate_resize(size(gpui::px(1200.), gpui::px(3000.)));
        click(cx, "Optimize");
        assert!(app.read_with(cx, |t, _| t.opt.as_ref().is_some_and(|o| !o.checks.is_empty()) && !t.busy));
        // Something to find on the Storage page.
        let stuff = storage::home().join("stuff");
        std::fs::create_dir_all(stuff.join("inside")).unwrap();
        std::fs::write(stuff.join("inside/file.mp4"), vec![1; 2 << 20]).unwrap();
        click(cx, "Storage");
        click(cx, "item-0");
        assert!(app.read_with(cx, |t, _| t.folder == stuff && t.items.as_ref().is_some_and(|i| i.len() == 1)));
        click(cx, "folder-up");
        assert!(app.read_with(cx, |t, _| t.folder == storage::home()));
        std::fs::write(stuff.join("copy.mp4"), vec![1; 2 << 20]).unwrap();
        let dupes = |cx: &mut VisualTestContext| {
            app.read_with(cx, |t, _| match &t.dupes {
                Dupes::Found(groups) => groups.iter().map(|g| g.files.len()).collect::<Vec<_>>(),
                _ => panic!("still scanning"),
            })
        };
        click(cx, "find-dupes");
        assert_eq!(dupes(cx), [2]);
        click(cx, "trash-copy-0-0");
        assert!(dupes(cx).is_empty() && !stuff.join("copy.mp4").exists() && stuff.join("inside/file.mp4").exists());
        click(cx, "undo-trash");
        assert!(dupes(cx) == [2] && stuff.join("copy.mp4").exists());
        assert!(app.read_with(cx, |t, _| t.trashed.is_empty()));
        app.update(cx, |t, _| t.notice = None);
        click(cx, "scan");
        assert!(app.read_with(cx, |t, _| t.cleanup == Cleanup::Found && !t.cleaning.contains(&Leftover::Trash)));
        // What there is to find depends on the PC.
        app.update(cx, |t, cx| {
            t.storage.as_mut().unwrap().leftovers = vec![(Leftover::Flatpak, None)];
            t.cleaning = vec![Leftover::Flatpak];
            cx.notify();
        });
        click(cx, "clean");
        assert!(app.read_with(cx, |t, _| t.confirm.is_none()));
        assert_eq!(app.read_with(cx, |t, _| t.cleanup), Cleanup::Found, "nothing is cleaned while testing");
        // A message that stays up hides the one about updates.
        assert!(app.update(cx, |t, _| t.notice.take()).is_some());
        app.update(cx, |t, cx| {
            t.storage.as_mut().unwrap().leftovers = vec![(Leftover::Trash, Some(5))];
            t.cleaning.clear();
            cx.notify();
        });
        click(cx, "Trash");
        {
            click(cx, "clean");
            assert!(app.read_with(cx, |t, _| t.confirm.is_some()), "asks before emptying the trash");
            // Behind the dialog, the sidebar must not respond.
            click(cx, "Overview");
            assert!(app.read_with(cx, |t, _| t.page == Page::Storage));
            click(cx, "cancel");
        }
        click(cx, "Overview");
        click(cx, "score");
        assert!(app.read_with(cx, |t, _| t.page == Page::Optimize));
        app.update(cx, |t, cx| {
            let bad = optimize::Check { name: "Restart", good: false, detail: String::new(), command: None };
            t.opt.as_mut().unwrap().checks = vec![bad];
            cx.notify();
        });
        let score = |cx: &mut VisualTestContext| app.read_with(cx, |t, _| optimize::score(&t.problems()).0);
        assert_eq!(score(cx), 90);
        app.update(cx, |t, cx| {
            t.opt.as_mut().unwrap().checks[0].command = Some("true");
            cx.notify();
        });
        click(cx, "fix-0");
        assert!(app.update(cx, |t, _| t.notice.take()).is_some_and(|n| n.starts_with(optimize::NO_POPUP)));
        assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("sudo sh -c 'true'"));
        app.update(cx, |t, cx| {
            let bad = optimize::Check { name: "Restart", good: false, detail: String::new(), command: None };
            t.opt.as_mut().unwrap().checks = vec![bad];
            cx.notify();
        });
        click(cx, "ignore-0");
        assert_eq!(score(cx), 100);
        assert_eq!(settings::load().ignored, "Restart");
        click(cx, "ignore-0");
        assert_eq!(score(cx), 90);
        app.update(cx, |t, cx| {
            let opt = t.opt.as_mut().unwrap();
            opt.battery = Some(Default::default());
            opt.modes = vec!["power-saver".into(), "performance".into()];
            cx.notify();
        });
        let procs = app.update(cx, |t, cx| {
            t.settings.pause_apps = "aaa,bbb".into();
            cx.notify();
            std::mem::take(&mut t.procs)
        });
        click(cx, "pause-app-0");
        assert_eq!(settings::load().pause_apps, "bbb");
        click(cx, "pause-app-0");
        assert_eq!(settings::load().pause_apps, "");
        app.update(cx, |t, _| t.procs = procs);
        click(cx, "save-on-battery");
        click(cx, "game-mode-battery");
        assert!(app.read_with(cx, |t, _| t.settings.save_on_battery && t.settings.game_mode_on_battery));
        click(cx, "Overview");
        click(cx, "see-optimize");
        assert!(app.read_with(cx, |t, _| t.page == Page::Optimize));
        click(cx, "Overview");
        click(cx, "app-0");
        assert!(app.read_with(cx, |t, _| t.page == Page::Processes && !t.shown.is_empty()));
        click(cx, "Overview");

        click(cx, "History");
        app.update(cx, |t, cx| {
            let lag = Sample {
                stall: monitor::Stall { mem: Some(50.), ..Default::default() },
                apps: vec![monitor::AppUse { name: "hog".into(), mem: 9, ..Default::default() }],
                ..Default::default()
            };
            t.events.clear();
            t.spotter = history::Spotter::new();
            t.settings.notify_app = true;
            for _ in 0..8 {
                t.tick(lag.clone(), t.procs.clone(), Instant::now(), cx);
            }
        });
        cx.run_until_parked();
        let saved = history::load();
        assert_eq!(saved.len(), 1);
        assert_eq!((saved[0].cause, saved[0].app.as_deref()), (monitor::Cause::Memory, Some("hog")));
        let alert = |cx: &mut VisualTestContext| app.read_with(cx, |t, _| t.alert.clone());
        assert!(alert(cx).is_some_and(|a| a.0.contains("hog was using the most")));
        app.update(cx, |t, _| t.diagnosis = None);
        click(cx, "alert-why");
        assert!(alert(cx).is_none());
        assert!(app.read_with(cx, |t, _| t.page == Page::Overview && t.diagnosis.is_some()));
        click(cx, "History");
        app.update(cx, |t, cx| {
            t.alert = Some(("hi".into(), 5));
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "alert-dismiss");
        assert!(alert(cx).is_none());
        app.update(cx, |t, _| t.settings.notify_app = false);
        // It goes away by itself, even while another app is in use.
        app.update(cx, |t, _| (t.alert, t.active) = (Some(("hi".into(), 2)), false));
        wait(cx, 4);
        assert!(alert(cx).is_none());
        app.update(cx, |t, _| t.active = true);

        click(cx, "clear-history");
        click(cx, "cancel");
        assert_eq!(history::load().len(), 1);
        click(cx, "clear-history");
        click(cx, "confirm");
        assert!(history::load().is_empty());

        click(cx, "About");
        // Set by hand: tests shouldn't depend on the internet, and can't really update.
        app.update(cx, |t, cx| {
            t.update = Update::Available;
            cx.notify();
        });
        for (page, button) in [("Overview", "toast-update"), ("About", "update"), ("Settings", "update")] {
            click(cx, page);
            click(cx, button);
            assert!(app.read_with(cx, |t, _| t.update == Update::Available && t.notice.is_some()), "can retry");
            click(cx, "dismiss");
        }
        click(cx, "toast-later");
        assert!(app.update(cx, |t, cx| t.update_toast(cx).is_none()));
        click(cx, "About");
        click(cx, "copy-details");
        let copied = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
        assert!(copied.contains(env!("CARGO_PKG_VERSION")) && copied.contains("Kernel: "), "{copied}");
        click(cx, "dismiss");

        click(cx, "Settings");
        click(cx, "°F");
        click(cx, "Light");
        assert!(LIGHT.load(Relaxed));
        click(cx, "Huge");
        assert_eq!(ZOOM.load(Relaxed), 130);
        click(cx, "Normal");
        click(cx, "show-graphics");
        assert!(app.read_with(cx, |t, _| t.motion.now.flip < 1.), "switches slide");
        click(cx, "animations");
        click(cx, "Overview");
        assert!(app.read_with(cx, |t, _| t.motion.now.page == 1. && t.motion.now.flip == 1.), "off means off");
        click(cx, "Settings");
        click(cx, "sidebar");
        let saved = settings::load();
        assert!(saved.fahrenheit && !saved.sidebar_open && !saved.show_graphics, "settings are saved");
        app.update_in(cx, |t, window, cx| t.ask(Confirm::Reset, window, cx));
        click(cx, "confirm");
        assert_eq!(settings::load(), Settings::default());
        // Test windows never draw the next frame, so the sidebar would stay half open.
        app.update(cx, |t, _| t.settings.animations = false);
        click(cx, "sidebar");
        // Pages stay reachable from the closed sidebar.
        click(cx, "Overview");
        assert!(app.read_with(cx, |t, _| t.page == Page::Overview));
        click(cx, "sidebar");
        assert!(app.read_with(cx, |t, _| t.settings.sidebar_open));
        click(cx, "Overview");

        cx.simulate_keystrokes("tab");
        // GPUI clicks when Enter is released.
        cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse("enter").unwrap() });
        assert!(app.read_with(cx, |t, _| t.page != Page::Overview), "keyboard can change page");
    }
}

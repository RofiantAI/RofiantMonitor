mod monitor;
mod optimize;

use gpui::{
    AnyElement, App, Application, AssetSource, Bounds, Context, Div, ElementId, FocusHandle,
    FontWeight, Image, ImageFormat, KeyBinding, KeyDownEvent, MouseButton, PathBuilder, Pixels,
    Point, ResizeEdge, SharedString, Size, Stateful, TitlebarOptions, Window, WindowBounds,
    WindowDecorations, WindowOptions, actions, canvas, div, img, point, prelude::*, px, rgb, rgba,
    size, svg, uniform_list,
};
use monitor::{Diagnosis, Monitor, Proc, Sample, WINDOW, bytes};
use std::{borrow::Cow, cmp::Reverse, collections::VecDeque, sync::Arc, time::Duration};
use sysinfo::Pid;

actions!(rofiant, [Tab, TabPrev]);

// Rofiant desktop's dark palette (Desktop/apps/desktop/src/index.css).
const BG: u32 = 0x242424;
const SIDEBAR: u32 = 0x141414;
const CARD: u32 = 0x303030;
const SECONDARY: u32 = 0x383838;
const ACCENT: u32 = 0x424242;
const BORDER: u32 = 0x3d3d3d;
const FG: u32 = 0xf7f7f7;
const MUTED: u32 = 0xa6a6a6;
const RING: u32 = 0xbfbfbf;
const RED: u32 = 0xdc2828;

const SIDEBAR_W: f32 = 224.;
const RECHECK_SECS: usize = 10;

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
            "optimize" => r#"<path d="M13 2 3 14h9l-1 8 10-12h-9l1-8z"/>"#,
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
    Optimize,
}

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Name,
    Cpu,
    Memory,
    Disk,
}

#[derive(Clone)]
enum Confirm {
    End(Proc, bool),
    Trash,
    Thumbnails,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Primary,
    Outline,
    Ghost,
    Destructive,
}

struct Rofiant {
    focus: FocusHandle,
    search_focus: FocusHandle,
    logo: Arc<Image>,
    page: Page,
    history: VecDeque<Sample>,
    procs: Vec<Proc>,
    shown: Vec<Proc>,
    search: String,
    sort: Sort,
    descending: bool,
    selected: Option<(Pid, u64)>,
    /// Asked to end politely already, so the next attempt may force it.
    asked: Option<(Pid, u64)>,
    diagnosis: Option<Diagnosis>,
    recheck: Option<usize>,
    opt: Option<optimize::State>,
    busy: bool,
    confirm: Option<Confirm>,
    notice: Option<SharedString>,
}

impl Rofiant {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        cx.spawn(async move |this, cx| {
            let mut mon = cx.background_spawn(async { Monitor::new() }).await;
            loop {
                let ((sample, procs), back) = cx
                    .background_spawn(async move {
                        let r = mon.sample();
                        (r, mon)
                    })
                    .await;
                mon = back;
                if this.update(cx, |t, cx| t.tick(sample, procs, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();

        Self {
            focus,
            search_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            logo: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../assets/logo.png").to_vec(),
            )),
            page: Page::Overview,
            history: VecDeque::new(),
            procs: Vec::new(),
            shown: Vec::new(),
            search: String::new(),
            sort: Sort::Cpu,
            descending: true,
            selected: None,
            asked: None,
            diagnosis: None,
            recheck: None,
            opt: None,
            busy: false,
            confirm: None,
            notice: None,
        }
    }

    fn tick(&mut self, sample: Sample, procs: Vec<Proc>, cx: &mut Context<Self>) {
        self.history.push_back(sample);
        if self.history.len() > WINDOW {
            self.history.pop_front();
        }
        self.procs = procs;
        if let Some(left) = self.recheck {
            if left <= 1 {
                self.recheck = None;
                self.diagnose(RECHECK_SECS);
            } else {
                self.recheck = Some(left - 1);
            }
        }
        cx.notify();
    }

    fn diagnose(&mut self, secs: usize) {
        let all = self.history.make_contiguous();
        self.diagnosis = Some(monitor::diagnose(&all[all.len().saturating_sub(secs)..]));
    }

    fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        if page == Page::Optimize {
            self.work(|| Ok(()), cx);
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
                    t.notice = Some(e.into());
                }
                cx.notify();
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
            Some(Confirm::Trash) => self.work(optimize::empty_trash, cx),
            Some(Confirm::Thumbnails) => self.work(optimize::clear_thumbnails, cx),
            None => {}
        }
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "escape" && self.confirm.take().is_some() {
            cx.notify();
        }
    }

    // shortcut: types and deletes at the end only, use gpui-component's Input if people
    // need a cursor, paste or non-Latin input.
    fn on_search_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.is_some() {
            return;
        }
        let k = &e.keystroke;
        match k.key.as_str() {
            "backspace" => {
                self.search.pop();
            }
            "escape" => self.search.clear(),
            _ if k.modifiers.control || k.modifiers.alt || k.modifiers.platform => return,
            _ => match &k.key_char {
                Some(c) if !c.chars().any(char::is_control) => self.search.push_str(c),
                _ => return,
            },
        }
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
                .w(px(48.))
                .h(px(44.))
                .flex()
                .items_center()
                .justify_center()
                .hover(move |s| s.bg(rgb(hover)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(name, if name == "close" { 16. } else { 14. }, color))
        };
        div()
            .id("titlebar")
            .h(px(44.))
            .w_full()
            .flex_none()
            .flex()
            .on_mouse_down(MouseButton::Left, |e, window, _| {
                if e.click_count == 2 {
                    window.zoom_window();
                } else {
                    window.start_window_move();
                }
            })
            .child(
                div()
                    .w(px(SIDEBAR_W))
                    .h_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(16.))
                    .bg(rgb(SIDEBAR))
                    .border_r_1()
                    .border_color(rgb(BORDER))
                    .child(img(self.logo.clone()).size(px(22.)))
                    .child(
                        div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Rofiant"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_end()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(control("minimize", ACCENT).on_click(|_, w, _| w.minimize_window()))
                    .child(control("maximize", ACCENT).on_click(|_, w, _| w.zoom_window()))
                    .child(
                        control("close", RED)
                            .on_click(cx.listener(|_, _, window, _| window.remove_window())),
                    ),
            )
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let item = |page: Page, name: &'static str, label: &'static str| {
            let on = self.page == page;
            div()
                .id(label)
                .debug_selector(move || label.into())
                .h(px(36.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(10.))
                .border_1()
                .border_color(gpui::transparent_black())
                .text_size(px(14.))
                .text_color(rgb(if on { FG } else { MUTED }))
                .cursor_pointer()
                .when(on, |d| d.bg(rgb(SECONDARY)))
                .when(!on, |d| d.hover(|s| s.bg(rgb(BG)).text_color(rgb(FG))))
                .when(self.confirm.is_none(), |d| {
                    d.tab_index(0).focus(|s| s.border_color(rgb(RING)))
                })
                .child(icon(name, 16., if on { FG } else { MUTED }))
                .child(label)
                .on_click(cx.listener(move |t, _, _, cx| t.go(page, cx)))
        };
        div()
            .w(px(SIDEBAR_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(12.))
            .bg(rgb(SIDEBAR))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(item(Page::Overview, "overview", "Overview"))
            .child(item(Page::Processes, "processes", "Processes"))
            .child(item(Page::Optimize, "optimize", "Optimize"))
    }

    fn overview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let last = self.history.back().cloned().unwrap_or_default();
        let ready = self.history.len() >= 5;
        let series = |f: fn(&Sample) -> f32| self.history.iter().map(f).collect::<Vec<f32>>();
        let disk_top = self.history.iter().map(|s| s.disk).max().unwrap_or(0).max(10 << 20) as f32;
        let disk: Vec<f32> = self.history.iter().map(|s| s.disk as f32 / disk_top).collect();
        let memory = format!("{} of {}", bytes(last.mem_used), bytes(last.mem_total));

        let (title, detail, advice) = match (&self.diagnosis, self.recheck) {
            (_, Some(left)) => (
                "Checking again".to_string(),
                format!("Use your PC normally for {left} more seconds."),
                String::new(),
            ),
            (Some(d), _) => (d.title.clone(), d.detail.clone(), d.advice.clone()),
            _ => (
                "Did your PC just lag?".into(),
                "Rofiant remembers the last minute, so it can look back at what happened.".into(),
                String::new(),
            ),
        };
        let mut actions = div().flex().gap(px(8.)).mt(px(16.));
        if self.recheck.is_none() {
            let label = if !ready {
                "Getting ready"
            } else if self.diagnosis.is_some() {
                "Look again"
            } else {
                "Find out why"
            };
            actions = actions.child(
                self.button("why", label, Kind::Primary)
                    .when(!ready, |d| d.opacity(0.5))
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
                                t.go(Page::Processes, cx);
                            }),
                        ),
                    );
                }
                if d.cause != monitor::Cause::Unknown {
                    actions = actions.child(
                        self.button("fixed", "I tried that", Kind::Ghost).on_click(cx.listener(
                            |t, _, _, cx| {
                                t.recheck = Some(RECHECK_SECS);
                                cx.notify();
                            },
                        )),
                    );
                }
            }
        }

        page()
            .child(
                card()
                    .p(px(24.))
                    .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().mt(px(6.)).text_size(px(14.)).text_color(rgb(MUTED)).child(detail))
                    .when(!advice.is_empty(), |d| {
                        d.child(div().mt(px(12.)).text_size(px(14.)).child(advice))
                    })
                    .child(actions),
            )
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .child(stat("Processor", format!("{:.0}%", last.cpu), series(|s| s.cpu / 100.)))
                    .child(stat(
                        "Memory",
                        memory,
                        series(|s| s.mem_used as f32 / s.mem_total.max(1) as f32),
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .child(stat("Disk", format!("{}/s", bytes(last.disk)), disk))
                    .child(stat(
                        "Processor heat",
                        last.temp.map_or("Not available".into(), |t| format!("{t:.0}°C")),
                        if last.temp.is_some() {
                            series(|s| s.temp.unwrap_or(0.) / 110.)
                        } else {
                            Vec::new()
                        },
                    )),
            )
            .when_some(last.gpu, |d, g| {
                let heat = g.temp.map_or(String::new(), |t| format!(", {t:.0}°C"));
                d.child(
                    div()
                        .flex()
                        .gap(px(16.))
                        .child(stat(
                            "Graphics card",
                            format!("{:.0}%{heat}", g.busy),
                            series(|s| s.gpu.map_or(0., |g| g.busy / 100.)),
                        ))
                        .child(stat(
                            "Graphics memory",
                            format!("{} of {}", bytes(g.mem_used), bytes(g.mem_total)),
                            series(|s| s.gpu.map_or(0., |g| g.mem_used as f32 / g.mem_total.max(1) as f32)),
                        )),
                )
            })
            .into_any_element()
    }

    fn refresh_shown(&mut self) {
        let q = self.search.to_lowercase();
        let mut v: Vec<Proc> = self
            .procs
            .iter()
            .filter(|p| p.name.to_lowercase().contains(&q) || p.pid.to_string() == q)
            .cloned()
            .collect();
        match self.sort {
            Sort::Name => v.sort_by_cached_key(|p| Reverse(p.name.to_lowercase())),
            Sort::Cpu => v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.mem.cmp(&a.mem))),
            Sort::Memory => v.sort_by_key(|p| Reverse(p.mem)),
            Sort::Disk => v.sort_by_key(|p| (Reverse(p.io), Reverse(p.mem))),
        }
        if !self.descending {
            v.reverse();
        }
        self.shown = v;
    }

    fn processes(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        self.refresh_shown();
        let typing = self.search_focus.is_focused(window);
        let chosen = self
            .selected
            .and_then(|key| self.procs.iter().find(|p| (p.pid, p.start) == key).cloned());
        let force = chosen.as_ref().is_some_and(|p| self.asked == Some((p.pid, p.start)));

        let head = |id: &'static str, sort: Sort| {
            let on = self.sort == sort;
            let arrow = match (on, self.descending) {
                (false, _) => "",
                (_, true) => " ↓",
                (_, false) => " ↑",
            };
            let cell = if sort == Sort::Name { div().flex_1() } else { div().w(px(100.)).flex().justify_end() };
            cell.id(id)
                .cursor_pointer()
                .text_color(rgb(if on { FG } else { MUTED }))
                .hover(|s| s.text_color(rgb(FG)))
                .when(self.confirm.is_none(), |d| d.tab_index(0).focus(|s| s.underline()))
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
            .p(px(24.))
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .id("search")
                            .track_focus(&self.search_focus)
                            .on_key_down(cx.listener(Self::on_search_key))
                            .flex_1()
                            .h(px(36.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded(px(10.))
                            .border_1()
                            .border_color(rgb(if typing { RING } else { BORDER }))
                            .cursor_text()
                            .text_size(px(14.))
                            .child(icon("search", 14., MUTED))
                            .child(if self.search.is_empty() && !typing {
                                div().text_color(rgb(MUTED)).child("Search apps")
                            } else {
                                div().child(format!("{}{}", self.search, if typing { "|" } else { "" }))
                            }),
                    )
                    .when(!self.search.is_empty(), |d| {
                        d.child(self.button("clear", "Clear", Kind::Ghost).on_click(cx.listener(
                            |t, _, _, cx| {
                                t.search.clear();
                                cx.notify();
                            },
                        )))
                    })
                    .child({
                        let b = self.button(
                            "end",
                            if force { "Force close" } else { "End process" },
                            if chosen.is_some() { Kind::Destructive } else { Kind::Outline },
                        );
                        match chosen {
                            Some(p) => b.on_click(cx.listener(move |t, _, window, cx| {
                                t.ask(Confirm::End(p.clone(), force), window, cx)
                            })),
                            None => b.opacity(0.5),
                        }
                    }),
            )
            .child(
                div()
                    .flex()
                    .px(px(12.))
                    .text_size(px(12.))
                    .child(head("Name", Sort::Name))
                    .child(head("Processor", Sort::Cpu))
                    .child(head("Memory", Sort::Memory))
                    .child(head("Disk", Sort::Disk)),
            )
            .child(
                uniform_list(
                    "procs",
                    self.shown.len(),
                    cx.processor(|t, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|i| Some((i, t.shown.get(i)?.clone())))
                            .map(|(i, p)| {
                                let key = (p.pid, p.start);
                                let cell = || div().w(px(100.)).flex_none().flex().justify_end();
                                div()
                                    .id(i)
                                    .w_full()
                                    .h(px(36.))
                                    .px(px(12.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(8.))
                                    .text_size(px(13.))
                                    .map(|d| {
                                        if t.selected == Some(key) {
                                            d.bg(rgb(ACCENT))
                                        } else {
                                            d.hover(|s| s.bg(rgb(CARD)))
                                        }
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .gap(px(8.))
                                            .child(div().truncate().child(p.name))
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .text_color(rgb(MUTED))
                                                    .child(p.pid.to_string()),
                                            ),
                                    )
                                    .child(cell().child(format!("{:.1}%", p.cpu)))
                                    .child(cell().child(bytes(p.mem)))
                                    .child(cell().child(if p.io == 0 {
                                        "0".to_string()
                                    } else {
                                        format!("{}/s", bytes(p.io))
                                    }))
                                    .on_click(cx.listener(move |t, _, _, cx| {
                                        t.selected = Some(key);
                                        cx.notify();
                                    }))
                            })
                            .collect()
                    }),
                )
                .flex_1(),
            )
            .into_any_element()
    }

    fn optimize(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(o) = self.opt.clone() else {
            return page().child(div().text_color(rgb(MUTED)).child("Loading")).into_any_element();
        };
        let mut out = page().when(self.busy, |d| d.opacity(0.7));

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
            out = out.child(section("Speed")).child(card().child(row(
                "Power mode",
                "Fastest uses more power and makes more heat.",
                seg,
            )));
        }

        let mut list = card();
        if o.startup.is_empty() {
            list = list.child(
                div().p(px(16.)).text_size(px(14.)).text_color(rgb(MUTED)).child("No apps found."),
            );
        }
        for (i, app) in o.startup.into_iter().enumerate() {
            let label = if app.enabled { "Turn off" } else { "Turn on" };
            list = list.child(
                row(
                    app.name.clone(),
                    if app.enabled { "Opens when you log in" } else { "Off" },
                    self.button(("startup", i), label, Kind::Outline).on_click(cx.listener(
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

        out.child(section("Disk space"))
            .child(
                card()
                    .child(row(
                        "Trash",
                        bytes(o.trash),
                        self.button("trash", "Empty", Kind::Outline).on_click(cx.listener(
                            |t, _, window, cx| t.ask(Confirm::Trash, window, cx),
                        )),
                    ))
                    .child(
                        row(
                            "Picture previews",
                            bytes(o.thumbnails),
                            self.button("thumbs", "Clear", Kind::Outline).on_click(cx.listener(
                                |t, _, window, cx| t.ask(Confirm::Thumbnails, window, cx),
                            )),
                        )
                        .border_t_1()
                        .border_color(rgb(BORDER)),
                    ),
            )
            .child(
                div()
                    .px(px(4.))
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child("Clearing space only speeds up your PC if the disk is almost full."),
            )
            .into_any_element()
    }

    fn dialog(&self, what: &Confirm, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, detail, yes) = match what {
            Confirm::End(p, false) => (
                format!("End {}?", p.name),
                "Unsaved work in it may be lost.",
                "End process",
            ),
            Confirm::End(p, true) => (
                format!("Force close {}?", p.name),
                "It gets no chance to save. Unsaved work will be lost.",
                "Force close",
            ),
            Confirm::Trash => (
                "Empty the trash?".into(),
                "This permanently deletes everything in it, including trash on connected drives.",
                "Empty trash",
            ),
            Confirm::Thumbnails => (
                "Clear picture previews?".into(),
                "Your pictures stay. Previews are made again when you open a folder.",
                "Clear previews",
            ),
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000099))
            .child(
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
                    ),
            )
    }
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: Kind, tab: bool) -> Stateful<Div> {
    let (bg, fg, hover) = match kind {
        Kind::Primary => (Some(FG), 0x000000, 0xdedede),
        Kind::Destructive => (Some(RED), 0xffffff, 0xc42424),
        Kind::Outline | Kind::Ghost => (None, FG, ACCENT),
    };
    let id = id.into();
    let name = id.clone();
    div()
        .id(id)
        .debug_selector(move || name.to_string())
        .h(px(36.))
        .px(px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .border_1()
        .border_color(if kind == Kind::Outline { rgb(BORDER) } else { rgba(0) })
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(fg))
        .cursor_pointer()
        .when_some(bg, |d, c| d.bg(rgb(c)))
        .hover(move |s| s.bg(rgb(hover)))
        // Blue-free palette: on white and red buttons only a contrasting edge shows focus.
        .when(tab, |d| d.tab_index(0).focus(move |s| s.border_color(rgb(if kind == Kind::Primary { 0x707070 } else { FG }))))
        .child(label.into())
}

fn page() -> Stateful<Div> {
    div().id("page").size_full().overflow_y_scroll().flex().flex_col().gap(px(16.)).p(px(24.))
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .rounded(px(12.))
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(CARD))
}

fn section(label: &'static str) -> impl IntoElement {
    div()
        .px(px(4.))
        .mt(px(4.))
        .mb(px(-8.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(MUTED))
        .child(label)
}

fn row(title: impl Into<SharedString>, detail: impl Into<SharedString>, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .p(px(16.))
        .child(
            div()
                .min_w_0()
                .child(div().truncate().text_size(px(14.)).child(title.into()))
                .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(detail.into())),
        )
        .child(control)
}

fn stat(label: &'static str, value: String, points: Vec<f32>) -> impl IntoElement {
    card()
        .flex_1()
        .overflow_hidden()
        .child(
            div()
                .flex()
                .justify_between()
                .p(px(16.))
                .text_size(px(14.))
                .child(div().text_color(rgb(MUTED)).child(label))
                .child(div().font_weight(FontWeight::MEDIUM).child(value)),
        )
        .child(
            canvas(
                |_, _, _| {},
                move |b: Bounds<Pixels>, _, window, _| {
                    if points.len() < 2 {
                        return;
                    }
                    let step = b.size.width / (WINDOW - 1) as f32;
                    let at = |i: usize| {
                        point(
                            b.right() - step * (points.len() - 1 - i) as f32,
                            b.bottom() - px(2.) - (b.size.height - px(4.)) * points[i].clamp(0., 1.),
                        )
                    };
                    let mut line = PathBuilder::stroke(px(1.5));
                    let mut area = PathBuilder::fill();
                    line.move_to(at(0));
                    area.move_to(point(at(0).x, b.bottom()));
                    area.line_to(at(0));
                    for i in 1..points.len() {
                        line.line_to(at(i));
                        area.line_to(at(i));
                    }
                    area.line_to(point(b.right(), b.bottom()));
                    area.close();
                    if let Ok(p) = area.build() {
                        window.paint_path(p, rgba(0xf7f7f714));
                    }
                    if let Ok(p) = line.build() {
                        window.paint_path(p, rgb(FG));
                    }
                },
            )
            .w_full()
            .h(px(88.)),
        )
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
        let body = match self.page {
            Page::Overview => self.overview(cx),
            Page::Processes => self.processes(window, cx),
            Page::Optimize => self.optimize(cx),
        };
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(|_: &Tab, window, _| window.focus_next())
            .on_action(|_: &TabPrev, window, _| window.focus_prev())
            .capture_any_mouse_down(|e, window, cx| {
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
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(FG))
            .font_family("Inter")
            .child(self.title_bar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.sidebar(cx))
                    .child(div().flex_1().min_w_0().h_full().child(body)),
            )
            .when_some(self.notice.clone(), |d, text| {
                d.child(
                    card()
                        .absolute()
                        .bottom(px(16.))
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
    Application::new().with_assets(Icons).run(|cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("tab", Tab, None),
            KeyBinding::new("shift-tab", TabPrev, None),
        ]);
        cx.on_window_closed(|cx| cx.quit()).detach();
        let bounds = Bounds::centered(None, size(px(1080.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(820.), px(560.))),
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
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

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

    // Never confirms the trash or changes settings: this runs on the developer's own PC.
    #[gpui::test]
    fn click_through(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.bind_keys([KeyBinding::new("tab", Tab, None), KeyBinding::new("shift-tab", TabPrev, None)])
        });
        let (app, cx) = cx.add_window_view(Rofiant::new);
        wait(cx, 6);

        click(cx, "why");
        assert!(app.read_with(cx, |t, _| t.diagnosis.is_some()));

        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        wait(cx, 1);
        click(cx, "Processes");
        let key = app.read_with(cx, |t, _| {
            let p = t.procs.iter().find(|p| p.pid.as_u32() == child.id()).expect("listed");
            (p.pid, p.start)
        });
        app.update_in(cx, |t, window, cx| {
            window.focus(&t.search_focus);
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_input(&key.0.to_string());
        app.read_with(cx, |t, _| assert_eq!(t.shown.len(), 1, "search {:?}", t.search));
        // The only row sits under the title bar, search box and column headings.
        let end = cx.debug_bounds("end").unwrap();
        cx.simulate_click(point(px(400.), end.bottom() + px(60.)), Modifiers::default());
        cx.run_until_parked();
        assert_eq!(app.read_with(cx, |t, _| t.selected), Some(key));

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

        click(cx, "Optimize");
        assert!(app.read_with(cx, |t, _| t.opt.is_some() && !t.busy));
        for button in ["trash", "thumbs"] {
            click(cx, button);
            assert!(app.read_with(cx, |t, _| t.confirm.is_some()));
            // Behind the dialog, the sidebar must not respond.
            click(cx, "Overview");
            assert!(app.read_with(cx, |t, _| t.page == Page::Optimize));
            click(cx, "cancel");
        }
        click(cx, "Overview");

        cx.simulate_keystrokes("tab");
        // GPUI clicks when Enter is released.
        cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse("enter").unwrap() });
        assert!(app.read_with(cx, |t, _| t.page != Page::Overview), "keyboard can change page");
    }
}

mod fonts;
mod gpui_tokio;
mod win_metrics;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, FontWeight, SharedString, TitlebarOptions, UniformListScrollHandle,
    Window, WindowBounds, WindowControlArea, WindowOptions, div, linear_color_stop,
    linear_gradient, prelude::*, px, rgb, rgba, size, uniform_list,
};
use gpui_platform::application;
use serde::Serialize;

use crate::fonts::FontCheckResult;
use crate::gpui_tokio::Tokio;
use crate::win_metrics::ProcessMemorySample;

// Maraha design tokens (ui/styles.css:11-29)
const VAULT: u32 = 0x141026;
const VAULT_DEEP: u32 = 0x0d0a18;
const DUSK: u32 = 0x3b2a4f;
const DUSK_RAISED: u32 = 0x2a1f3b;
const MIASMA: u32 = 0x9daf95;
const GILT: u32 = 0xe2b45c;
const GILT_BRIGHT: u32 = 0xf0cb7e;
const BONE: u32 = 0xece6da;
const ASH: u32 = 0xa49db0;
const EMBER: u32 = 0xe0685c;
const HAIRLINE: u32 = 0xece6da24; // rgba(236, 230, 218, 0.14)

const DEFAULT_SCREENSHOT_PATH: &str =
    r"C:\Users\markj\.gemini\antigravity\brain\b7dded48-f9c0-42a9-ba00-9bc07e815aea\gpui_maraha_spike.png";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveView {
    Play,
    Console,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogLevel {
    All,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
struct LogLine {
    index: usize,
    level: LogLevel,
    text: SharedString,
}

#[derive(Debug, Clone)]
struct BenchmarkConfig {
    report_path: PathBuf,
    screenshot_path: PathBuf,
}

#[derive(Debug, Serialize)]
struct SmokeBenchmarkReport {
    gpui_version: &'static str,
    renderer: &'static str,
    time_to_first_frame_ms: f64,
    console_total_lines: usize,
    console_filtered_lines: usize,
    fonts: Vec<FontCheckResult>,
    memory: Option<ProcessMemorySample>,
    screenshot_path: String,
    screenshot_dimensions: Option<(u32, u32)>,
}

struct LauncherSpikeApp {
    started_at: Instant,
    first_frame_ms: Option<f64>,
    active_view: ActiveView,
    log_filter: LogLevel,
    autoscroll: bool,
    all_logs: Arc<Vec<LogLine>>,
    filtered_indices: Vec<usize>,
    console_scroll_handle: UniformListScrollHandle,
    fonts: Vec<FontCheckResult>,
    benchmark: Option<BenchmarkConfig>,
    benchmark_started: bool,
}

impl LauncherSpikeApp {
    fn new(
        started_at: Instant,
        fonts: Vec<FontCheckResult>,
        benchmark: Option<BenchmarkConfig>,
        initial_view: ActiveView,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut app = Self {
            started_at,
            first_frame_ms: None,
            active_view: initial_view,
            log_filter: LogLevel::All,
            autoscroll: true,
            all_logs: Arc::new(Vec::new()),
            filtered_indices: Vec::new(),
            console_scroll_handle: UniformListScrollHandle::new(),
            fonts,
            benchmark,
            benchmark_started: false,
        };

        // Stream 10,000 synthetic Minecraft 26.2 log lines via the gpui_tokio bridge.
        app.start_log_stream(cx);
        app
    }

    fn start_log_stream(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let generated = Tokio::spawn(cx, async move {
                let mut lines = Vec::with_capacity(10_000);
                for i in 0..10_000usize {
                    let (level, tag, msg) = match i % 29 {
                        0 => (
                            LogLevel::Error,
                            "Render thread/ERROR",
                            "Shader uniform fallback applied for maraha:mist_pass",
                        ),
                        5 | 17 => (
                            LogLevel::Warn,
                            "Worker-Main-4/WARN",
                            "Chunk mesh rebuild exceeded 4.2ms budget near (-128, 192)",
                        ),
                        _ => (
                            LogLevel::Info,
                            "Server thread/INFO",
                            "Loaded Lampas 2 pack asset batch & verified Fabric 0.20.1 registry",
                        ),
                    };
                    let sec = (i / 100) % 60;
                    let min = (i / 6000) % 60;
                    let text = format!(
                        "[12:{min:02}:{sec:02}] [{tag}]: #{i:05} {msg}"
                    );
                    lines.push(LogLine {
                        index: i,
                        level,
                        text: text.into(),
                    });
                }
                lines
            })
            .await;

            if let Ok(lines) = generated {
                let _ = this.update(cx, |this, cx| {
                    this.all_logs = Arc::new(lines);
                    this.rebuild_filter();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn rebuild_filter(&mut self) {
        self.filtered_indices = self
            .all_logs
            .iter()
            .filter(|l| self.log_filter == LogLevel::All || l.level == self.log_filter)
            .map(|l| l.index)
            .collect();

        if self.autoscroll && !self.filtered_indices.is_empty() {
            let last = self.filtered_indices.len().saturating_sub(1);
            self.console_scroll_handle
                .scroll_to_item(last, gpui::ScrollStrategy::Bottom);
        }
    }

    fn maybe_run_benchmark(&mut self, cx: &mut Context<Self>) {
        if self.benchmark_started {
            return;
        }
        let Some(cfg) = self.benchmark.clone() else {
            return;
        };
        if self.all_logs.len() < 10_000 {
            return;
        }
        self.benchmark_started = true;

        cx.spawn(async move |this, cx| {
            // Switch to Console view so both Play (first frame) and 10k-line Console are exercised.
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;

            let _ = this.update(cx, |this, cx| {
                this.active_view = ActiveView::Console;
                this.rebuild_filter();
                cx.notify();
            });

            // Wait for D3D11 presentation of the 10k-line console view.
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;

            let screenshot_dims = win_metrics::capture_process_window_png(&cfg.screenshot_path).ok();
            let memory = win_metrics::sample_process_memory().ok();

            let _ = this.update(cx, |this, cx| {
                let report = SmokeBenchmarkReport {
                    gpui_version: "0.3.0",
                    renderer: if cfg!(windows) { "D3D11" } else { "wgpu" },
                    time_to_first_frame_ms: this.first_frame_ms.unwrap_or(0.0),
                    console_total_lines: this.all_logs.len(),
                    console_filtered_lines: this.filtered_indices.len(),
                    fonts: this.fonts.clone(),
                    memory,
                    screenshot_path: cfg.screenshot_path.display().to_string(),
                    screenshot_dimensions: screenshot_dims,
                };
                if let Some(parent) = cfg.report_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Ok(json) = serde_json::to_string_pretty(&report) {
                    let _ = std::fs::write(&cfg.report_path, json);
                }
                cx.quit();
            });
        })
        .detach();
    }

    fn render_titlebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(38.0))
            .w_full()
            .bg(rgb(VAULT_DEEP))
            .border_b_1()
            .border_color(rgba(HAIRLINE))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        div()
                            .font_family("IM FELL English")
                            .text_size(px(15.0))
                            .text_color(rgb(BONE))
                            .child("Lampas Launcher"),
                    )
                    .child(
                        div()
                            .font_family("Geist Mono")
                            .text_size(px(11.0))
                            .text_color(rgb(ASH))
                            .child("GPUI 0.3.0 SPIKE"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .h_full()
                    .child(
                        div()
                            .id("win-min")
                            .w(px(42.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(ASH))
                            .hover(|s| s.bg(rgb(DUSK_RAISED)).text_color(rgb(BONE)))
                            .cursor_pointer()
                            .window_control_area(WindowControlArea::Min)
                            .on_click(cx.listener(|_, _, window, _| {
                                window.minimize_window();
                            }))
                            .child("—"),
                    )
                    .child(
                        div()
                            .id("win-max")
                            .w(px(42.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(ASH))
                            .hover(|s| s.bg(rgb(DUSK_RAISED)).text_color(rgb(BONE)))
                            .cursor_pointer()
                            .window_control_area(WindowControlArea::Max)
                            .on_click(cx.listener(|_, _, window, _| {
                                window.zoom_window();
                            }))
                            .child("□"),
                    )
                    .child(
                        div()
                            .id("win-close")
                            .w(px(42.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(ASH))
                            .hover(|s| s.bg(rgb(EMBER)).text_color(rgb(VAULT_DEEP)))
                            .cursor_pointer()
                            .window_control_area(WindowControlArea::Close)
                            .on_click(cx.listener(|_, _, window, _| {
                                window.remove_window();
                            }))
                            .child("×"),
                    ),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_play = self.active_view == ActiveView::Play;
        let is_console = self.active_view == ActiveView::Console;

        div()
            .w(px(230.0))
            .h_full()
            .bg(rgb(VAULT_DEEP))
            .border_r_1()
            .border_color(rgba(HAIRLINE))
            .p_4()
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .font_family("Geist Mono")
                            .text_size(px(11.0))
                            .text_color(rgb(ASH))
                            .mb_2()
                            .child("MARAHA · SKY CITY"),
                    )
                    .child(
                        div()
                            .id("nav-play")
                            .px_3()
                            .py_2()
                            .border_1()
                            .border_color(if is_play { rgb(GILT) } else { rgba(HAIRLINE) })
                            .bg(if is_play {
                                rgb(DUSK_RAISED)
                            } else {
                                rgb(VAULT_DEEP)
                            })
                            .text_color(if is_play { rgb(BONE) } else { rgb(ASH) })
                            .font_family("Alegreya Sans")
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(15.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_view = ActiveView::Play;
                                cx.notify();
                            }))
                            .child("Play"),
                    )
                    .child(
                        div()
                            .id("nav-console")
                            .px_3()
                            .py_2()
                            .border_1()
                            .border_color(if is_console {
                                rgb(GILT)
                            } else {
                                rgba(HAIRLINE)
                            })
                            .bg(if is_console {
                                rgb(DUSK_RAISED)
                            } else {
                                rgb(VAULT_DEEP)
                            })
                            .text_color(if is_console { rgb(BONE) } else { rgb(ASH) })
                            .font_family("Alegreya Sans")
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(15.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_view = ActiveView::Console;
                                cx.notify();
                            }))
                            .child(format!("Console ({})", self.all_logs.len())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .bg(rgb(VAULT))
                            .border_1()
                            .border_color(rgba(HAIRLINE))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(8.0)).rounded_full().bg(rgb(MIASMA)))
                            .child(
                                div()
                                    .font_family("Geist Mono")
                                    .text_size(px(12.0))
                                    .text_color(rgb(BONE))
                                    .child("play.lampas.town"),
                            ),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .bg(rgb(DUSK_RAISED))
                            .border_1()
                            .border_color(rgba(HAIRLINE))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .font_family("Alegreya Sans")
                                    .font_weight(FontWeight::BOLD)
                                    .text_size(px(14.0))
                                    .text_color(rgb(BONE))
                                    .child("Mark"),
                            )
                            .child(
                                div()
                                    .font_family("Geist Mono")
                                    .text_size(px(11.0))
                                    .text_color(rgb(MIASMA))
                                    .child("Authenticated · Portal"),
                            ),
                    ),
            )
    }

    fn render_play_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .justify_between()
            .bg(linear_gradient(
                180.0,
                linear_color_stop(rgb(DUSK), 0.0),
                linear_color_stop(rgb(VAULT), 0.55),
            ))
            .p_8()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .font_family("Geist Mono")
                            .text_size(px(12.0))
                            .text_color(rgb(MIASMA))
                            .child("ELANDRIA · 500 YEARS BEFORE LAMPAS 1"),
                    )
                    .child(
                        div()
                            .font_family("IM FELL English")
                            .text_size(px(72.0))
                            .line_height(px(74.0))
                            .text_color(rgb(BONE))
                            .child("LAMPAS"),
                    )
                    .child(
                        div()
                            .font_family("IM FELL English")
                            .italic()
                            .text_size(px(22.0))
                            .text_color(rgb(ASH))
                            .child("The Last Resort 2"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .p_4()
                            .bg(rgb(DUSK_RAISED))
                            .border_1()
                            .border_color(rgba(HAIRLINE))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .font_family("Geist Mono")
                                    .text_size(px(12.0))
                                    .text_color(rgb(BONE))
                                    .child("Syncing pack 2.6.92 · 142 / 220 mods")
                                    .child("64%"),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(6.0))
                                    .bg(rgb(VAULT_DEEP))
                                    .border_1()
                                    .border_color(rgba(HAIRLINE))
                                    .child(div().w(px(360.0)).h_full().bg(rgb(MIASMA))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .id("play-cta")
                                    .px_8()
                                    .py_3()
                                    .bg(rgb(GILT))
                                    .hover(|s| s.bg(rgb(GILT_BRIGHT)))
                                    .text_color(rgb(VAULT_DEEP))
                                    .font_family("Alegreya Sans")
                                    .font_weight(FontWeight::BOLD)
                                    .text_size(px(16.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_view = ActiveView::Console;
                                        cx.notify();
                                    }))
                                    .child("PLAY"),
                            )
                            .child(
                                div()
                                    .font_family("Geist Mono")
                                    .text_size(px(12.0))
                                    .text_color(rgb(ASH))
                                    .child("Minecraft 26.2 · Fabric 0.20.1 · Java 25"),
                            ),
                    ),
            )
    }

    fn render_console_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filter_btn = |id: &'static str, label: &'static str, level: LogLevel| {
            let active = self.log_filter == level;
            div()
                .id(id)
                .px_3()
                .py_1()
                .border_1()
                .border_color(if active { rgb(GILT) } else { rgba(HAIRLINE) })
                .bg(if active {
                    rgb(DUSK_RAISED)
                } else {
                    rgb(VAULT_DEEP)
                })
                .text_color(if active { rgb(BONE) } else { rgb(ASH) })
                .font_family("Geist Mono")
                .text_size(px(11.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.log_filter = level;
                    this.rebuild_filter();
                    cx.notify();
                }))
                .child(label)
        };

        let visible_count = self.filtered_indices.len();

        div()
            .flex_1()
            .h_full()
            .bg(rgb(VAULT))
            .p_5()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_family("IM FELL English")
                                    .text_size(px(24.0))
                                    .text_color(rgb(BONE))
                                    .child("Game Console"),
                            )
                            .child(
                                div()
                                    .font_family("Geist Mono")
                                    .text_size(px(11.0))
                                    .text_color(rgb(MIASMA))
                                    .child(format!(
                                        "{visible_count} / {} lines · uniform_list",
                                        self.all_logs.len()
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(filter_btn("flt-all", "ALL", LogLevel::All))
                            .child(filter_btn("flt-info", "INFO", LogLevel::Info))
                            .child(filter_btn("flt-warn", "WARN", LogLevel::Warn))
                            .child(filter_btn("flt-err", "ERROR", LogLevel::Error))
                            .child(
                                div()
                                    .id("toggle-autoscroll")
                                    .px_3()
                                    .py_1()
                                    .border_1()
                                    .border_color(if self.autoscroll {
                                        rgb(MIASMA)
                                    } else {
                                        rgba(HAIRLINE)
                                    })
                                    .bg(rgb(VAULT_DEEP))
                                    .text_color(if self.autoscroll {
                                        rgb(MIASMA)
                                    } else {
                                        rgb(ASH)
                                    })
                                    .font_family("Geist Mono")
                                    .text_size(px(11.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.autoscroll = !this.autoscroll;
                                        this.rebuild_filter();
                                        cx.notify();
                                    }))
                                    .child(if self.autoscroll {
                                        "AUTOSCROLL: ON"
                                    } else {
                                        "AUTOSCROLL: OFF"
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .bg(rgb(VAULT_DEEP))
                    .border_1()
                    .border_color(rgba(HAIRLINE))
                    .p_2()
                    .child(
                        uniform_list(
                            "console-lines",
                            visible_count,
                            cx.processor(|this, range: std::ops::Range<usize>, _window, _cx| {
                                range
                                    .map(|row_idx| {
                                        let log_idx = this.filtered_indices[row_idx];
                                        let entry = &this.all_logs[log_idx];
                                        let color = match entry.level {
                                            LogLevel::Error => EMBER,
                                            LogLevel::Warn => GILT,
                                            _ => BONE,
                                        };
                                        div()
                                            .id(row_idx)
                                            .h(px(20.0))
                                            .px_2()
                                            .flex()
                                            .items_center()
                                            .font_family("IosevkaTerm NF")
                                            .text_size(px(12.0))
                                            .text_color(rgb(color))
                                            .child(entry.text.clone())
                                    })
                                    .collect()
                            }),
                        )
                        .track_scroll(&self.console_scroll_handle)
                        .size_full(),
                    ),
            )
    }
}

impl Render for LauncherSpikeApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.first_frame_ms.is_none() {
            self.first_frame_ms = Some(self.started_at.elapsed().as_secs_f64() * 1000.0);
        }
        self.maybe_run_benchmark(cx);

        div()
            .size_full()
            .bg(rgb(VAULT))
            .text_color(rgb(BONE))
            .flex()
            .flex_col()
            .child(self.render_titlebar(cx))
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(self.render_sidebar(cx))
                    .child(match self.active_view {
                        ActiveView::Play => self.render_play_view(cx).into_any_element(),
                        ActiveView::Console => self.render_console_view(cx).into_any_element(),
                    }),
            )
    }
}

fn parse_cli_args() -> (Option<BenchmarkConfig>, ActiveView) {
    let mut args = std::env::args().skip(1);
    let mut report_path: Option<PathBuf> = None;
    let mut screenshot_path = PathBuf::from(DEFAULT_SCREENSHOT_PATH);
    let mut initial_view = ActiveView::Play;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--smoke-benchmark" => {
                if let Some(p) = args.next() {
                    report_path = Some(PathBuf::from(p));
                }
            }
            "--screenshot" => {
                if let Some(p) = args.next() {
                    screenshot_path = PathBuf::from(p);
                }
            }
            "--view" => {
                if let Some(v) = args.next() {
                    initial_view = if v == "console" {
                        ActiveView::Console
                    } else {
                        ActiveView::Play
                    };
                }
            }
            _ => {}
        }
    }

    let benchmark = report_path.map(|report_path| BenchmarkConfig {
        report_path,
        screenshot_path,
    });
    (benchmark, initial_view)
}

fn main() {
    let started_at = Instant::now();
    let (benchmark, initial_view) = parse_cli_args();

    application().run(move |cx: &mut App| {
        gpui_tokio::init(cx);
        let fonts = fonts::load_and_verify_maraha_fonts(cx).expect("Failed to load Maraha fonts");

        let bounds = Bounds::centered(None, size(px(1080.0), px(680.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Lampas Launcher".into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                ..Default::default()
            },
            move |_, cx| {
                cx.new(|cx| {
                    LauncherSpikeApp::new(started_at, fonts, benchmark, initial_view, cx)
                })
            },
        )
        .detach_and_log_err(cx);
    });
}

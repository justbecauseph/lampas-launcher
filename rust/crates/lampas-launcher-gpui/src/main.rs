#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_state;
mod assets;
mod backend_bridge;
mod fonts;
mod gpui_tokio;
mod theme;
mod utils;
mod views;
mod widgets;
mod win_metrics;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, AppContext, Bounds, Context, TitlebarOptions, Window, WindowBounds, WindowControlArea,
    WindowOptions, div, prelude::*, px, rgb, rgba, size,
};
use gpui_platform::application;
use lampas_launcher_core::types::{LAUNCHER_VERSION, SelectedChannel, SyncStatus};

use crate::app_state::{ActiveView, BenchmarkConfig, LauncherApp};
use crate::assets::apply_windows_window_icon;
use crate::backend_bridge::{LauncherBackend, LiveBackend, MockBackend};
use crate::theme::{
    ASH, BONE, DUSK_RAISED, FONT_DISPLAY, FONT_MONO, GILT, HAIRLINE, MIASMA, VAULT, VAULT_DEEP,
};
use crate::views::{
    console_view::render_console_view,
    modals::render_modal_overlay,
    mods_view::render_mods_view,
    play_view::render_play_view,
    resource_packs_view::render_resource_packs_view,
    settings_view::render_settings_view,
    sidebar::render_sidebar,
    toasts::render_toasts,
};
use crate::widgets::text_input::bind_text_input_keys;

const DEFAULT_SCREENSHOT_DIR: &str =
    r"C:\Users\markj\.gemini\antigravity\brain\b7dded48-f9c0-42a9-ba00-9bc07e815aea";

fn render_titlebar(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let channel_badge = match app.settings.selected_channel {
        SelectedChannel::Stable => None,
        SelectedChannel::Beta => Some("Beta"),
        SelectedChannel::Dev => Some("Dev"),
    };
    let updates_off = app.settings.no_sync == Some(true);
    let is_syncing = matches!(
        app.sync_progress.status,
        SyncStatus::Checking
            | SyncStatus::Downloading
            | SyncStatus::Verifying
            | SyncStatus::Staging
            | SyncStatus::Repairing
    );
    let game_badge = if app.game_running {
        Some("Playing")
    } else if is_syncing {
        Some("Updating")
    } else {
        None
    };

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
                        .mr(px(6.0))
                        .font_family(FONT_DISPLAY)
                        .text_size(px(16.0))
                        .text_color(rgb(BONE))
                        .child("Lampas Launcher"),
                )
                .child(
                    div()
                        .px_2()
                        .py_0p5()
                        .border_1()
                        .border_color(rgba(HAIRLINE))
                        .font_family(FONT_MONO)
                        .text_size(px(10.0))
                        .text_color(rgb(ASH))
                        .child(format!("v{LAUNCHER_VERSION}")),
                )
                .when_some(channel_badge, |row, ch| {
                    row.child(
                        div()
                            .px_2()
                            .py_0p5()
                            .border_1()
                            .border_color(rgb(GILT))
                            .font_family(FONT_MONO)
                            .text_size(px(10.0))
                            .text_color(rgb(GILT))
                            .child(ch),
                    )
                })
                .when(updates_off, |row| {
                    row.child(
                        div()
                            .px_2()
                            .py_0p5()
                            .border_1()
                            .border_color(rgb(MIASMA))
                            .font_family(FONT_MONO)
                            .text_size(px(10.0))
                            .text_color(rgb(MIASMA))
                            .child("Updates off"),
                    )
                })
                .when_some(game_badge, |row, st| {
                    row.child(
                        div()
                            .px_2()
                            .py_0p5()
                            .border_1()
                            .border_color(rgb(MIASMA))
                            .font_family(FONT_MONO)
                            .text_size(px(10.0))
                            .text_color(rgb(MIASMA))
                            .child(st),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .h_full()
                .child(
                    div()
                        .id("win-min")
                        .w(px(40.0))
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
                        .child("─"),
                )
                .child(
                    div()
                        .id("win-max")
                        .w(px(40.0))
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
                        .w(px(40.0))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(ASH))
                        .hover(|s| s.bg(rgb(MIASMA)).text_color(rgb(VAULT_DEEP)))
                        .cursor_pointer()
                        .window_control_area(WindowControlArea::Close)
                        .on_click(cx.listener(|_, _, window, _| {
                            window.remove_window();
                        }))
                        .child("✕"),
                ),
        )
}

impl Render for LauncherApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.first_frame_ms.is_none() {
            self.first_frame_ms = Some(self.started_at.elapsed().as_secs_f64() * 1000.0);
        }
        self.maybe_run_benchmark(cx);

        div()
            .relative()
            .size_full()
            .bg(rgb(VAULT))
            .text_color(rgb(BONE))
            .flex()
            .flex_col()
            .child(render_titlebar(self, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(render_sidebar(self, cx))
                    .child(match self.active_view {
                        ActiveView::Play => render_play_view(self, cx).into_any_element(),
                        ActiveView::Mods => render_mods_view(self, cx).into_any_element(),
                        ActiveView::ResourcePacks => {
                            render_resource_packs_view(self, cx).into_any_element()
                        }
                        ActiveView::Console => render_console_view(self, cx).into_any_element(),
                        ActiveView::Settings => render_settings_view(self, cx).into_any_element(),
                    }),
            )
            .when_some(self.active_modal.as_ref(), |root, modal| {
                root.child(render_modal_overlay(self, modal, cx))
            })
            .when(!self.toasts.is_empty(), |root| {
                root.child(render_toasts(self, cx))
            })
    }
}

fn parse_cli_args() -> (Option<BenchmarkConfig>, ActiveView, bool) {
    let mut args = std::env::args().skip(1);
    let mut report_path: Option<PathBuf> = None;
    let mut screenshot_dir = PathBuf::from(DEFAULT_SCREENSHOT_DIR);
    let mut initial_view = ActiveView::Play;
    let mut use_mock = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--smoke-benchmark" => {
                use_mock = true;
                if let Some(p) = args.next() {
                    report_path = Some(PathBuf::from(p));
                }
            }
            "--mock" => {
                use_mock = true;
            }
            "--screenshot-dir" => {
                if let Some(p) = args.next() {
                    screenshot_dir = PathBuf::from(p);
                }
            }
            "--view" => {
                if let Some(v) = args.next() {
                    initial_view = match v.as_str() {
                        "mods" => ActiveView::Mods,
                        "packs" | "resource-packs" => ActiveView::ResourcePacks,
                        "console" | "logs" => ActiveView::Console,
                        "settings" => ActiveView::Settings,
                        _ => ActiveView::Play,
                    };
                }
            }
            _ => {}
        }
    }

    let benchmark = report_path.map(|report_path| BenchmarkConfig {
        report_path,
        screenshot_dir,
    });
    (benchmark, initial_view, use_mock)
}

fn main() {
    let started_at = Instant::now();
    let (benchmark, initial_view, use_mock) = parse_cli_args();

    let live_backend: Option<Arc<dyn LauncherBackend>> = if use_mock {
        None
    } else {
        let rt = tokio::runtime::Runtime::new().expect("Failed to create bootstrap Tokio runtime");
        Some(Arc::new(
            rt.block_on(LiveBackend::initialize())
                .expect("Failed to initialize Lampas Launcher backend"),
        ))
    };

    application().run(move |cx: &mut App| {
        gpui_tokio::init(cx);
        bind_text_input_keys(cx);
        let fonts = fonts::load_and_verify_maraha_fonts(cx).expect("Failed to load Maraha fonts");
        let backend: Arc<dyn LauncherBackend> = live_backend
            .clone()
            .unwrap_or_else(|| Arc::new(MockBackend::new()));

        let (win_w, win_h, min_size) = if let Some(display) = cx.primary_display() {
            let db = display.bounds();
            let max_w = (f32::from(db.size.width) - 40.0).max(400.0);
            let max_h = (f32::from(db.size.height) - 40.0).max(300.0);
            let w = 1180.0_f32.min(max_w);
            let h = 800.0_f32.min(max_h);
            let min = if max_w >= 1100.0 && max_h >= 600.0 {
                Some(size(px(1100.0), px(600.0)))
            } else {
                None
            };
            (w, h, min)
        } else {
            (1180.0, 800.0, Some(size(px(1100.0), px(600.0))))
        };
        let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: min_size,
                titlebar: Some(TitlebarOptions {
                    title: Some("Lampas Launcher".into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                ..Default::default()
            },
            move |window, cx| {
                apply_windows_window_icon(window);
                cx.new(|cx| {
                    LauncherApp::new(started_at, backend, fonts, benchmark, initial_view, cx)
                })
            },
        )
        .detach_and_log_err(cx);
    });
}

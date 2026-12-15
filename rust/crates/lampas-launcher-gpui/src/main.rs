mod app_state;
mod backend_bridge;
mod fonts;
mod gpui_tokio;
mod theme;
mod views;
mod widgets;
mod win_metrics;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, Bounds, Context, TitlebarOptions, Window, WindowBounds, WindowControlArea, WindowOptions,
    div, prelude::*, px, rgb, rgba, size,
};
use gpui_platform::application;

use crate::app_state::{ActiveView, BenchmarkConfig, LauncherApp};
use crate::backend_bridge::{LauncherBackend, LiveBackend, MockBackend};
use crate::theme::{ASH, BONE, DUSK_RAISED, EMBER, FONT_DISPLAY, FONT_MONO, HAIRLINE, VAULT, VAULT_DEEP};
use crate::views::{
    console_view::render_console_view,
    modals::render_modal_overlay,
    mods_view::render_mods_view,
    play_view::render_play_view,
    resource_packs_view::render_resource_packs_view,
    settings_view::render_settings_view,
    sidebar::render_sidebar,
};
use crate::widgets::text_input::bind_text_input_keys;

const DEFAULT_SCREENSHOT_DIR: &str =
    r"C:\Users\markj\.gemini\antigravity\brain\b7dded48-f9c0-42a9-ba00-9bc07e815aea";

fn render_titlebar(cx: &mut Context<LauncherApp>) -> impl IntoElement {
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
                        .font_family(FONT_DISPLAY)
                        .text_size(px(15.0))
                        .text_color(rgb(BONE))
                        .child("Lampas Launcher"),
                )
                .child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(px(11.0))
                        .text_color(rgb(ASH))
                        .child("GPUI 0.3.0"),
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
            .child(render_titlebar(cx))
            .child(
                div()
                    .flex_1()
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
    }
}

fn parse_cli_args() -> (Option<BenchmarkConfig>, ActiveView) {
    let mut args = std::env::args().skip(1);
    let mut report_path: Option<PathBuf> = None;
    let mut screenshot_dir = PathBuf::from(DEFAULT_SCREENSHOT_DIR);
    let mut initial_view = ActiveView::Play;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--smoke-benchmark" => {
                if let Some(p) = args.next() {
                    report_path = Some(PathBuf::from(p));
                }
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
                        "console" => ActiveView::Console,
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
    (benchmark, initial_view)
}

fn main() {
    let started_at = Instant::now();
    let (benchmark, initial_view) = parse_cli_args();

    application().run(move |cx: &mut App| {
        gpui_tokio::init(cx);
        bind_text_input_keys(cx);
        let fonts = fonts::load_and_verify_maraha_fonts(cx).expect("Failed to load Maraha fonts");
        let backend: Arc<dyn LauncherBackend> = if benchmark.is_some() {
            Arc::new(MockBackend::new())
        } else {
            let live = gpui_tokio::Tokio::spawn(cx, async move { LiveBackend::initialize().await });
            let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
            drop(live);
            Arc::new(
                rt.block_on(LiveBackend::initialize())
                    .expect("Failed to initialize Lampas Launcher backend"),
            )
        };

        let bounds = Bounds::centered(None, size(px(1140.0), px(720.0)), cx);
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
                    LauncherApp::new(started_at, backend, fonts, benchmark, initial_view, cx)
                })
            },
        )
        .detach_and_log_err(cx);
    });
}

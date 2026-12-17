#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod action_guard;
mod app_state;
mod assets;
mod backend_bridge;
mod fonts;
mod gpui_tokio;
mod single_instance;
mod theme;
mod tray;
mod utils;
mod views;
mod widgets;
mod win_metrics;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    App, AppContext, Bounds, Context, FontWeight, Global, QuitMode, TitlebarOptions, Window,
    WindowBounds, WindowControlArea, WindowHandle, WindowOptions, WindowVisibility, div,
    prelude::*, px, rgb, rgba, size,
};
use gpui_platform::application;
use lampas_launcher_core::types::{LAUNCHER_VERSION, SelectedChannel, SyncStatus};

use crate::action_guard::is_active_sync_status;
use crate::app_state::{ActiveView, BenchmarkConfig, LauncherApp};
use crate::assets::{
    apply_windows_window_icon, hwnd_from_window, is_window_iconic, show_or_hide_hwnd,
};
use crate::backend_bridge::{LauncherBackend, LiveBackend, MockBackend};
use crate::fonts::FontCheckResult;
use crate::gpui_tokio::Tokio;
use crate::theme::{
    ASH, BONE, DUSK_RAISED, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, HAIRLINE, MIASMA,
    MIASMA_DEEP, VAULT, VAULT_DEEP,
};
use crate::tray::{TrayEvent, TrayHost};
use crate::views::{
    console_view::render_console_view, modals::render_modal_overlay, mods_view::render_mods_view,
    play_view::render_play_view, resource_packs_view::render_resource_packs_view,
    settings_view::render_settings_view, sidebar::render_sidebar, toasts::render_toasts,
};
use crate::widgets::text_input::bind_text_input_keys;

fn default_screenshot_dir() -> PathBuf {
    std::env::temp_dir().join("lampas-launcher-screenshots")
}

struct WindowLifecycleController {
    tray: Rc<TrayHost>,
    backend: Arc<dyn LauncherBackend>,
    fonts: Vec<FontCheckResult>,
    started_at: Instant,
    active_window: Option<WindowHandle<LauncherApp>>,
    hidden_hwnd: Option<isize>,
    in_tray: bool,
    restoring_window: bool,
    window_visible: Arc<AtomicBool>,
    acted_on_game_start_ms: Option<u64>,
    last_seen_exit_seq: u64,
    pending_crash_exit_code: Option<i32>,
}

struct LifecycleGlobal(Rc<RefCell<WindowLifecycleController>>);
impl Global for LifecycleGlobal {}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn move_window_to_tray(window: &mut Window, is_busy: bool, game_running: bool, cx: &mut App) {
    let ctrl_rc = cx.global::<LifecycleGlobal>().0.clone();
    {
        let mut ctrl = ctrl_rc.borrow_mut();
        ctrl.tray.show(game_running);
        ctrl.in_tray = true;
        ctrl.window_visible.store(false, Ordering::Release);
        if is_busy {
            if let Some(hwnd) = hwnd_from_window(window) {
                ctrl.hidden_hwnd = Some(hwnd);
                show_or_hide_hwnd(hwnd, false);
            }
            return;
        }
        ctrl.active_window = None;
        ctrl.hidden_hwnd = None;
    }
    window.remove_window();
}

fn restore_from_tray(cx: &mut App) {
    let ctrl_rc = cx.global::<LifecycleGlobal>().0.clone();
    let (
        hidden_hwnd,
        existing_win,
        crash_code,
        last_seen_exit_seq,
        backend,
        fonts,
        started_at,
        window_visible,
    ) = {
        let mut ctrl = ctrl_rc.borrow_mut();
        if ctrl.restoring_window {
            return;
        }
        ctrl.tray.hide();
        ctrl.in_tray = false;
        let existing = ctrl.active_window;
        if existing.is_none() {
            ctrl.restoring_window = true;
        }
        ctrl.window_visible.store(true, Ordering::Release);
        (
            ctrl.hidden_hwnd.take(),
            existing,
            ctrl.pending_crash_exit_code.take(),
            ctrl.last_seen_exit_seq,
            Arc::clone(&ctrl.backend),
            ctrl.fonts.clone(),
            ctrl.started_at,
            Arc::clone(&ctrl.window_visible),
        )
    };

    if let Some(win) = existing_win {
        if let Some(hwnd) = hidden_hwnd.or_else(|| {
            win.update(cx, |_, window, _| hwnd_from_window(window))
                .ok()
                .flatten()
        }) {
            show_or_hide_hwnd(hwnd, true);
        }
        if let Some(code) = crash_code
            && code != 0
        {
            let _ = win.update(cx, |app, _, cx| {
                app.last_seen_exit_seq = app.last_seen_exit_seq.max(last_seen_exit_seq);
                app.launch_error =
                    Some(format!("Minecraft exited unexpectedly (exit code {code})."));
                app.launch_error_can_repair = true;
                cx.notify();
            });
        }
        return;
    }

    let task = open_launcher_window(
        cx,
        started_at,
        backend,
        fonts,
        None,
        ActiveView::Play,
        crash_code,
        last_seen_exit_seq,
        window_visible,
    );
    cx.spawn(async move |cx| {
        let res = task.await;
        cx.update(|cx| {
            let mut ctrl = ctrl_rc.borrow_mut();
            ctrl.restoring_window = false;
            if let Ok(win) = res {
                ctrl.active_window = Some(win);
                drop(ctrl);
                let _ = win.update(cx, |_, window, _| {
                    if let Some(hwnd) = hwnd_from_window(window) {
                        show_or_hide_hwnd(hwnd, true);
                    }
                });
            }
        });
    })
    .detach();
}

#[allow(clippy::too_many_arguments)]
fn open_launcher_window(
    cx: &mut App,
    started_at: Instant,
    backend: Arc<dyn LauncherBackend>,
    fonts: Vec<FontCheckResult>,
    benchmark: Option<BenchmarkConfig>,
    initial_view: ActiveView,
    pending_crash_exit_code: Option<i32>,
    pending_crash_exit_seq: u64,
    window_visible: Arc<AtomicBool>,
) -> gpui::Task<anyhow::Result<WindowHandle<LauncherApp>>> {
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
                let mut app = LauncherApp::new(
                    started_at,
                    backend,
                    fonts,
                    benchmark,
                    initial_view,
                    window_visible,
                    cx,
                );
                if let Some(code) = pending_crash_exit_code
                    && code != 0
                {
                    app.last_seen_exit_seq = app.last_seen_exit_seq.max(pending_crash_exit_seq);
                    app.launch_error =
                        Some(format!("Minecraft exited unexpectedly (exit code {code})."));
                    app.launch_error_can_repair = true;
                }
                let weak_app = cx.entity().downgrade();
                let vis_sub = window.observe_window_visibility(move |vis, window, cx| {
                    if vis != WindowVisibility::Hidden {
                        return;
                    }
                    let Some(hwnd) = hwnd_from_window(window) else {
                        return;
                    };
                    if !is_window_iconic(hwnd) {
                        return;
                    }
                    let Some(entity) = weak_app.upgrade() else {
                        return;
                    };
                    let (min_to_tray, is_busy, game_running) = entity.read_with(cx, |a, _| {
                        (
                            a.settings.minimize_to_tray,
                            a.is_operation_busy,
                            a.game_running,
                        )
                    });
                    if min_to_tray {
                        move_window_to_tray(window, is_busy, game_running, cx);
                    }
                });
                app._visibility_sub = Some(vis_sub);
                app
            })
        },
    )
}

fn render_titlebar(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let channel_badge = match app.settings.selected_channel {
        SelectedChannel::Stable => None,
        SelectedChannel::Beta => Some("Beta"),
        SelectedChannel::Dev => Some("Dev"),
    };
    let updates_off = app.settings.no_sync == Some(true);
    let is_syncing =
        app.actions.is_sync_or_launch_active() || is_active_sync_status(app.sync_progress.status);
    let game_badge = if app.game_running {
        Some("Playing")
    } else if app.actions.launching && app.sync_progress.status == SyncStatus::Staging {
        Some("Starting")
    } else if is_syncing {
        Some("Updating")
    } else {
        None
    };

    let min_to_tray = app.settings.minimize_to_tray;
    let is_busy = app.is_operation_busy;
    let game_running = app.game_running;
    let min_btn = div()
        .id("win-min")
        .w(px(40.0))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(ASH))
        .text_size(px(11.0))
        .hover(|s| s.bg(rgb(DUSK_RAISED)).text_color(rgb(BONE)))
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            if min_to_tray {
                move_window_to_tray(window, is_busy, game_running, cx);
            } else {
                window.minimize_window();
            }
        })
        .child("─");
    let min_btn = if min_to_tray {
        min_btn
    } else {
        min_btn.window_control_area(WindowControlArea::Min)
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
                        .px(px(7.0))
                        .py(px(1.0))
                        .border_1()
                        .border_color(rgba(HAIRLINE))
                        .font_family(FONT_MONO)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(11.0))
                        .line_height(px(16.0))
                        .text_color(rgb(ASH))
                        .child(format!("v{LAUNCHER_VERSION}")),
                )
                .when_some(channel_badge, |row, ch| {
                    row.child(
                        div()
                            .px(px(7.0))
                            .py(px(1.0))
                            .border_1()
                            .border_color(rgba(0xe2b45c80))
                            .font_family(FONT_MONO)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(11.0))
                            .line_height(px(16.0))
                            .text_color(rgb(GILT))
                            .child(ch),
                    )
                })
                .when(updates_off, |row| {
                    row.child(
                        div()
                            .px(px(7.0))
                            .py(px(1.0))
                            .border_1()
                            .border_color(rgb(MIASMA_DEEP))
                            .font_family(FONT_MONO)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(11.0))
                            .line_height(px(16.0))
                            .text_color(rgb(MIASMA))
                            .child("Updates off"),
                    )
                })
                .when_some(game_badge, |row, st| {
                    row.child(
                        div()
                            .px(px(7.0))
                            .py(px(1.0))
                            .border_1()
                            .border_color(rgba(HAIRLINE))
                            .font_family(FONT_MONO)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(11.0))
                            .line_height(px(16.0))
                            .text_color(rgb(MIASMA))
                            .child(st),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .h_full()
                .child(min_btn)
                .child(
                    div()
                        .id("win-max")
                        .w(px(40.0))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(ASH))
                        .text_size(px(11.0))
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
                        .text_size(px(11.0))
                        .hover(|s| s.bg(rgb(MIASMA)).text_color(rgb(VAULT_DEEP)))
                        .cursor_pointer()
                        .window_control_area(WindowControlArea::Close)
                        .on_click(|_, window, cx| {
                            let ctrl_rc = cx.global::<LifecycleGlobal>().0.clone();
                            let backend = {
                                let mut ctrl = ctrl_rc.borrow_mut();
                                ctrl.in_tray = false;
                                ctrl.tray.hide();
                                Arc::clone(&ctrl.backend)
                            };
                            window.remove_window();
                            backend.shutdown();
                            cx.quit();
                        })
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
            .font_family(FONT_SANS)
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

struct CliArgs {
    benchmark: Option<BenchmarkConfig>,
    capture_move_motion: Option<PathBuf>,
    initial_view: ActiveView,
    use_mock: bool,
    smoke_tray_test: bool,
    show_version: bool,
    show_help: bool,
    has_cli_flags: bool,
}

fn parse_cli_args() -> CliArgs {
    let mut args = std::env::args().skip(1).peekable();
    let has_cli_flags = args.peek().is_some();
    let mut report_path: Option<PathBuf> = None;
    let mut capture_move_motion: Option<PathBuf> = None;
    let mut screenshot_dir = default_screenshot_dir();
    let mut initial_view = ActiveView::Play;
    let mut use_mock = false;
    let mut smoke_tray_test = false;
    let mut show_version = false;
    let mut show_help = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                show_version = true;
            }
            "--help" | "-h" => {
                show_help = true;
            }
            "--smoke-benchmark" => {
                use_mock = true;
                if let Some(p) = args.next() {
                    report_path = Some(PathBuf::from(p));
                }
            }
            "--capture-move-motion" => {
                use_mock = true;
                initial_view = ActiveView::Settings;
                if let Some(p) = args.next() {
                    capture_move_motion = Some(PathBuf::from(p));
                }
            }
            "--smoke-tray-test" => {
                use_mock = true;
                smoke_tray_test = true;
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
    CliArgs {
        benchmark,
        capture_move_motion,
        initial_view,
        use_mock,
        smoke_tray_test,
        show_version,
        show_help,
        has_cli_flags,
    }
}

#[cfg(windows)]
fn attach_parent_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn attach_parent_console() {}

#[cfg(windows)]
fn show_fatal_error_dialog(message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::{PCWSTR, w};
    let wide = crate::utils::to_nul_safe_wide(message);
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(wide.as_ptr()),
            w!("Lampas Launcher"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn show_fatal_error_dialog(_message: &str) {}

fn fatal_error_exit(message: &str, show_dialog: bool) -> ! {
    eprintln!("{message}");
    if show_dialog {
        show_fatal_error_dialog(message);
    }
    std::process::exit(1);
}

#[cfg(windows)]
fn post_tray_left_click(tray_hwnd: isize) {
    use crate::tray::WM_TRAY_ICON;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_LBUTTONUP};
    unsafe {
        let _ = PostMessageW(
            Some(HWND(tray_hwnd as *mut _)),
            WM_TRAY_ICON,
            WPARAM(0),
            LPARAM(WM_LBUTTONUP as isize),
        );
    }
}

#[cfg(not(windows))]
fn post_tray_left_click(_tray_hwnd: isize) {}

fn main() {
    let started_at = Instant::now();
    let cli = parse_cli_args();

    if cli.has_cli_flags {
        attach_parent_console();
    }

    if cli.show_version {
        println!("Lampas Launcher v{LAUNCHER_VERSION}");
        return;
    }

    if cli.show_help {
        println!(
            "Lampas Launcher v{LAUNCHER_VERSION}\n\n\
             Usage: lampas-launcher-gpui [OPTIONS]\n\n\
             Options:\n  \
               -V, --version                Print version and exit\n  \
               -h, --help                   Print help and exit\n  \
                   --mock                   Run with mock backend data\n  \
                   --view <NAME>            Open initial view (play|mods|packs|logs|settings)\n  \
                   --smoke-benchmark <PATH> Run smoke benchmark and write JSON report\n  \
                   --screenshot-dir <DIR>   Output directory for benchmark screenshots\n  \
                   --smoke-tray-test        Run automated tray hide/restore verification"
        );
        return;
    }

    let benchmark = cli.benchmark;
    let capture_move_motion = cli.capture_move_motion;
    let initial_view = cli.initial_view;
    let use_mock = cli.use_mock;
    let smoke_tray_test = cli.smoke_tray_test;
    let show_fatal_dialogs =
        !smoke_tray_test && benchmark.is_none() && capture_move_motion.is_none();

    let _single_instance_guard =
        if !use_mock && benchmark.is_none() && !smoke_tray_test && capture_move_motion.is_none() {
            match single_instance::acquire_or_activate() {
                single_instance::SingleInstanceOutcome::Primary(guard) => Some(guard),
                single_instance::SingleInstanceOutcome::ActivatedExisting => return,
            }
        } else {
            None
        };

    let live_backend: Option<Arc<dyn LauncherBackend>> = if use_mock {
        None
    } else {
        let rt = tokio::runtime::Runtime::new().unwrap_or_else(|err| {
            fatal_error_exit(
                &format!("Failed to create bootstrap Tokio runtime: {err}"),
                show_fatal_dialogs,
            )
        });
        let initialized = rt
            .block_on(LiveBackend::initialize())
            .unwrap_or_else(|err| {
                fatal_error_exit(
                    &format!("Failed to initialize Lampas Launcher backend: {err:#}"),
                    show_fatal_dialogs,
                )
            });
        Some(Arc::new(initialized))
    };

    let smoke_tray_passed = Arc::new(AtomicBool::new(false));
    let smoke_tray_passed_run = Arc::clone(&smoke_tray_passed);

    application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            cx.set_quit_mode(QuitMode::Explicit);
            gpui_tokio::init(cx);
            bind_text_input_keys(cx);
            let fonts = fonts::load_and_verify_maraha_fonts(cx).unwrap_or_else(|err| {
                fatal_error_exit(
                    &format!("Failed to load Maraha fonts: {err:#}"),
                    show_fatal_dialogs,
                )
            });
            let backend: Arc<dyn LauncherBackend> = live_backend
                .clone()
                .unwrap_or_else(|| Arc::new(MockBackend::new()));

            let (tray_tx, tray_rx) = async_channel::unbounded::<TrayEvent>();
            let tray = Rc::new(TrayHost::new(tray_tx).unwrap_or_else(|err| {
                fatal_error_exit(
                    &format!("Failed to initialize TrayHost: {err:#}"),
                    show_fatal_dialogs,
                )
            }));
            let window_visible = Arc::new(AtomicBool::new(true));
            let ctrl = Rc::new(RefCell::new(WindowLifecycleController {
                tray: Rc::clone(&tray),
                backend: Arc::clone(&backend),
                fonts: fonts.clone(),
                started_at,
                active_window: None,
                hidden_hwnd: None,
                in_tray: false,
                restoring_window: false,
                window_visible: Arc::clone(&window_visible),
                acted_on_game_start_ms: None,
                last_seen_exit_seq: 0,
                pending_crash_exit_code: None,
            }));
            cx.set_global(LifecycleGlobal(Rc::clone(&ctrl)));

            let win_task = open_launcher_window(
                cx,
                started_at,
                Arc::clone(&backend),
                fonts,
                benchmark.clone(),
                initial_view,
                None,
                0,
                window_visible,
            );
            cx.spawn({
                let ctrl = Rc::clone(&ctrl);
                async move |cx| {
                    if let Ok(win) = win_task.await {
                        cx.update(|_| {
                            ctrl.borrow_mut().active_window = Some(win);
                        });
                    }
                }
            })
            .detach();

            cx.on_window_closed({
                let ctrl = Rc::clone(&ctrl);
                move |cx, _id| {
                    let in_tray = ctrl.borrow().in_tray;
                    if !in_tray {
                        ctrl.borrow().tray.hide();
                        ctrl.borrow().backend.shutdown();
                        cx.quit();
                    }
                }
            })
            .detach();

            // Tray event listener loop
            cx.spawn({
                let ctrl = Rc::clone(&ctrl);
                async move |cx| {
                    while let Ok(ev) = tray_rx.recv().await {
                        cx.update(|cx| match ev {
                            TrayEvent::Restore => restore_from_tray(cx),
                            TrayEvent::Quit => {
                                ctrl.borrow().tray.hide();
                                ctrl.borrow().backend.shutdown();
                                cx.quit();
                            }
                        });
                    }
                }
            })
            .detach();

            // App-level lifecycle watcher (15s game-start tray/close, auto-restore on exit, tooltip)
            if benchmark.is_none() && !smoke_tray_test && capture_move_motion.is_none() {
                cx.spawn({
                    let ctrl = Rc::clone(&ctrl);
                    let backend = Arc::clone(&backend);
                    async move |cx| {
                        let mut last_log_seq: Option<u64> = None;
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(500))
                                .await;
                            let backend_req = Arc::clone(&backend);
                            let res = Tokio::spawn(cx, async move {
                                backend_req.poll_live_state(last_log_seq).await
                            })
                            .await;
                            if let Ok(Ok(snap)) = res {
                                last_log_seq = Some(snap.log_seq);
                                let should_quit = cx.update(|cx| {
                                    let (in_tray, last_seq, acted_ms, active_win) = {
                                        let c = ctrl.borrow();
                                        (
                                            c.in_tray,
                                            c.last_seen_exit_seq,
                                            c.acted_on_game_start_ms,
                                            c.active_window,
                                        )
                                    };
                                    ctrl.borrow().tray.update_tooltip(snap.game_running);

                                    if let Some((seq, code)) = snap.last_game_exit
                                        && seq > last_seq
                                    {
                                        {
                                            let mut c = ctrl.borrow_mut();
                                            c.last_seen_exit_seq = seq;
                                            if in_tray {
                                                c.pending_crash_exit_code =
                                                    code.filter(|&ec| ec != 0);
                                            }
                                        }
                                        if in_tray {
                                            restore_from_tray(cx);
                                        }
                                    }

                                    if snap.game_running
                                        && let Some(started_ms) = snap.game_started_at_ms
                                        && acted_ms != Some(started_ms)
                                        && current_unix_ms().saturating_sub(started_ms) >= 15_000
                                    {
                                        ctrl.borrow_mut().acted_on_game_start_ms = Some(started_ms);
                                        let settings = backend.get_settings_sync();
                                        if settings.tray_on_game_start {
                                            if let Some(w) = active_win {
                                                let _ = w.update(cx, |app, window, cx| {
                                                    move_window_to_tray(
                                                        window,
                                                        app.is_operation_busy,
                                                        true,
                                                        cx,
                                                    );
                                                });
                                            }
                                        } else if settings.close_on_game_start {
                                            ctrl.borrow().tray.hide();
                                            backend.shutdown();
                                            cx.quit();
                                            return true;
                                        }
                                    }
                                    false
                                });
                                if should_quit {
                                    break;
                                }
                            }
                        }
                    }
                })
                .detach();
            }

            // Automated --capture-move-motion
            if let Some(out_dir) = capture_move_motion {
                cx.spawn({
                    let ctrl = Rc::clone(&ctrl);
                    async move |cx| {
                        let _ = std::fs::create_dir_all(&out_dir);
                        let reduced_motion = crate::utils::prefers_reduced_motion();
                        let t0 = Instant::now();
                        let mut frames = Vec::new();

                        cx.background_executor()
                            .timer(Duration::from_millis(350))
                            .await;

                        let before_path = out_dir.join("frame-00-before.png");
                        let before_dims = win_metrics::capture_process_window_png(&before_path).ok();
                        frames.push(serde_json::json!({
                            "name": "frame-00-before.png",
                            "label": "before",
                            "elapsed_ms": t0.elapsed().as_millis() as u64,
                            "dimensions": before_dims,
                        }));

                        cx.update(|cx| {
                            if let Some(w) = ctrl.borrow().active_window {
                                let _ = w.update(cx, |app, _, cx| {
                                    app.confirm_move_directory(
                                        r"D:\Games\Lampas2".to_string(),
                                        cx,
                                    );
                                });
                            }
                        });

                        let capture_frame =
                            |file_name: &str, label: &str, frames: &mut Vec<serde_json::Value>| {
                                let path = out_dir.join(file_name);
                                let dims = win_metrics::capture_process_window_png(&path).ok();
                                frames.push(serde_json::json!({
                                    "name": file_name,
                                    "label": label,
                                    "elapsed_ms": t0.elapsed().as_millis() as u64,
                                    "dimensions": dims,
                                }));
                            };

                        cx.background_executor()
                            .timer(Duration::from_millis(90))
                            .await;
                        capture_frame("frame-01-preparing-start.png", "preparing-start", &mut frames);

                        cx.background_executor()
                            .timer(Duration::from_millis(240))
                            .await;
                        capture_frame("frame-02-preparing-mid.png", "preparing-mid", &mut frames);

                        cx.background_executor()
                            .timer(Duration::from_millis(240))
                            .await;
                        capture_frame("frame-03-preparing-late.png", "preparing-late", &mut frames);

                        // Wait for Moving phase
                        for _ in 0..80 {
                            let is_moving = cx.update(|cx| {
                                ctrl.borrow()
                                    .active_window
                                    .and_then(|w| {
                                        w.read_with(cx, |app, _| {
                                            matches!(
                                                app.active_modal,
                                                Some(app_state::ActiveModal::MoveDir {
                                                    progress: Some(ref p),
                                                    ..
                                                }) if p.phase == lampas_launcher_core::types::DirectoryMovePhase::Moving
                                            )
                                        })
                                        .ok()
                                    })
                                    .unwrap_or(false)
                            });
                            if is_moving {
                                break;
                            }
                            cx.background_executor()
                                .timer(Duration::from_millis(40))
                                .await;
                        }
                        capture_frame("frame-04-moving-early.png", "moving-early", &mut frames);

                        cx.background_executor()
                            .timer(Duration::from_millis(450))
                            .await;
                        capture_frame("frame-05-moving-late.png", "moving-late", &mut frames);

                        // Wait for Cleaning phase
                        for _ in 0..80 {
                            let is_cleaning = cx.update(|cx| {
                                ctrl.borrow()
                                    .active_window
                                    .and_then(|w| {
                                        w.read_with(cx, |app, _| {
                                            matches!(
                                                app.active_modal,
                                                Some(app_state::ActiveModal::MoveDir {
                                                    progress: Some(ref p),
                                                    ..
                                                }) if p.phase == lampas_launcher_core::types::DirectoryMovePhase::Cleaning
                                            )
                                        })
                                        .ok()
                                    })
                                    .unwrap_or(false)
                            });
                            if is_cleaning {
                                break;
                            }
                            cx.background_executor()
                                .timer(Duration::from_millis(40))
                                .await;
                        }
                        capture_frame("frame-06-cleaning.png", "cleaning", &mut frames);

                        // Wait for modal to settle
                        for _ in 0..80 {
                            let settled = cx.update(|cx| {
                                ctrl.borrow()
                                    .active_window
                                    .and_then(|w| w.read_with(cx, |app, _| app.active_modal.is_none()).ok())
                                    .unwrap_or(false)
                            });
                            if settled {
                                break;
                            }
                            cx.background_executor()
                                .timer(Duration::from_millis(40))
                                .await;
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(80))
                            .await;
                        capture_frame("frame-07-settled.png", "settled", &mut frames);

                        let report = serde_json::json!({
                            "mode": if reduced_motion { "reduced" } else { "normal" },
                            "reduced_motion": reduced_motion,
                            "frames": frames,
                        });
                        let _ = std::fs::write(
                            out_dir.join("report.json"),
                            serde_json::to_string_pretty(&report).unwrap_or_default(),
                        );

                        cx.update(|cx| {
                            if let Some(w) = ctrl.borrow().active_window {
                                let _ = w.update(cx, |_, window, _| {
                                    window.remove_window();
                                });
                            }
                        });
                    }
                })
                .detach();
            }

            // Automated --smoke-tray-test
            if smoke_tray_test {
                cx.spawn({
                    let ctrl = Rc::clone(&ctrl);
                    let smoke_tray_passed = Arc::clone(&smoke_tray_passed_run);
                    async move |cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(250))
                            .await;

                        cx.update(|cx| {
                            let w = ctrl.borrow().active_window.expect("No active window");
                            let _ = w.update(cx, |_, window, cx| {
                                move_window_to_tray(window, false, false, cx);
                            });
                        });

                        cx.background_executor()
                            .timer(Duration::from_millis(350))
                            .await;

                        let tray_hwnd = cx.update(|cx| {
                            let c = ctrl.borrow();
                            assert!(c.in_tray, "Expected in_tray == true");
                            assert!(c.tray.is_visible(), "Expected tray.is_visible() == true");
                            assert!(c.tray.has_valid_icon(), "Expected valid non-null tray HICON");
                            assert!(cx.windows().is_empty(), "Expected cx.windows().is_empty()");
                            c.tray.tray_hwnd()
                        });

                        post_tray_left_click(tray_hwnd);

                        // Wait up to 2s for restore_from_tray to open a new window
                        let mut restored = false;
                        for _ in 0..40 {
                            cx.background_executor()
                                .timer(Duration::from_millis(50))
                                .await;
                            let ok = cx.update(|cx| {
                                let c = ctrl.borrow();
                                !c.in_tray && !c.tray.is_visible() && cx.windows().len() == 1
                            });
                            if ok {
                                restored = true;
                                break;
                            }
                        }
                        assert!(restored, "Window did not restore from tray within 2s");
                        smoke_tray_passed.store(true, Ordering::SeqCst);

                        cx.update(|cx| {
                            let w = ctrl.borrow().active_window.expect("No restored window");
                            let _ = w.update(cx, |_, window, _| {
                                window.remove_window();
                            });
                        });
                    }
                })
                .detach();
            }
        });

    if smoke_tray_test && !smoke_tray_passed.load(Ordering::SeqCst) {
        eprintln!("--smoke-tray-test failed: event loop exited before tray test completed");
        std::process::exit(1);
    }
}

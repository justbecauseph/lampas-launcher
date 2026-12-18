use gpui::{
    Context, FontWeight, SharedString, Stateful, div, prelude::*, px, rgb, rgba, uniform_list,
};
use lampas_launcher_core::types::{GameLogLevel, KnownLocationId};

use crate::action_guard::{is_active_sync_status, open_location_key};
use crate::app_state::LauncherApp;
use crate::theme::{
    ASH, BONE, ButtonVisual, DUSK, FONT_CONSOLE, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT,
    HAIRLINE, MIASMA, VAULT, VAULT_DEEP, btn_danger_sm_state, busy_dot,
};
use crate::utils::prefers_reduced_motion;
use crate::views::play_view::describe_sync_progress;

pub fn render_console_view(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let total_lines = app.all_logs.len();
    let visible_lines = app.visible_log_count();
    let count_label = if app.console_level_filter.is_some() {
        format!("{visible_lines} / {total_lines} lines")
    } else if total_lines == 1 {
        "1 line".to_string()
    } else {
        format!("{total_lines} lines")
    };

    let is_syncing = !app.game_running
        && (app.actions.is_sync_or_launch_active()
            || is_active_sync_status(app.sync_progress.status));
    let pct = app.sync_progress.percent.clamp(0.0, 100.0);

    let (dot_color, status_text) = if app.game_running {
        (MIASMA, "PLAYING")
    } else if is_syncing {
        (GILT, "UPDATING…")
    } else {
        (ASH, "NOT RUNNING")
    };

    let toolbar_btn =
        |id: &'static str, label: &'static str, state: ButtonVisual| -> Stateful<gpui::Div> {
            let dot_id = SharedString::from(format!("{id}-busy-dot"));
            let base = div()
                .id(id)
                .px_2p5()
                .py_1()
                .border_1()
                .border_color(rgba(HAIRLINE))
                .bg(rgba(0x14102659))
                .text_color(rgb(ASH))
                .font_family(FONT_SANS)
                .font_weight(FontWeight::NORMAL)
                .text_size(px(14.0))
                .whitespace_nowrap()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.0));
            match state {
                ButtonVisual::Enabled => base
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(rgb(DUSK))
                            .text_color(rgb(BONE))
                            .border_color(rgba(0xe2b45c80))
                    })
                    .child(label),
                ButtonVisual::Busy => base
                    .cursor_default()
                    .opacity(0.65)
                    .child(busy_dot(dot_id, 7.0, ASH, prefers_reduced_motion()))
                    .child(label),
                ButtonVisual::Disabled => base.cursor_default().opacity(0.45).child(label),
            }
        };

    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .h_full()
        .bg(rgb(VAULT))
        .px(px(36.0))
        .py(px(28.0))
        .flex()
        .flex_col()
        .gap_4()
        // .console-header
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .font_family(FONT_DISPLAY)
                                .text_size(px(32.0))
                                .line_height(px(35.2))
                                .text_color(rgb(BONE))
                                .child("Logs"),
                        )
                        .child(
                            div()
                                .px_2p5()
                                .py_1()
                                .bg(rgb(VAULT_DEEP))
                                .border_1()
                                .border_color(rgba(HAIRLINE))
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().size(px(8.0)).rounded_full().bg(rgb(dot_color)))
                                .child(
                                    div()
                                        .font_family(FONT_SANS)
                                        .text_size(px(11.0))
                                        .text_color(rgb(BONE))
                                        .child(status_text),
                                ),
                        )
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(12.0))
                                .text_color(rgb(ASH))
                                .child(count_label),
                        ),
                )
                .when(app.game_running, |row| {
                    let stopping = app.actions.stopping_game;
                    let btn = btn_danger_sm_state(
                        "btn-console-stop",
                        if stopping { "Stopping…" } else { "Stop game" },
                        if stopping {
                            ButtonVisual::Busy
                        } else {
                            ButtonVisual::Enabled
                        },
                    );
                    let btn = if !stopping {
                        btn.on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_stop_game(cx);
                        }))
                    } else {
                        btn
                    };
                    row.child(btn)
                }),
        )
        .when(is_syncing, |el| {
            el.child(
                div()
                    .id("console-sync-progress")
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(FONT_SANS)
                                    .text_size(px(13.0))
                                    .text_color(rgb(BONE))
                                    .child(describe_sync_progress(&app.sync_progress)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(FONT_MONO)
                                    .text_size(px(12.0))
                                    .text_color(rgb(ASH))
                                    .child(format!("{pct:.0}%")),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(3.0))
                            .bg(rgb(VAULT_DEEP))
                            .overflow_hidden()
                            .child(
                                div()
                                    .w(gpui::relative((pct / 100.0) as f32))
                                    .h_full()
                                    .bg(rgb(GILT)),
                            ),
                    ),
            )
        })
        // .console-panel
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .w_full()
                .bg(rgb(VAULT_DEEP))
                .border_1()
                .border_color(rgba(HAIRLINE))
                .flex()
                .flex_col()
                // .console-toolbar
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(rgba(HAIRLINE))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_x_3()
                        .gap_y_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_4()
                                .child(
                                    div()
                                        .id("chk-autoscroll")
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.autoscroll = !this.autoscroll;
                                            let vis = this.visible_log_count();
                                            if this.autoscroll && vis > 0 {
                                                let last = vis.saturating_sub(1);
                                                this.console_scroll_handle.scroll_to_item(
                                                    last,
                                                    gpui::ScrollStrategy::Bottom,
                                                );
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .size(px(13.0))
                                                .border_1()
                                                .border_color(if app.autoscroll {
                                                    rgb(GILT)
                                                } else {
                                                    rgba(HAIRLINE)
                                                })
                                                .bg(if app.autoscroll {
                                                    rgb(GILT)
                                                } else {
                                                    rgb(VAULT_DEEP)
                                                }),
                                        )
                                        .child(
                                            div()
                                                .font_family(FONT_SANS)
                                                .text_size(px(12.0))
                                                .text_color(rgb(BONE))
                                                .child("Auto-scroll"),
                                        ),
                                )
                                .child({
                                    let pill = |id: &'static str,
                                                label: &'static str,
                                                level: Option<GameLogLevel>| {
                                        let active = app.console_level_filter == level;
                                        div()
                                            .id(id)
                                            .px_2()
                                            .py_0p5()
                                            .border_1()
                                            .border_color(if active {
                                                rgb(GILT)
                                            } else {
                                                rgba(HAIRLINE)
                                            })
                                            .bg(if active {
                                                rgba(0xe2b45c22)
                                            } else {
                                                rgb(VAULT_DEEP)
                                            })
                                            .text_color(if active { rgb(BONE) } else { rgb(ASH) })
                                            .hover(|s| s.text_color(rgb(BONE)))
                                            .font_family(FONT_SANS)
                                            .text_size(px(11.0))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_console_level_filter(level, cx);
                                            }))
                                            .child(label)
                                    };
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(pill("log-lvl-all", "All", None))
                                        .child(pill(
                                            "log-lvl-info",
                                            "Info",
                                            Some(GameLogLevel::Info),
                                        ))
                                        .child(pill(
                                            "log-lvl-warn",
                                            "Warn",
                                            Some(GameLogLevel::Warn),
                                        ))
                                        .child(pill(
                                            "log-lvl-error",
                                            "Error",
                                            Some(GameLogLevel::Error),
                                        ))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child({
                                    let pending = app.actions.is_open_pending(open_location_key(
                                        KnownLocationId::LauncherLog,
                                    ));
                                    let btn = toolbar_btn(
                                        "btn-open-log-file",
                                        if pending {
                                            "Opening…"
                                        } else {
                                            "Launcher log"
                                        },
                                        if pending {
                                            ButtonVisual::Busy
                                        } else {
                                            ButtonVisual::Enabled
                                        },
                                    );
                                    if !pending {
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.open_known_location(
                                                KnownLocationId::LauncherLog,
                                                cx,
                                            );
                                        }))
                                    } else {
                                        btn
                                    }
                                })
                                .child({
                                    let pending = app.actions.is_open_pending(open_location_key(
                                        KnownLocationId::MinecraftLog,
                                    ));
                                    let btn = toolbar_btn(
                                        "btn-open-minecraft-log",
                                        if pending {
                                            "Opening…"
                                        } else {
                                            "Minecraft log"
                                        },
                                        if pending {
                                            ButtonVisual::Busy
                                        } else {
                                            ButtonVisual::Enabled
                                        },
                                    );
                                    if !pending {
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.open_known_location(
                                                KnownLocationId::MinecraftLog,
                                                cx,
                                            );
                                        }))
                                    } else {
                                        btn
                                    }
                                })
                                .child({
                                    let pending = app.actions.is_open_pending(open_location_key(
                                        KnownLocationId::LogsDir,
                                    ));
                                    let btn = toolbar_btn(
                                        "btn-open-logs-dir",
                                        if pending { "Opening…" } else { "Logs folder" },
                                        if pending {
                                            ButtonVisual::Busy
                                        } else {
                                            ButtonVisual::Enabled
                                        },
                                    );
                                    if !pending {
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.open_known_location(KnownLocationId::LogsDir, cx);
                                        }))
                                    } else {
                                        btn
                                    }
                                })
                                .child({
                                    let diag_busy = app.actions.is_diagnostics_busy();
                                    let btn = toolbar_btn(
                                        "btn-console-diagnostics",
                                        if app.actions.diagnostics_uploading {
                                            "Sending…"
                                        } else if app.actions.diagnostics_exporting {
                                            "Saving…"
                                        } else {
                                            "Send diagnostics"
                                        },
                                        if diag_busy {
                                            ButtonVisual::Busy
                                        } else {
                                            ButtonVisual::Enabled
                                        },
                                    );
                                    if !diag_busy {
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.open_diagnostics_modal(cx);
                                        }))
                                    } else {
                                        btn
                                    }
                                })
                                .child(div().w(px(1.0)).h(px(16.0)).bg(rgba(HAIRLINE)))
                                .child({
                                    if app.actions.logs_copied {
                                        toolbar_btn(
                                            "btn-copy-logs",
                                            "Copied",
                                            ButtonVisual::Disabled,
                                        )
                                        .opacity(1.0)
                                        .border_color(rgba(0xe2b45c80))
                                        .text_color(rgb(GILT))
                                    } else if total_lines == 0 {
                                        toolbar_btn("btn-copy-logs", "Copy", ButtonVisual::Disabled)
                                    } else {
                                        toolbar_btn("btn-copy-logs", "Copy", ButtonVisual::Enabled)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.copy_all_logs(cx);
                                            }))
                                    }
                                })
                                .child({
                                    if total_lines == 0 {
                                        toolbar_btn(
                                            "btn-clear-logs",
                                            "Clear",
                                            ButtonVisual::Disabled,
                                        )
                                    } else {
                                        toolbar_btn(
                                            "btn-clear-logs",
                                            "Clear",
                                            ButtonVisual::Enabled,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.clear_logs(cx);
                                            }),
                                        )
                                    }
                                }),
                        ),
                )
                // #console-output
                .child(if visible_lines == 0 {
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .p_4()
                        .font_family(FONT_CONSOLE)
                        .text_size(px(12.0))
                        .text_color(rgb(ASH))
                        .child(if total_lines == 0 {
                            "Logs from the launcher and Minecraft appear here when you press Play."
                        } else {
                            "No log lines match the selected level filter."
                        })
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .p_2()
                        .child(
                            uniform_list(
                                "console-virtual-list",
                                visible_lines,
                                cx.processor(|this, range: std::ops::Range<usize>, _, _| {
                                    range
                                        .filter_map(|ix| this.visible_log_at(ix).map(|e| (ix, e)))
                                        .map(|(ix, entry)| {
                                            let (color, bold) = match entry.level {
                                                GameLogLevel::Error => (MIASMA, true),
                                                GameLogLevel::Warn => (MIASMA, false),
                                                GameLogLevel::Chat => (BONE, false),
                                                GameLogLevel::Info => (0xece6da, false),
                                            };
                                            let row = div()
                                                .id(("log-line", ix))
                                                .w_full()
                                                .min_w_0()
                                                .h(px(20.0))
                                                .px_2()
                                                .flex()
                                                .items_center()
                                                .font_family(FONT_CONSOLE)
                                                .text_size(px(12.0))
                                                .text_color(if entry.level == GameLogLevel::Info {
                                                    rgba(0xece6dacc)
                                                } else {
                                                    rgb(color)
                                                });
                                            let row = if bold {
                                                row.font_weight(FontWeight::BOLD)
                                            } else {
                                                row
                                            };
                                            row.child(div().w_full().min_w_0().truncate().child(
                                                format!("[{}] {}", entry.timestamp, entry.message),
                                            ))
                                        })
                                        .collect()
                                }),
                            )
                            .track_scroll(&app.console_scroll_handle)
                            .size_full(),
                        )
                        .into_any_element()
                }),
        )
}

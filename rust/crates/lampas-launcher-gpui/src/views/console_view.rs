use gpui::{Context, div, prelude::*, px, rgb, rgba, uniform_list};
use lampas_launcher_core::types::{GameLogLevel, KnownLocationId};

use crate::app_state::{LauncherApp, LogFilter};
use crate::theme::{
    BONE, EMBER, FONT_CONSOLE, FONT_DISPLAY, FONT_MONO, GILT, HAIRLINE, MIASMA, VAULT,
    VAULT_DEEP, pill,
};

pub fn render_console_view(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let filter_btn = |id: &'static str, label: &'static str, f: LogFilter| {
        pill(label, app.log_filter == f)
            .id(id)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.log_filter = f;
                this.rebuild_log_filter();
                cx.notify();
            }))
    };

    let visible_count = app.filtered_log_indices.len();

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
                        .gap_3()
                        .child(
                            div()
                                .font_family(FONT_DISPLAY)
                                .text_size(px(24.0))
                                .text_color(rgb(BONE))
                                .child("Game Console"),
                        )
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(rgb(MIASMA))
                                .child(format!(
                                    "{visible_count} / {} lines · dropped: {}",
                                    app.all_logs.len(),
                                    app.dropped_logs
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(filter_btn("cf-all", "ALL", LogFilter::All))
                        .child(filter_btn("cf-info", "INFO", LogFilter::Info))
                        .child(filter_btn("cf-warn", "WARN", LogFilter::Warn))
                        .child(filter_btn("cf-err", "ERROR", LogFilter::Error))
                        .child(filter_btn("cf-chat", "CHAT", LogFilter::Chat))
                        .child(
                            pill(
                                if app.autoscroll {
                                    "AUTOSCROLL: ON"
                                } else {
                                    "AUTOSCROLL: OFF"
                                },
                                app.autoscroll,
                            )
                            .id("btn-autoscroll")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.autoscroll = !this.autoscroll;
                                this.rebuild_log_filter();
                                cx.notify();
                            })),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    pill("Copy", false)
                        .id("btn-log-copy")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.copy_filtered_logs(cx);
                        })),
                )
                .child(
                    pill("Clear", false)
                        .id("btn-log-clear")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clear_logs(cx);
                        })),
                )
                .child(
                    pill("Open Log", false)
                        .id("btn-log-open")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_known_location(KnownLocationId::LauncherLog, cx);
                        })),
                )
                .child(
                    pill("Logs Folder", false)
                        .id("btn-logs-folder")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_known_location(KnownLocationId::LogsDir, cx);
                        })),
                )
                .child(
                    pill("Minecraft Log", false)
                        .id("btn-mc-log")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_known_location(KnownLocationId::MinecraftLog, cx);
                        })),
                )
                .when(app.game_running, |row| {
                    row.child(
                        div()
                            .id("btn-console-stop")
                            .px_3()
                            .py_1()
                            .bg(rgb(EMBER))
                            .text_color(rgb(VAULT_DEEP))
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trigger_stop_game(cx);
                            }))
                            .child("Stop"),
                    )
                }),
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
                        "console-virtual-list",
                        visible_count,
                        cx.processor(|this, range: std::ops::Range<usize>, _window, _cx| {
                            range
                                .map(|row_idx| {
                                    let log_idx = this.filtered_log_indices[row_idx];
                                    let entry = &this.all_logs[log_idx];
                                    let color = match entry.level {
                                        GameLogLevel::Error => EMBER,
                                        GameLogLevel::Warn => GILT,
                                        GameLogLevel::Chat => MIASMA,
                                        GameLogLevel::Info => BONE,
                                    };
                                    div()
                                        .id(row_idx)
                                        .h(px(20.0))
                                        .px_2()
                                        .flex()
                                        .items_center()
                                        .font_family(FONT_CONSOLE)
                                        .text_size(px(12.0))
                                        .text_color(rgb(color))
                                        .child(format!("[{}] {}", entry.timestamp, entry.message))
                                })
                                .collect()
                        }),
                    )
                    .track_scroll(&app.console_scroll_handle)
                    .size_full(),
                ),
        )
}

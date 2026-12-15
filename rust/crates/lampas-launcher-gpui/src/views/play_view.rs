use gpui::{Context, FontWeight, div, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba};
use lampas_launcher_core::types::SyncStatus;

use crate::app_state::LauncherApp;
use crate::theme::{
    ASH, BONE, DUSK, EMBER, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, GILT_BRIGHT, HAIRLINE,
    MIASMA, VAULT, VAULT_DEEP, card,
};

pub fn render_play_view(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let pct = app.sync_progress.percent.clamp(0.0, 100.0);
    let mb_done = (app.sync_progress.bytes_downloaded as f64) / (1024.0 * 1024.0);
    let mb_total = (app.sync_progress.total_bytes as f64) / (1024.0 * 1024.0);
    let runtime_label = match &app.installed_runtime {
        Some(rt) => format!(
            "Minecraft {} · {} {} · Java 25",
            rt.minecraft, rt.loader.loader_type, rt.loader.version
        ),
        None => "Minecraft 26.2 · Fabric 0.20.1 · Java 25".into(),
    };
    let show_sync_bar = app.sync_progress.status != SyncStatus::Idle;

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
                        .font_family(FONT_MONO)
                        .text_size(px(12.0))
                        .text_color(rgb(MIASMA))
                        .child("ELANDRIA · 500 YEARS BEFORE LAMPAS 1"),
                )
                .child(
                    div()
                        .font_family(FONT_DISPLAY)
                        .text_size(px(72.0))
                        .line_height(px(74.0))
                        .text_color(rgb(BONE))
                        .child("LAMPAS"),
                )
                .child(
                    div()
                        .font_family(FONT_DISPLAY)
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
                .when_some(app.launch_error.as_ref(), |el, err| {
                    el.child(
                        div()
                            .id("launch-error")
                            .p_4()
                            .bg(rgb(VAULT_DEEP))
                            .border_1()
                            .border_color(rgb(MIASMA))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(13.0))
                                    .text_color(rgb(MIASMA))
                                    .child(err.clone()),
                            )
                            .when(app.launch_error_can_repair, |box_el| {
                                box_el.child(
                                    div()
                                        .id("btn-repair-retry")
                                        .px_3()
                                        .py_1p5()
                                        .border_1()
                                        .border_color(rgb(MIASMA))
                                        .text_color(rgb(MIASMA))
                                        .font_family(FONT_MONO)
                                        .text_size(px(11.0))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.trigger_repair(cx);
                                        }))
                                        .child("Repair and try again"),
                                )
                            }),
                    )
                })
                .when(show_sync_bar, |el| {
                    let fill_width = (pct / 100.0 * 520.0) as f32;
                    el.child(
                        card()
                            .p_4()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .font_family(FONT_MONO)
                                    .text_size(px(12.0))
                                    .text_color(rgb(BONE))
                                    .child(format!(
                                        "{} ({}/{} files)",
                                        app.sync_progress.message,
                                        app.sync_progress.files_completed,
                                        app.sync_progress.total_files
                                    ))
                                    .child(format!(
                                        "{mb_done:.1} / {mb_total:.1} MB · {pct:.0}%"
                                    )),
                            )
                            .child(
                                div()
                                    .w(px(520.0))
                                    .h(px(6.0))
                                    .bg(rgb(VAULT_DEEP))
                                    .border_1()
                                    .border_color(rgba(HAIRLINE))
                                    .child(div().w(px(fill_width)).h_full().bg(rgb(MIASMA))),
                            ),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(if app.game_running {
                            div()
                                .id("btn-stop-game")
                                .px_8()
                                .py_3()
                                .bg(rgb(EMBER))
                                .text_color(rgb(VAULT_DEEP))
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(16.0))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.trigger_stop_game(cx);
                                }))
                                .child("STOP")
                        } else {
                            div()
                                .id("btn-play-game")
                                .px_8()
                                .py_3()
                                .bg(rgb(GILT))
                                .hover(|s| s.bg(rgb(GILT_BRIGHT)))
                                .text_color(rgb(VAULT_DEEP))
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(16.0))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                                    let force_repair =
                                        event.modifiers().shift || event.modifiers().control;
                                    this.trigger_launch(force_repair, cx);
                                }))
                                .child("PLAY")
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_end()
                                .gap_1()
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(12.0))
                                        .text_color(rgb(ASH))
                                        .child(runtime_label),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(10.0))
                                        .text_color(rgb(ASH))
                                        .child(app.settings.game_dir.clone()),
                                ),
                        ),
                ),
        )
}

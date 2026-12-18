use std::time::Duration;

use gpui::{
    Animation, AnimationExt, Context, FontWeight, div, img, linear_color_stop, linear_gradient,
    prelude::*, px, rgb, rgba, svg,
};
use lampas_launcher_core::types::{MinecraftServerState, SyncProgress, SyncStatus};

use crate::action_guard::{
    PlayButtonDisplay, is_active_sync_status, open_location_key, open_url_key, resolve_play_button,
};
use crate::app_state::{ActiveView, LauncherApp};
use crate::assets::{
    ICON_EXTERNAL_OPEN, ICON_HERO_STARS, hero_mist_fast_image, hero_mist_slow_image, icon_svg,
};
use crate::theme::{
    ASH, BONE, ButtonVisual, DUSK, EMBER, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, GILT_BRIGHT,
    HAIRLINE, MIASMA, MIASMA_DEEP, VAULT, VAULT_DEEP, btn_secondary_state, busy_dot,
    maraha_progress_bar,
};
use crate::utils::{display_game_dir, prefers_reduced_motion};

fn format_megabytes(bytes: u64) -> String {
    let mb = (bytes as f64) / (1024.0 * 1024.0);
    if bytes < 10 * 1024 * 1024 {
        format!("{mb:.1} MB")
    } else {
        format!("{mb:.0} MB")
    }
}

pub(crate) fn describe_sync_progress(prog: &SyncProgress) -> String {
    if prog.status == SyncStatus::Downloading && prog.total_bytes > 0 {
        let custom_label = !prog.message.is_empty()
            && !prog.message.starts_with("Downloading pack")
            && !prog.message.starts_with("Downloading…");
        if custom_label {
            if prog.total_files > 0 {
                return format!(
                    "{} ({}/{}) · {} of {}",
                    prog.message,
                    prog.files_completed,
                    prog.total_files,
                    format_megabytes(prog.bytes_downloaded),
                    format_megabytes(prog.total_bytes)
                );
            }
            return format!(
                "{} · {} of {}",
                prog.message,
                format_megabytes(prog.bytes_downloaded),
                format_megabytes(prog.total_bytes)
            );
        }
        return format!(
            "Downloading {} of {}",
            format_megabytes(prog.bytes_downloaded),
            format_megabytes(prog.total_bytes)
        );
    }
    if prog.total_files > 0 && prog.status != SyncStatus::Complete {
        let base = if prog.message.is_empty() {
            "Updating"
        } else {
            prog.message.as_str()
        };
        return format!("{base} ({}/{})", prog.files_completed, prog.total_files);
    }
    if !prog.message.is_empty() {
        prog.message.clone()
    } else {
        "Updating…".to_string()
    }
}

pub fn render_play_view(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let pct = app.sync_progress.percent.clamp(0.0, 100.0);
    let is_syncing =
        app.actions.is_sync_or_launch_active() || is_active_sync_status(app.sync_progress.status);

    let (dot_color, dot_ring, state_color, presence_label) = if app.user.is_none() {
        (MIASMA, false, MIASMA, "Status unknown")
    } else {
        match app.server_status.server.state {
            MinecraftServerState::Online => (GILT, false, GILT, "Server online"),
            MinecraftServerState::Starting => (ASH, true, ASH, "Server starting"),
            MinecraftServerState::Stopping => (ASH, true, ASH, "Server stopping"),
            MinecraftServerState::Offline => (EMBER, false, EMBER, "Server offline"),
            MinecraftServerState::Unknown => (MIASMA, false, MIASMA, "Status unknown"),
        }
    };

    let online_count = if app.user.is_none() {
        None
    } else {
        app.server_status.players.online
    };
    let players =
        if app.user.is_none() || app.server_status.server.state != MinecraftServerState::Online {
            &[][..]
        } else {
            &app.server_status.players.list[..]
        };
    let shown_players: Vec<_> = players.iter().take(8).collect();
    let extra_players = players.len().saturating_sub(8);
    let presence_detail: Option<&str> = if app.user.is_none() {
        Some("Sign in to see the server status.")
    } else {
        match app.server_status.server.state {
            MinecraftServerState::Online => {
                if online_count == Some(0) {
                    Some("No one is online right now.")
                } else {
                    None
                }
            }
            MinecraftServerState::Starting => {
                Some("The server is starting. It should be ready by the time the game loads.")
            }
            MinecraftServerState::Stopping => {
                Some("The server is shutting down, maybe for a restart.")
            }
            MinecraftServerState::Offline => Some(
                "The server is down. You can start the game, but you can't join until it's back.",
            ),
            MinecraftServerState::Unknown => {
                Some("Couldn't check the server just now. You can still start the game.")
            }
        }
    };

    let ram_gb = app.settings.allocated_ram_gb.round() as i32;
    let folder_display = display_game_dir(&app.directory_status, &app.settings.game_dir);
    let reduced_motion = prefers_reduced_motion();
    let play_indeterminate =
        app.sync_progress.total_bytes == 0 && app.sync_progress.total_files == 0 && pct < 1.0;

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
        .gap(px(16.0))
        // .play-hero
        .child(
            div()
                .relative()
                .w_full()
                .min_w_0()
                .min_h_0()
                .flex_1()
                .overflow_hidden()
                .border_1()
                .border_color(rgba(HAIRLINE))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(rgb(0x241a3a), 0.6),
                    linear_color_stop(rgb(DUSK), 1.0),
                ))
                // Upper sky gradient (#141026 -> #241a3a over top 60%)
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(gpui::relative(0.60))
                        .bg(linear_gradient(
                            180.0,
                            linear_color_stop(rgb(VAULT), 0.0),
                            linear_color_stop(rgb(0x241a3a), 1.0),
                        )),
                )
                // Stars background
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(gpui::relative(0.70))
                        .child(
                            svg()
                                .data(ICON_HERO_STARS)
                                .w_full()
                                .h_full()
                                .text_color(rgb(BONE)),
                        ),
                )
                // Warm gilt bottom glow
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(gpui::relative(0.55))
                        .bg(linear_gradient(
                            0.0,
                            linear_color_stop(rgba(0xe2b45c29), 0.0),
                            linear_color_stop(rgba(0xe2b45c00), 1.0),
                        )),
                )
                // Mist container (.hero-mist)
                .child(
                    div()
                        .absolute()
                        .bottom(px(-56.0))
                        .left_0()
                        .right_0()
                        .h(px(240.0))
                        .overflow_hidden()
                        .child({
                            let mist = div()
                                .id("hero-mist-1")
                                .absolute()
                                .top_0()
                                .left_0()
                                .w(px(2400.0))
                                .h(px(240.0))
                                .opacity(0.50)
                                .child(img(hero_mist_slow_image()).w(px(2400.0)).h(px(240.0)));
                            if reduced_motion || !app.is_window_visible() {
                                mist.into_any_element()
                            } else {
                                mist.with_animation(
                                    "mist-drift-1",
                                    Animation::new(Duration::from_secs(160)).repeat(),
                                    |el, t| el.left(px(-1200.0 * t)),
                                )
                                .into_any_element()
                            }
                        })
                        .child({
                            let mist = div()
                                .id("hero-mist-2")
                                .absolute()
                                .top_0()
                                .left_0()
                                .w(px(2400.0))
                                .h(px(240.0))
                                .opacity(0.32)
                                .child(img(hero_mist_fast_image()).w(px(2400.0)).h(px(240.0)));
                            if reduced_motion || !app.is_window_visible() {
                                mist.into_any_element()
                            } else {
                                mist.with_animation(
                                    "mist-drift-2",
                                    Animation::new(Duration::from_secs(95)).repeat(),
                                    |el, t| el.left(px(-1200.0 * t)),
                                )
                                .into_any_element()
                            }
                        }),
                )
                // Foreground content: top-aligned vertical stack matching Electron .play-hero
                .child(
                    div()
                        .relative()
                        .size_full()
                        .w_full()
                        .min_w_0()
                        .min_h_0()
                        .px(px(48.0))
                        .py(px(44.0))
                        .flex()
                        .flex_col()
                        .justify_start()
                        .gap(px(28.0))
                        // h1.play-title
                        .child(
                            div()
                                .mt(px(10.0))
                                .flex()
                                .items_baseline()
                                .font_family(FONT_DISPLAY)
                                .text_size(px(72.0))
                                .line_height(px(68.4))
                                .child(div().text_color(rgb(BONE)).child("Lampas "))
                                .child(div().italic().text_color(rgb(GILT_BRIGHT)).child("2")),
                        )
                        // #server-presence
                        .child(
                            div()
                                .id("server-presence")
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .size(px(8.0))
                                                .flex_shrink_0()
                                                .rounded_full()
                                                .when(!dot_ring, |d| d.bg(rgb(dot_color)))
                                                .when(dot_ring, |d| {
                                                    d.border_1().border_color(rgb(dot_color))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .font_family(FONT_SANS)
                                                .font_weight(FontWeight::NORMAL)
                                                .text_size(px(15.0))
                                                .text_color(rgb(state_color))
                                                .child(presence_label),
                                        )
                                        .when_some(online_count, |row, count| {
                                            let noun =
                                                if count == 1 { "player" } else { "players" };
                                            row.child(
                                                div()
                                                    .font_family(FONT_SANS)
                                                    .text_size(px(15.0))
                                                    .text_color(rgb(ASH))
                                                    .child(format!("· {count} {noun}")),
                                            )
                                        }),
                                )
                                .when(!shown_players.is_empty(), |box_el| {
                                    let names_joined = shown_players
                                        .iter()
                                        .map(|p| p.username.as_str())
                                        .collect::<Vec<_>>()
                                        .join(", ");
                                    let names_line = if extra_players > 0 {
                                        format!("{names_joined} and {extra_players} more")
                                    } else {
                                        names_joined
                                    };
                                    box_el.child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .children(
                                                        shown_players.iter().enumerate().map(
                                                            |(i, p)| {
                                                                let init = p
                                                                    .username
                                                                    .chars()
                                                                    .next()
                                                                    .unwrap_or('?')
                                                                    .to_uppercase()
                                                                    .to_string();
                                                                div()
                                                                    .when(i > 0, |d| d.ml(px(-6.0)))
                                                                    .size(px(26.0))
                                                                    .rounded_full()
                                                                    .bg(rgb(DUSK))
                                                                    .border_2()
                                                                    .border_color(rgb(VAULT))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .font_family(FONT_MONO)
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_size(px(11.0))
                                                                    .text_color(rgb(BONE))
                                                                    .child(init)
                                                            },
                                                        ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .ml(px(10.0))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .font_family(FONT_SANS)
                                                    .text_size(px(14.0))
                                                    .text_color(rgb(ASH))
                                                    .truncate()
                                                    .child(names_line),
                                            ),
                                    )
                                })
                                .when_some(presence_detail, |box_el, detail| {
                                    box_el.child(
                                        div()
                                            .font_family(FONT_SANS)
                                            .text_size(px(14.0))
                                            .text_color(rgb(ASH))
                                            .child(detail),
                                    )
                                }),
                        )
                        // .launch-panel
                        .child(
                            div()
                                .w_full()
                                .max_w(px(520.0))
                                .flex()
                                .flex_col()
                                .gap(px(12.0))
                                // .launch-actions
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_stretch()
                                        .gap(px(10.0))
                                        .child(render_play_button(app, reduced_motion, cx))
                                        .when(app.game_running, |row| {
                                            let stopping = app.actions.stopping_game;
                                            let stop_btn = div()
                                                .id("btn-stop-game")
                                                .h(px(52.0))
                                                .px(px(24.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .gap(px(8.0))
                                                .border_1()
                                                .border_color(rgb(MIASMA_DEEP))
                                                .bg(rgba(0x00000000))
                                                .text_color(rgb(MIASMA))
                                                .font_family(FONT_SANS)
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_size(px(14.0))
                                                .whitespace_nowrap();
                                            let stop_btn = if stopping {
                                                stop_btn
                                                    .opacity(0.65)
                                                    .cursor_default()
                                                    .child(busy_dot(
                                                        "btn-stop-game-busy-dot",
                                                        8.0,
                                                        MIASMA,
                                                        reduced_motion,
                                                    ))
                                                    .child("Stopping…")
                                            } else {
                                                stop_btn
                                                    .cursor_pointer()
                                                    .hover(|s| {
                                                        s.border_color(rgb(MIASMA))
                                                            .bg(rgb(MIASMA))
                                                            .text_color(rgb(VAULT_DEEP))
                                                    })
                                                    .active(|s| s.opacity(0.9))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.trigger_stop_game(cx);
                                                    }))
                                                    .child("Stop")
                                            };
                                            row.child(stop_btn)
                                        }),
                                )
                                .when(is_syncing, |el| {
                                    el.child(
                                        div()
                                            .id("progress-container")
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .w_full()
                                                    .min_w_0()
                                                    .flex()
                                                    .items_baseline()
                                                    .justify_between()
                                                    .gap(px(12.0))
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .font_family(FONT_SANS)
                                                            .text_size(px(14.0))
                                                            .text_color(rgb(BONE))
                                                            .child(describe_sync_progress(
                                                                &app.sync_progress,
                                                            )),
                                                    )
                                                    .when(!play_indeterminate, |row| {
                                                        row.child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .font_family(FONT_MONO)
                                                                .text_size(px(13.0))
                                                                .text_color(rgb(ASH))
                                                                .child(format!("{pct:.0}%")),
                                                        )
                                                    }),
                                            )
                                            .child(maraha_progress_bar(
                                                "play-sync-progress-fill",
                                                4.0,
                                                pct as f32,
                                                play_indeterminate,
                                                reduced_motion,
                                                false,
                                            )),
                                    )
                                })
                                .when(!is_syncing, |el| {
                                    el.when_some(app.launch_error.as_ref(), |el, err| {
                                        el.child(
                                            div()
                                                .id("launch-error")
                                                .w_full()
                                                .min_w_0()
                                                .px_4()
                                                .py_3()
                                                .bg(rgba(0x14102699))
                                                .border_l_2()
                                                .border_color(rgb(MIASMA))
                                                .flex()
                                                .flex_col()
                                                .gap_3()
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .flex()
                                                        .flex_col()
                                                        .gap_0p5()
                                                        .child(
                                                            div()
                                                                .font_family(FONT_SANS)
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_size(px(14.0))
                                                                .text_color(rgb(MIASMA))
                                                                .child("Minecraft didn't start"),
                                                        )
                                                        .child(
                                                            div()
                                                                .font_family(FONT_SANS)
                                                                .text_size(px(14.0))
                                                                .text_color(rgba(0xece6dae6))
                                                                .child(err.clone()),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_wrap()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            btn_secondary_state(
                                                                "btn-err-logs",
                                                                "View logs",
                                                                ButtonVisual::Enabled,
                                                            )
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.active_view =
                                                                        ActiveView::Console;
                                                                    cx.notify();
                                                                },
                                                            )),
                                                        )
                                                        .child({
                                                            let diag_busy =
                                                                app.actions.is_diagnostics_busy();
                                                            let btn = btn_secondary_state(
                                                                "btn-err-diagnostics",
                                                                "Send diagnostics",
                                                                if diag_busy {
                                                                    ButtonVisual::Disabled
                                                                } else {
                                                                    ButtonVisual::Enabled
                                                                },
                                                            );
                                                            if !diag_busy {
                                                                btn.on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.open_diagnostics_modal(
                                                                            cx,
                                                                        );
                                                                    },
                                                                ))
                                                            } else {
                                                                btn
                                                            }
                                                        })
                                                        .when(app.launch_error_can_repair, |row| {
                                                            let repair_busy = app
                                                                .actions
                                                                .is_global_mutation_busy(
                                                                    app.game_running,
                                                                    app.is_operation_busy,
                                                                );
                                                            let state = if repair_busy {
                                                                ButtonVisual::Disabled
                                                            } else {
                                                                ButtonVisual::Enabled
                                                            };
                                                            let btn = btn_secondary_state(
                                                                "btn-err-repair",
                                                                "Repair and try again",
                                                                state,
                                                            );
                                                            let btn = if !repair_busy {
                                                                btn.on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.trigger_launch(
                                                                            true, cx,
                                                                        );
                                                                    },
                                                                ))
                                                            } else {
                                                                btn
                                                            };
                                                            row.child(btn)
                                                        }),
                                                ),
                                        )
                                    })
                                })
                                // .launch-wiki
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .font_family(FONT_SANS)
                                        .text_size(px(14.0))
                                        .child(div().text_color(rgb(ASH)).child("New here?"))
                                        .child({
                                            let wiki_url = "https://wiki.lampas.town/";
                                            let wiki_pending = app
                                                .actions
                                                .is_open_pending(&open_url_key(wiki_url));
                                            let lnk = div()
                                                .id("lnk-play-wiki")
                                                .text_color(rgb(BONE))
                                                .border_b_1()
                                                .border_color(rgba(HAIRLINE));
                                            if wiki_pending {
                                                lnk.opacity(0.55)
                                                    .cursor_default()
                                                    .child("Opening wiki…")
                                            } else {
                                                lnk.hover(|s| {
                                                    s.text_color(rgb(GILT)).border_color(rgb(GILT))
                                                })
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.open_external_url(
                                                        "https://wiki.lampas.town/",
                                                        cx,
                                                    );
                                                }))
                                                .child("Read the player wiki")
                                            }
                                        }),
                                ),
                        ),
                ),
        )
        // .play-footer
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .px_0p5()
                .flex()
                .items_center()
                .gap(px(28.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(11.0))
                                .text_color(rgb(ASH))
                                .child("MEMORY"),
                        )
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(14.0))
                                .text_color(rgb(BONE))
                                .child(format!("{ram_gb} GB RAM")),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(FONT_SANS)
                                .text_size(px(11.0))
                                .text_color(rgb(ASH))
                                .child("FOLDER"),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .max_w(px(460.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_middle()
                                .font_family(FONT_SANS)
                                .text_size(px(14.0))
                                .text_color(rgb(BONE))
                                .child(folder_display),
                        )
                        .child({
                            let dir_pending = app.actions.is_open_pending(open_location_key(
                                lampas_launcher_core::types::KnownLocationId::GameDir,
                            ));
                            let btn = div().id("btn-play-open-dir").flex_shrink_0().p_1();
                            if dir_pending {
                                btn.opacity(0.45).cursor_default().child(icon_svg(
                                    ICON_EXTERNAL_OPEN,
                                    14.0,
                                    ASH,
                                ))
                            } else {
                                btn.cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_known_location(
                                            lampas_launcher_core::types::KnownLocationId::GameDir,
                                            cx,
                                        );
                                    }))
                                    .child(icon_svg(ICON_EXTERNAL_OPEN, 14.0, ASH))
                            }
                        }),
                )
                .child(
                    div()
                        .id("btn-change-in-settings")
                        .ml_auto()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .font_family(FONT_SANS)
                        .text_size(px(14.0))
                        .text_color(rgb(ASH))
                        .hover(|s| s.text_color(rgb(BONE)))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_view = ActiveView::Settings;
                            cx.notify();
                        }))
                        .child("Change in settings"),
                ),
        )
}

fn render_play_button(
    app: &LauncherApp,
    reduced_motion: bool,
    cx: &mut Context<LauncherApp>,
) -> impl IntoElement {
    let display = resolve_play_button(
        app.user.is_some(),
        app.game_running,
        app.is_operation_busy,
        &app.sync_progress,
        &app.actions,
    );

    match display {
        PlayButtonDisplay::Playing => div()
            .id("btn-play")
            .flex_1()
            .h(px(52.0))
            .min_w(px(170.0))
            .px(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(rgba(0xe2b45c80))
            .bg(rgba(0x00000000))
            .text_color(rgb(GILT))
            .font_family(FONT_SANS)
            .font_weight(FontWeight::BOLD)
            .text_size(px(20.0))
            .cursor_default()
            .child("Playing"),
        PlayButtonDisplay::Busy(label) => div()
            .id("btn-play")
            .flex_1()
            .h(px(52.0))
            .min_w(px(170.0))
            .px(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .border_1()
            .border_color(rgb(GILT))
            .bg(rgb(GILT))
            .opacity(0.72)
            .text_color(rgb(VAULT))
            .font_family(FONT_SANS)
            .font_weight(FontWeight::BOLD)
            .text_size(px(20.0))
            .cursor_default()
            .child(busy_dot("btn-play-busy-dot", 9.0, VAULT, reduced_motion))
            .child(label),
        PlayButtonDisplay::Disabled(label) => div()
            .id("btn-play")
            .flex_1()
            .h(px(52.0))
            .min_w(px(170.0))
            .px(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(rgb(GILT))
            .bg(rgb(GILT))
            .opacity(0.45)
            .text_color(rgb(VAULT))
            .font_family(FONT_SANS)
            .font_weight(FontWeight::BOLD)
            .text_size(px(20.0))
            .cursor_default()
            .child(label),
        PlayButtonDisplay::Ready(label) => div()
            .id("btn-play")
            .flex_1()
            .h(px(52.0))
            .min_w(px(170.0))
            .px(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(rgb(GILT))
            .bg(rgb(GILT))
            .hover(|s| s.bg(rgb(GILT_BRIGHT)).border_color(rgb(GILT_BRIGHT)))
            .active(|s| s.opacity(0.92))
            .text_color(rgb(VAULT))
            .font_family(FONT_SANS)
            .font_weight(FontWeight::BOLD)
            .text_size(px(20.0))
            .cursor_pointer()
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                let force_repair = event.modifiers().shift || event.modifiers().control;
                this.trigger_launch(force_repair, cx);
            }))
            .child(label),
    }
}

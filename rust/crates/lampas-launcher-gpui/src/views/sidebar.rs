use gpui::{Context, FontWeight, div, prelude::*, px, rgb, rgba};
use lampas_launcher_core::types::{AuthStorageBackend, MinecraftServerState, UpdateSource};

use crate::app_state::{ActiveView, LauncherApp};
use crate::theme::{
    ASH, BONE, DUSK_RAISED, EMBER, FONT_MONO, FONT_SANS, GILT, GILT_BRIGHT, HAIRLINE, MIASMA,
    VAULT, VAULT_DEEP, card,
};

pub fn render_sidebar(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let nav_item = |id: &'static str, label: &'static str, view: ActiveView| {
        let active = app.active_view == view;
        div()
            .id(id)
            .px_3()
            .py_2()
            .border_1()
            .border_color(if active { rgb(GILT) } else { rgba(HAIRLINE) })
            .bg(if active {
                rgb(DUSK_RAISED)
            } else {
                rgb(VAULT_DEEP)
            })
            .text_color(if active { rgb(BONE) } else { rgb(ASH) })
            .hover(|s| s.bg(rgb(DUSK_RAISED)).text_color(rgb(BONE)))
            .font_family(FONT_SANS)
            .font_weight(FontWeight::MEDIUM)
            .text_size(px(14.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.active_view = view;
                if view == ActiveView::Console {
                    this.rebuild_log_filter();
                }
                cx.notify();
            }))
            .child(label)
    };

    let (dot_color, state_label) = match app.server_status.server.state {
        MinecraftServerState::Online => (MIASMA, "Online"),
        MinecraftServerState::Starting => (GILT, "Starting"),
        MinecraftServerState::Stopping => (GILT, "Stopping"),
        MinecraftServerState::Offline => (EMBER, "Offline"),
        MinecraftServerState::Unknown => (ASH, "Unknown"),
    };
    let players = &app.server_status.players.list;
    let online_count = app
        .server_status
        .players
        .online
        .unwrap_or(players.len() as u32);
    let shown_players = players.iter().take(8);
    let extra_players = players.len().saturating_sub(8);

    div()
        .w(px(230.0))
        .h_full()
        .bg(rgb(VAULT_DEEP))
        .border_r_1()
        .border_color(rgba(HAIRLINE))
        .p_3()
        .flex()
        .flex_col()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(px(10.0))
                        .text_color(rgb(ASH))
                        .mb_1()
                        .child("MARAHA · SKY CITY"),
                )
                .child(nav_item("nav-play", "Play", ActiveView::Play))
                .child(nav_item("nav-mods", "Mods", ActiveView::Mods))
                .child(nav_item(
                    "nav-packs",
                    "Resource Packs",
                    ActiveView::ResourcePacks,
                ))
                .child(nav_item("nav-console", "Console", ActiveView::Console))
                .child(nav_item("nav-settings", "Settings", ActiveView::Settings)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                // Server Status Card
                .child(
                    card()
                        .p_2p5()
                        .bg(rgb(VAULT))
                        .flex()
                        .flex_col()
                        .gap_1p5()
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
                                                .size(px(8.0))
                                                .rounded_full()
                                                .bg(rgb(dot_color)),
                                        )
                                        .child(
                                            div()
                                                .font_family(FONT_MONO)
                                                .text_size(px(11.0))
                                                .text_color(rgb(BONE))
                                                .child(state_label),
                                        ),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(11.0))
                                        .text_color(rgb(MIASMA))
                                        .child(format!("{online_count} online")),
                                ),
                        )
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(10.0))
                                .text_color(rgb(ASH))
                                .child("play.lampas.town"),
                        )
                        .when(!players.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(shown_players.map(|p| {
                                        let initial = p
                                            .username
                                            .chars()
                                            .next()
                                            .unwrap_or('?')
                                            .to_uppercase()
                                            .to_string();
                                        div()
                                            .size(px(20.0))
                                            .rounded_full()
                                            .bg(rgb(DUSK_RAISED))
                                            .border_1()
                                            .border_color(rgba(HAIRLINE))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .font_family(FONT_MONO)
                                            .text_size(px(10.0))
                                            .text_color(rgb(BONE))
                                            .child(initial)
                                    }))
                                    .when(extra_players > 0, |row| {
                                        row.child(
                                            div()
                                                .font_family(FONT_MONO)
                                                .text_size(px(10.0))
                                                .text_color(rgb(ASH))
                                                .self_center()
                                                .child(format!("and {extra_players} more")),
                                        )
                                    }),
                            )
                        }),
                )
                // Update Card
                .when_some(app.update_info.as_ref(), |el, upd| {
                    let action_label = match upd.source {
                        UpdateSource::Store => "Open Store",
                        UpdateSource::Github => "View Release",
                    };
                    let url = upd.release_url.clone().unwrap_or_else(|| {
                        "ms-windows-store://pdp/?ProductId=9P9WWSV7L7RS".into()
                    });
                    el.child(
                        card()
                            .p_2p5()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_family(FONT_MONO)
                                            .text_size(px(10.0))
                                            .text_color(rgb(MIASMA))
                                            .child(format!("Update v{}", upd.version)),
                                    )
                                    .child(
                                        div()
                                            .font_family(FONT_SANS)
                                            .text_size(px(12.0))
                                            .text_color(rgb(ASH))
                                            .child("Available"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("btn-open-update")
                                    .px_2()
                                    .py_1()
                                    .border_1()
                                    .border_color(rgb(MIASMA))
                                    .text_color(rgb(MIASMA))
                                    .font_family(FONT_MONO)
                                    .text_size(px(10.0))
                                    .cursor_pointer()
                                    .on_click(move |_, _, cx| {
                                        cx.open_url(&url);
                                    })
                                    .child(action_label),
                            ),
                    )
                })
                // Auth Card
                .child(render_auth_card(app, cx)),
        )
}

fn render_auth_card(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    match &app.user {
        None => card().p_2p5().flex().flex_col().gap_2().child(
            div()
                .id("btn-sign-in")
                .w_full()
                .py_2()
                .bg(rgb(GILT))
                .hover(|s| s.bg(rgb(GILT_BRIGHT)))
                .text_color(rgb(VAULT_DEEP))
                .font_family(FONT_SANS)
                .font_weight(FontWeight::BOLD)
                .text_size(px(13.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.trigger_sign_in(cx);
                }))
                .child("Sign in with Lampas Portal"),
        ),
        Some(user) => {
            let initial = user
                .name
                .chars()
                .next()
                .unwrap_or('L')
                .to_uppercase()
                .to_string();
            let role_tag = if user.is_admin {
                "Admin"
            } else if user.is_tech {
                "Tech"
            } else {
                "Member"
            };
            let persistence_warn = app.auth_status.session_only
                || !app.auth_status.persistence_available
                || app.auth_status.backend == AuthStorageBackend::SessionOnly;

            card()
                .p_2p5()
                .flex()
                .flex_col()
                .gap_2()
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
                                        .size(px(28.0))
                                        .rounded_full()
                                        .bg(rgb(VAULT_DEEP))
                                        .border_1()
                                        .border_color(rgb(GILT))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .font_family(FONT_MONO)
                                        .text_size(px(12.0))
                                        .text_color(rgb(BONE))
                                        .child(initial),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .font_family(FONT_SANS)
                                                .font_weight(FontWeight::BOLD)
                                                .text_size(px(13.0))
                                                .text_color(rgb(BONE))
                                                .child(user.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .font_family(FONT_MONO)
                                                .text_size(px(10.0))
                                                .text_color(rgb(MIASMA))
                                                .child(role_tag),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .id("btn-sign-out")
                                .px_2()
                                .py_1()
                                .border_1()
                                .border_color(rgba(HAIRLINE))
                                .text_color(rgb(ASH))
                                .hover(|s| s.text_color(rgb(BONE)).border_color(rgb(GILT)))
                                .font_family(FONT_MONO)
                                .text_size(px(10.0))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.trigger_sign_out(cx);
                                }))
                                .child("Sign Out"),
                        ),
                )
                .when(persistence_warn, |el| {
                    el.child(
                        div()
                            .px_2()
                            .py_1()
                            .bg(rgb(VAULT_DEEP))
                            .border_1()
                            .border_color(rgb(MIASMA))
                            .font_family(FONT_MONO)
                            .text_size(px(10.0))
                            .text_color(rgb(MIASMA))
                            .child("Session-only: keyring unavailable"),
                    )
                })
        }
    }
}

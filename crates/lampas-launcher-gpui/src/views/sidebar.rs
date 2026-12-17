use gpui::{Context, FontWeight, div, img, prelude::*, px, rgb, rgba};
use lampas_launcher_core::types::{AuthStorageBackend, UpdateSource};

use crate::action_guard::open_url_key;
use crate::app_state::{ActiveView, LauncherApp};
use crate::assets::{
    ICON_EXTERNAL_SM, ICON_LOGIN, ICON_LOGOUT, ICON_NAV_LOGS, ICON_NAV_MODS, ICON_NAV_PLAY,
    ICON_NAV_RESOURCES, ICON_NAV_SETTINGS, ICON_NAV_WIKI, icon_svg,
};
use crate::theme::{
    ASH, BONE, DUSK, FONT_SANS, GILT, GILT_BRIGHT, HAIRLINE, MIASMA, VAULT, VAULT_DEEP, busy_dot,
};
use crate::utils::prefers_reduced_motion;

pub fn render_sidebar(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let nav_item =
        |id: &'static str, label: &'static str, icon: &'static [u8], view: ActiveView| {
            let active = app.active_view == view;
            let icon_color = if active { GILT } else { ASH };
            div()
                .id(id)
                .pl(px(14.0))
                .py(px(7.0))
                .border_l_1()
                .border_color(if active { rgb(GILT) } else { rgba(0x00000000) })
                .flex()
                .items_center()
                .gap(px(12.0))
                .text_color(if active { rgb(BONE) } else { rgb(ASH) })
                .hover(|s| s.text_color(rgb(BONE)))
                .font_family(FONT_SANS)
                .font_weight(FontWeight::NORMAL)
                .text_size(px(15.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active_view = view;
                    if view == ActiveView::ResourcePacks {
                        this.refresh_content_after_sync(cx);
                    }
                    cx.notify();
                }))
                .child(icon_svg(icon, 16.0, icon_color))
                .child(label)
        };

    div()
        .w(px(230.0))
        .flex_shrink_0()
        .overflow_hidden()
        .h_full()
        .bg(rgb(VAULT))
        .border_r_1()
        .border_color(rgba(HAIRLINE))
        .pt(px(28.0))
        .pb(px(20.0))
        .px(px(20.0))
        .flex()
        .flex_col()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(24.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(nav_item(
                            "nav-play",
                            "Play",
                            ICON_NAV_PLAY,
                            ActiveView::Play,
                        ))
                        .child(nav_item(
                            "nav-mods",
                            "Mods",
                            ICON_NAV_MODS,
                            ActiveView::Mods,
                        ))
                        .child(nav_item(
                            "nav-packs",
                            "Resource packs",
                            ICON_NAV_RESOURCES,
                            ActiveView::ResourcePacks,
                        ))
                        .child(nav_item(
                            "nav-console",
                            "Logs",
                            ICON_NAV_LOGS,
                            ActiveView::Console,
                        ))
                        .child(nav_item(
                            "nav-settings",
                            "Settings",
                            ICON_NAV_SETTINGS,
                            ActiveView::Settings,
                        )),
                )
                .child(
                    div()
                        .pt(px(16.0))
                        .border_t_1()
                        .border_color(rgba(HAIRLINE))
                        .child({
                            let wiki_pending = app
                                .actions
                                .is_open_pending(&open_url_key("https://wiki.lampas.town/"));
                            let nav = div()
                                .id("nav-wiki")
                                .pl(px(14.0))
                                .py(px(7.0))
                                .border_l_1()
                                .border_color(rgba(0x00000000))
                                .flex()
                                .items_center()
                                .gap(px(12.0))
                                .text_color(rgb(ASH))
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::NORMAL)
                                .text_size(px(15.0));
                            if wiki_pending {
                                nav.opacity(0.55)
                                    .cursor_default()
                                    .child(icon_svg(ICON_NAV_WIKI, 16.0, ASH))
                                    .child("Opening…")
                            } else {
                                nav.hover(|s| s.text_color(rgb(BONE)))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_external_url("https://wiki.lampas.town/", cx);
                                    }))
                                    .child(icon_svg(ICON_NAV_WIKI, 16.0, ASH))
                                    .child("Wiki")
                                    .child(div().ml(px(-6.0)).opacity(0.7).child(icon_svg(
                                        ICON_EXTERNAL_SM,
                                        12.0,
                                        ASH,
                                    )))
                            }
                        }),
                ),
        )
        .child(
            div()
                .id("user-section")
                .pt_4()
                .border_t_1()
                .border_color(rgba(HAIRLINE))
                .flex()
                .flex_col()
                .gap_3()
                .when_some(app.update_info.as_ref(), |el, upd| {
                    let is_store = upd.source == UpdateSource::Store;
                    let action_label = if is_store { "Open Store" } else { "Download" };
                    let subtitle = if is_store {
                        format!("Version {}", upd.version)
                    } else {
                        format!("Version {} · What's new", upd.version)
                    };
                    let download_url = upd
                        .download_url
                        .clone()
                        .or_else(|| upd.release_url.clone())
                        .unwrap_or_else(|| {
                            "https://github.com/justbecauseph/lampas-launcher/releases/latest"
                                .into()
                        });
                    let release_url = (!is_store).then(|| upd.release_url.clone()).flatten();

                    el.child(
                        div()
                            .id("update-card")
                            .mb(px(4.0))
                            .px(px(14.0))
                            .py(px(12.0))
                            .bg(rgba(0x14102699))
                            .border_l_2()
                            .border_color(rgba(0xe2b45c99))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_family(FONT_SANS)
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(14.0))
                                            .text_color(rgb(GILT))
                                            .child("Update available"),
                                    )
                                    .child({
                                        let sub = div()
                                            .id("update-whats-new")
                                            .font_family(FONT_SANS)
                                            .text_size(px(13.0))
                                            .text_color(rgb(ASH));
                                        if let Some(rel_url) = release_url {
                                            sub.cursor_pointer()
                                                .hover(|s| s.text_color(rgb(BONE)))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_external_url(rel_url.clone(), cx);
                                                }))
                                                .child(subtitle)
                                        } else {
                                            sub.child(subtitle)
                                        }
                                    }),
                            )
                            .child({
                                let update_key = if is_store {
                                    "store-listing".to_string()
                                } else {
                                    open_url_key(&download_url)
                                };
                                let pending = app.actions.is_open_pending(&update_key);
                                let btn = div()
                                    .id("btn-open-update")
                                    .w_full()
                                    .py(px(6.0))
                                    .px(px(12.0))
                                    .border_1()
                                    .border_color(rgba(0xe2b45c99))
                                    .text_color(rgb(GILT))
                                    .font_family(FONT_SANS)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(13.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(8.0));
                                if pending {
                                    btn.opacity(0.65)
                                        .cursor_default()
                                        .child(busy_dot(
                                            "btn-open-update-busy-dot",
                                            7.0,
                                            GILT,
                                            prefers_reduced_motion(),
                                        ))
                                        .child("Opening…")
                                } else {
                                    btn.hover(|s| s.bg(rgb(GILT)).text_color(rgb(VAULT)))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if is_store {
                                                this.open_store_listing(cx);
                                            } else {
                                                this.open_external_url(download_url.clone(), cx);
                                            }
                                        }))
                                        .child(action_label)
                                }
                            }),
                    )
                })
                .child(render_auth_card(app, cx))
                .child(
                    div()
                        .mt(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(16.0))
                        .font_family(FONT_SANS)
                        .text_size(px(13.0))
                        .text_color(rgb(ASH))
                        .child({
                            let privacy_pending = app
                                .actions
                                .is_open_pending(&open_url_key("https://dev.lampas.town/privacy"));
                            let lnk = div().id("lnk-privacy");
                            if privacy_pending {
                                lnk.opacity(0.45).cursor_default().child("Privacy")
                            } else {
                                lnk.cursor_pointer()
                                    .hover(|s| s.text_color(rgb(BONE)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_external_url(
                                            "https://dev.lampas.town/privacy",
                                            cx,
                                        );
                                    }))
                                    .child("Privacy")
                            }
                        })
                        .child({
                            let terms_pending = app
                                .actions
                                .is_open_pending(&open_url_key("https://dev.lampas.town/terms"));
                            let lnk = div().id("lnk-terms");
                            if terms_pending {
                                lnk.opacity(0.45).cursor_default().child("Terms")
                            } else {
                                lnk.cursor_pointer()
                                    .hover(|s| s.text_color(rgb(BONE)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_external_url("https://dev.lampas.town/terms", cx);
                                    }))
                                    .child("Terms")
                            }
                        }),
                ),
        )
}

fn render_auth_card(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    match &app.user {
        None => {
            let base = div()
                .id("btn-login")
                .w_full()
                .h(px(36.0))
                .border_1()
                .border_color(rgba(0xece6da3d))
                .text_color(rgb(BONE))
                .font_family(FONT_SANS)
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(14.0))
                .flex()
                .items_center()
                .justify_center()
                .gap_2();
            if app.actions.signing_in {
                base.opacity(0.7)
                    .cursor_default()
                    .child(busy_dot(
                        "btn-login-busy-dot",
                        8.0,
                        BONE,
                        prefers_reduced_motion(),
                    ))
                    .child("Signing in…")
                    .into_any_element()
            } else if app.actions.signing_out {
                base.opacity(0.45)
                    .cursor_default()
                    .child(icon_svg(ICON_LOGIN, 16.0, BONE))
                    .child("Sign in")
                    .into_any_element()
            } else {
                base.hover(|s| {
                    s.border_color(rgba(0xe2b45c99))
                        .text_color(rgb(GILT_BRIGHT))
                })
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.trigger_sign_in(cx);
                }))
                .child(icon_svg(ICON_LOGIN, 16.0, BONE))
                .child("Sign in")
                .into_any_element()
            }
        }
        Some(user) => {
            let display_name = user
                .minecraft_username
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&user.name)
                .to_string();
            let initial = display_name
                .chars()
                .next()
                .unwrap_or('L')
                .to_uppercase()
                .to_string();
            let (role_tag, role_accent) = if user.is_admin {
                ("ADMINISTRATOR", true)
            } else if user.is_tech {
                ("TECH TEAM", true)
            } else {
                ("MEMBER", false)
            };
            let persistence_warn = app.auth_status.session_only
                || !app.auth_status.persistence_available
                || app.auth_status.backend == AuthStorageBackend::SessionOnly;

            div()
                .id("user-card")
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2p5()
                                .child(match app.avatar_image.as_ref() {
                                    Some(image) => img(image.clone())
                                        .size(px(32.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .border_1()
                                        .border_color(rgba(HAIRLINE))
                                        .into_any_element(),
                                    None => div()
                                        .size(px(32.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(rgb(DUSK))
                                        .border_1()
                                        .border_color(rgba(HAIRLINE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .font_family(FONT_SANS)
                                        .text_size(px(13.0))
                                        .text_color(rgb(BONE))
                                        .child(initial)
                                        .into_any_element(),
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .items_start()
                                        .gap_1()
                                        .child(
                                            div()
                                                .font_family(FONT_SANS)
                                                .font_weight(FontWeight::NORMAL)
                                                .text_size(px(14.0))
                                                .text_color(rgb(BONE))
                                                .truncate()
                                                .child(display_name),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.0))
                                                .border_1()
                                                .border_color(if role_accent {
                                                    rgba(0xe2b45c80)
                                                } else {
                                                    rgba(HAIRLINE)
                                                })
                                                .font_family(FONT_SANS)
                                                .text_size(px(11.0))
                                                .line_height(px(15.0))
                                                .text_color(if role_accent {
                                                    rgb(GILT)
                                                } else {
                                                    rgb(ASH)
                                                })
                                                .child(role_tag),
                                        ),
                                ),
                        )
                        .child({
                            let sign_out_locked = app.actions.signing_out || app.actions.launching;
                            let btn = div().id("btn-sign-out").flex_shrink_0().p(px(6.0));
                            if sign_out_locked {
                                btn.opacity(0.45).cursor_default().child(icon_svg(
                                    ICON_LOGOUT,
                                    16.0,
                                    ASH,
                                ))
                            } else {
                                btn.hover(|s| s.text_color(rgb(BONE)))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.trigger_sign_out(cx);
                                    }))
                                    .child(icon_svg(ICON_LOGOUT, 16.0, ASH))
                            }
                        }),
                )
                .when(persistence_warn, |el| {
                    el.child(
                        div()
                            .px_2()
                            .py_1()
                            .bg(rgb(VAULT_DEEP))
                            .border_1()
                            .border_color(rgb(MIASMA))
                            .font_family(FONT_SANS)
                            .text_size(px(12.0))
                            .text_color(rgb(MIASMA))
                            .child("Session only (won't stay signed in)"),
                    )
                })
                .into_any_element()
        }
    }
}

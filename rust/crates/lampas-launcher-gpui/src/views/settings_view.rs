use gpui::{Context, FontWeight, div, prelude::*, px, rgb, rgba};
use lampas_launcher_core::policy_config::java_args_policy::{classify_java_args, parse_java_args};
use lampas_launcher_core::types::{KnownLocationId, SelectedChannel, UpdateSettingsDto};

use crate::app_state::{ActiveModal, LauncherApp};
use crate::theme::{
    ASH, BONE, DUSK_RAISED, EMBER, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, HAIRLINE, MIASMA,
    VAULT, VAULT_DEEP, card, pill,
};

pub fn render_settings_view(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let ram = app.settings.allocated_ram_gb as i32;
    let channel_btn = |id: &'static str, label: &'static str, ch: SelectedChannel| {
        pill(label, app.settings.selected_channel == ch)
            .id(id)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.apply_settings_patch(
                    UpdateSettingsDto {
                        selected_channel: Some(ch),
                        ..Default::default()
                    },
                    cx,
                );
            }))
    };

    let toggle_row = |id: &'static str,
                      title: &'static str,
                      subtitle: &'static str,
                      value: bool,
                      on_toggle: Box<dyn Fn(&mut LauncherApp, bool, &mut Context<LauncherApp>)>| {
        card()
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .justify_between()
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
                            .child(title),
                    )
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(10.0))
                            .text_color(rgb(ASH))
                            .child(subtitle),
                    ),
            )
            .child(
                div()
                    .id(id)
                    .px_3()
                    .py_1()
                    .border_1()
                    .border_color(if value { rgb(MIASMA) } else { rgba(HAIRLINE) })
                    .bg(rgb(VAULT_DEEP))
                    .text_color(if value { rgb(MIASMA) } else { rgb(ASH) })
                    .font_family(FONT_MONO)
                    .text_size(px(10.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_toggle(this, !value, cx);
                    }))
                    .child(if value { "ON" } else { "OFF" }),
            )
    };

    div()
        .id("settings-scroll")
        .flex_1()
        .h_full()
        .bg(rgb(VAULT))
        .p_6()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .font_family(FONT_DISPLAY)
                .text_size(px(26.0))
                .text_color(rgb(BONE))
                .child("Settings"),
        )
        // RAM & Channel
        .child(
            card()
                .p_4()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(14.0))
                                .text_color(rgb(BONE))
                                .child("Allocated RAM"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    pill("-", false)
                                        .id("ram-dec")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let next = (ram - 1).max(2) as f64;
                                            this.apply_settings_patch(
                                                UpdateSettingsDto {
                                                    allocated_ram_gb: Some(next),
                                                    ..Default::default()
                                                },
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    div()
                                        .px_3()
                                        .py_1()
                                        .bg(rgb(VAULT_DEEP))
                                        .border_1()
                                        .border_color(rgba(HAIRLINE))
                                        .font_family(FONT_MONO)
                                        .text_size(px(12.0))
                                        .text_color(rgb(BONE))
                                        .child(format!("{ram} GB")),
                                )
                                .child(
                                    pill("+", false)
                                        .id("ram-inc")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let next = (ram + 1).min(32) as f64;
                                            this.apply_settings_patch(
                                                UpdateSettingsDto {
                                                    allocated_ram_gb: Some(next),
                                                    ..Default::default()
                                                },
                                                cx,
                                            );
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap_1()
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(14.0))
                                .text_color(rgb(BONE))
                                .child("Release Channel"),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_1p5()
                                .child(channel_btn("ch-stable", "stable", SelectedChannel::Stable))
                                .child(channel_btn("ch-beta", "beta", SelectedChannel::Beta))
                                .child(channel_btn("ch-dev", "dev", SelectedChannel::Dev)),
                        ),
                ),
        )
        // Portal URL
        .child(
            card()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .font_family(FONT_SANS)
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(14.0))
                        .text_color(rgb(BONE))
                        .child("Portal URL"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(app.portal_url_input.clone()))
                        .child(
                            div()
                                .id("btn-apply-portal")
                                .px_4()
                                .py_1p5()
                                .bg(rgb(GILT))
                                .text_color(rgb(VAULT_DEEP))
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let val = this.portal_url_input.read(cx).value().to_string();
                                    this.portal_toast =
                                        Some(format!("Portal URL updated to {val}"));
                                    this.apply_settings_patch(
                                        UpdateSettingsDto {
                                            portal_url: Some(val),
                                            ..Default::default()
                                        },
                                        cx,
                                    );
                                }))
                                .child("Apply"),
                        ),
                )
                .when_some(app.portal_toast.as_ref(), |el, toast| {
                    el.child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(10.0))
                            .text_color(rgb(MIASMA))
                            .child(toast.clone()),
                    )
                }),
        )
        // Java Path & JVM Arguments
        .child(
            card()
                .p_4()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .font_family(FONT_SANS)
                                        .font_weight(FontWeight::BOLD)
                                        .text_size(px(14.0))
                                        .text_color(rgb(BONE))
                                        .child("Java 25 Executable"),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(11.0))
                                        .text_color(rgb(ASH))
                                        .child(
                                            app.settings
                                                .java_path
                                                .clone()
                                                .unwrap_or_else(|| "Auto-detect Java 25".into()),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(pill("Browse", false).id("btn-java-browse").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.prompt_java_executable(cx);
                                    }),
                                ))
                                .child(pill("Clear", false).id("btn-java-clear").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.apply_settings_patch(
                                            UpdateSettingsDto {
                                                java_path: Some(String::new()),
                                                ..Default::default()
                                            },
                                            cx,
                                        );
                                    }),
                                )),
                        ),
                )
                .child(
                    div()
                        .font_family(FONT_SANS)
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(13.0))
                        .text_color(rgb(BONE))
                        .child("JVM Arguments"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(app.java_args_input.clone()))
                        .child(
                            pill("Save Args", true)
                                .id("btn-save-java-args")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let val = this.java_args_input.read(cx).value().to_string();
                                    let tokens = parse_java_args(&val);
                                    let classified = classify_java_args(&tokens);
                                    if classified.has_launch_target_override || classified.is_privileged {
                                        let mut reasons = classified.launch_target_violations;
                                        reasons.extend(classified.privileged_reasons);
                                        this.java_args_error = Some(format!(
                                            "Blocked unsafe JVM flags: {}",
                                            reasons.join(", ")
                                        ));
                                        cx.notify();
                                    } else {
                                        this.java_args_error = None;
                                        this.apply_settings_patch(
                                            UpdateSettingsDto {
                                                java_args: Some(val),
                                                ..Default::default()
                                            },
                                            cx,
                                        );
                                    }
                                })),
                        ),
                )
                .when_some(app.java_args_error.as_ref(), |el, err| {
                    el.child(
                        div()
                            .px_2()
                            .py_1()
                            .bg(rgb(VAULT_DEEP))
                            .border_1()
                            .border_color(rgb(EMBER))
                            .font_family(FONT_MONO)
                            .text_size(px(10.0))
                            .text_color(rgb(EMBER))
                            .child(err.clone()),
                    )
                }),
        )
        // 6 Toggles
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(toggle_row(
                    "tgl-no-sync",
                    "Skip Modpack Sync (noSync)",
                    "Launch without syncing mods from Portal",
                    app.settings.no_sync.unwrap_or(false),
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch(
                            UpdateSettingsDto {
                                no_sync: Some(v),
                                ..Default::default()
                            },
                            cx,
                        );
                    }),
                ))
                .child(toggle_row(
                    "tgl-ext-img",
                    "External Images (externalImages)",
                    "Allow loading remote mod icons and cosmetic avatars",
                    app.settings.external_images,
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch(
                            UpdateSettingsDto {
                                external_images: Some(v),
                                ..Default::default()
                            },
                            cx,
                        );
                    }),
                ))
                .child(toggle_row(
                    "tgl-close-start",
                    "Close on Game Start",
                    "Exit launcher after Minecraft 26.2 starts",
                    app.settings.close_on_game_start,
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch(
                            UpdateSettingsDto {
                                close_on_game_start: Some(v),
                                ..Default::default()
                            },
                            cx,
                        );
                    }),
                ))
                .child(toggle_row(
                    "tgl-tray-start",
                    "Tray on Game Start",
                    "Minimize launcher to system tray when game launches",
                    app.settings.tray_on_game_start,
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch(
                            UpdateSettingsDto {
                                tray_on_game_start: Some(v),
                                ..Default::default()
                            },
                            cx,
                        );
                    }),
                ))
                .child(toggle_row(
                    "tgl-min-tray",
                    "Minimize to Tray",
                    "Hide window to tray when minimized",
                    app.settings.minimize_to_tray,
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch(
                            UpdateSettingsDto {
                                minimize_to_tray: Some(v),
                                ..Default::default()
                            },
                            cx,
                        );
                    }),
                ))
                .child(toggle_row(
                    "tgl-skip-join",
                    "Skip Auto-Join",
                    "Do not pass --quickPlayMultiplayer play.lampas.town",
                    app.settings.skip_auto_join,
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch(
                            UpdateSettingsDto {
                                skip_auto_join: Some(v),
                                ..Default::default()
                            },
                            cx,
                        );
                    }),
                )),
        )
        // Game Directory Actions
        .child(
            card()
                .p_4()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(14.0))
                                .text_color(rgb(BONE))
                                .child("Game Directory"),
                        )
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(rgb(ASH))
                                .child(app.settings.game_dir.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            pill("Move", false)
                                .id("btn-dir-move")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.prompt_move_directory(cx);
                                })),
                        )
                        .child(
                            pill("Open", false)
                                .id("btn-dir-open")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_known_location(KnownLocationId::GameDir, cx);
                                })),
                        )
                        .child(
                            pill("Repair game files", false)
                                .id("btn-dir-repair")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.trigger_repair(cx);
                                })),
                        )
                        .child(
                            div()
                                .id("btn-dir-remove")
                                .px_3()
                                .py_1()
                                .border_1()
                                .border_color(rgb(EMBER))
                                .bg(rgb(DUSK_RAISED))
                                .text_color(rgb(EMBER))
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.active_modal = Some(ActiveModal::RemoveFilesConfirm);
                                    cx.notify();
                                }))
                                .child("Remove game files"),
                        ),
                ),
        )
}

use gpui::{Context, FontWeight, div, prelude::*, px, rgb, rgba};
use lampas_launcher_core::policy_config::java_args_policy::{classify_java_args, parse_java_args};
use lampas_launcher_core::types::{
    KnownLocationId, LAUNCHER_VERSION, SelectedChannel, UpdateSettingsDto,
};

use crate::app_state::LauncherApp;
use crate::theme::{
    ASH, BONE, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, HAIRLINE, MIASMA, VAULT, btn_danger_sm,
    btn_secondary, card,
};

pub fn render_settings_view(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let ram = app.ram_slider.read(cx).value_gb();

    let channel_tab = |id: &'static str, label: &'static str, ch: SelectedChannel| {
        let active = app.settings.selected_channel == ch;
        div()
            .id(id)
            .pb_1()
            .border_b_2()
            .border_color(if active { rgb(GILT) } else { rgba(0x00000000) })
            .text_color(if active { rgb(BONE) } else { rgb(ASH) })
            .hover(|s| s.text_color(rgb(BONE)))
            .font_family(FONT_SANS)
            .font_weight(FontWeight::NORMAL)
            .text_size(px(14.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.apply_settings_patch(
                    UpdateSettingsDto {
                        selected_channel: Some(ch),
                        ..Default::default()
                    },
                    cx,
                );
            }))
            .child(label)
    };

    type ToggleCallback = Box<dyn Fn(&mut LauncherApp, bool, &mut Context<LauncherApp>)>;
    let toggle_row = |id: &'static str,
                      title: &'static str,
                      help: &'static str,
                      value: bool,
                      on_toggle: ToggleCallback| {
        div()
            .pt_3()
            .border_t_1()
            .border_color(rgba(HAIRLINE))
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .font_family(FONT_SANS)
                            .font_weight(FontWeight::NORMAL)
                            .text_size(px(14.0))
                            .text_color(rgb(BONE))
                            .child(title),
                    )
                    .child(
                        div()
                            .font_family(FONT_SANS)
                            .text_size(px(13.0))
                            .line_height(px(19.5))
                            .text_color(rgb(ASH))
                            .child(help),
                    ),
            )
            .child(
                div()
                    .id(id)
                    .flex_shrink_0()
                    .w(px(34.0))
                    .h(px(18.0))
                    .bg(rgb(VAULT))
                    .border_1()
                    .border_color(if value {
                        rgba(0xe2b45c99)
                    } else {
                        rgba(0xece6da3d)
                    })
                    .hover(|s| s.border_color(rgba(0xe2b45c99)))
                    .p(px(2.0))
                    .flex()
                    .items_center()
                    .justify_end()
                    .when(!value, |s| s.justify_start())
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_toggle(this, !value, cx);
                    }))
                    .child(
                        div()
                            .size(px(12.0))
                            .bg(if value { rgb(GILT) } else { rgb(ASH) }),
                    ),
            )
    };

    let pack_ver = app
        .installed_runtime
        .as_ref()
        .and_then(|r| r.version.as_deref())
        .unwrap_or("Not installed")
        .to_string();
    let mc_ver = app
        .installed_runtime
        .as_ref()
        .map(|r| r.minecraft.as_str())
        .unwrap_or("—")
        .to_string();
    let loader_ver = app
        .installed_runtime
        .as_ref()
        .map(|r| r.loader.version.as_str())
        .unwrap_or("—")
        .to_string();

    let scroll_max_y = f32::from(app.settings_scroll_handle.max_offset().y);
    let scroll_off_y =
        (-f32::from(app.settings_scroll_handle.offset().y)).clamp(0.0, scroll_max_y.max(0.0));

    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .h_full()
        .bg(rgb(VAULT))
        .px(px(36.0))
        .pt(px(28.0))
        .pb(px(16.0))
        .flex()
        .flex_col()
        .gap_4()
        // Pinned .page-header
        .child(
            div()
                .w_full()
                .min_w_0()
                .pb(px(20.0))
                .border_b_1()
                .border_color(rgba(HAIRLINE))
                .flex_shrink_0()
                .flex()
                .items_end()
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_family(FONT_DISPLAY)
                                .text_size(px(32.0))
                                .line_height(px(35.2))
                                .text_color(rgb(BONE))
                                .child("Settings"),
                        )
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(14.0))
                                .text_color(rgb(ASH))
                                .child("Changes save automatically."),
                        ),
                )
                .when(app.saved_flash_until.is_some(), |el| {
                    el.child(
                        div()
                            .id("settings-saved")
                            .flex_shrink_0()
                            .font_family(FONT_SANS)
                            .text_size(px(14.0))
                            .text_color(rgb(GILT))
                            .child("Saved"),
                    )
                }),
        )
        // Scrollable area + visible 6px --dusk scrollbar thumb
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(
                    div()
                        .id("settings-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&app.settings_scroll_handle)
                        .pr(px(12.0))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .pb(px(24.0))
                                .flex()
                                .flex_col()
                                .gap_4()
                                // Card 1: Game
                                .child(
                                    card()
                                        .w_full()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .px(px(24.0))
                                        .py(px(20.0))
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .font_family(FONT_DISPLAY)
                        .text_size(px(22.0))
                        .text_color(rgb(BONE))
                        .child("Game"),
                )
                .child(
                    div()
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
                                        .font_family(FONT_SANS)
                                        .font_weight(FontWeight::NORMAL)
                                        .text_size(px(14.0))
                                        .text_color(rgb(BONE))
                                        .child("Memory (RAM)"),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(13.0))
                                        .text_color(rgb(BONE))
                                        .child(format!("{ram} GB")),
                                ),
                        )
                        .child(app.ram_slider.clone())
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(13.0))
                                .text_color(rgb(ASH))
                                .child("6–8 GB suits most computers. Don't use more than half of your computer's memory."),
                        ),
                )
                .child(
                    div()
                        .pt_3()
                        .border_t_1()
                        .border_color(rgba(HAIRLINE))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::NORMAL)
                                .text_size(px(14.0))
                                .text_color(rgb(BONE))
                                .child("Game folder"),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .h(px(36.0))
                                        .px_3()
                                        .flex()
                                        .items_center()
                                        .bg(rgb(VAULT))
                                        .border_1()
                                        .border_color(rgba(HAIRLINE))
                                        .font_family(FONT_MONO)
                                        .text_size(px(13.0))
                                        .text_color(rgb(ASH))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis_middle()
                                        .child(app.settings.game_dir.clone()),
                                )
                                .child(
                                    btn_secondary("btn-settings-open-dir", "Open").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.open_known_location(KnownLocationId::GameDir, cx);
                                        }),
                                    ),
                                )
                                .child(
                                    btn_secondary("btn-settings-move-dir", "Move…").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.prompt_move_directory(cx);
                                        }),
                                    ),
                                ),
                        ),
                )
                .child(toggle_row(
                    "setting-external-images",
                    "Show player avatars and mod icons",
                    "Loads skins and mod icons from approved image services. Turn off to show initials instead.",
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
                    "setting-discord-presence",
                    "Share activity on Discord",
                    "Shows your Lampas status and in-game location on your Discord profile while the launcher is open or in the system tray. Off by default. Closing the launcher on game start clears Discord activity.",
                    app.settings.discord_presence,
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch(
                            UpdateSettingsDto {
                                discord_presence: Some(v),
                                ..Default::default()
                            },
                            cx,
                        );
                    }),
                ))
                .child(toggle_row(
                    "setting-close-on-game-start",
                    "Close the launcher once Minecraft starts",
                    "Frees memory for the game while you play. The launcher closes shortly after Minecraft finishes starting; open it again any time. After that, live game output and crash notices won't show here, but the Minecraft log keeps everything.",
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
                    "setting-tray-on-game-start",
                    "Move the launcher to the tray once Minecraft starts",
                    "Frees most of the launcher's memory while you play, and brings it back when Minecraft closes or you click the tray icon. Crash notices still show; game output from while it was in the tray is only in the Minecraft log. Turning this on turns off closing the launcher.",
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
                    "setting-minimize-to-tray",
                    "Minimize to the tray",
                    "Minimizing the launcher puts it in the tray and frees most of its memory. Click the tray icon to bring it back. While a sync or repair is running, the launcher is only hidden so you can still see its progress.",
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
                    "setting-skip-auto-join",
                    "Don't join the server automatically",
                    "Minecraft opens at the title screen instead of connecting to Lampas when it starts.",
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
        // Card 2: Something not working?
        .child(
            card()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .px(px(24.0))
                .py(px(20.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(24.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_family(FONT_DISPLAY)
                                .text_size(px(22.0))
                                .text_color(rgb(BONE))
                                .child("Something not working?"),
                        )
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(13.0))
                                .line_height(px(19.5))
                                .text_color(rgb(ASH))
                                .child("Re-checks every game file, library and the Java runtime, and re-downloads anything that's missing or damaged."),
                        ),
                )
                .child(
                    btn_secondary("btn-repair-settings", "Repair game files")
                        .w(px(180.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_sync_check(true, cx);
                        })),
                ),
        )
        // Card 3: Remove game files
        .child(
            card()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .px(px(24.0))
                .py(px(20.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(24.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_family(FONT_DISPLAY)
                                .text_size(px(22.0))
                                .text_color(rgb(BONE))
                                .child("Remove game files"),
                        )
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(13.0))
                                .line_height(px(19.5))
                                .text_color(rgb(ASH))
                                .child("Deletes Minecraft, mods and other game files to free space or clean up before uninstalling. You'll see what goes before anything is deleted."),
                        ),
                )
                .child(
                    btn_danger_sm("btn-remove-game-files", "Remove game files…")
                        .w(px(180.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_remove_files_modal(cx);
                        })),
                ),
        )
        // Card 4: Advanced disclosure
        .child(
            card()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .px(px(24.0))
                .py(px(20.0))
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .id("btn-toggle-advanced")
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_advanced_open = !this.settings_advanced_open;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(12.0))
                                .text_color(rgb(GILT))
                                .child(if app.settings_advanced_open {
                                    "▾"
                                } else {
                                    "▸"
                                }),
                        )
                        .child(
                            div()
                                .font_family(FONT_DISPLAY)
                                .text_size(px(22.0))
                                .text_color(rgb(BONE))
                                .child("Advanced"),
                        ),
                )
                .when(app.settings_advanced_open, |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .font_weight(FontWeight::NORMAL)
                                    .text_size(px(14.0))
                                    .text_color(rgb(BONE))
                                    .child("Pack version"),
                            )
                            .child(
                                div()
                                    .border_b_1()
                                    .border_color(rgba(HAIRLINE))
                                    .flex()
                                    .gap_4()
                                    .child(channel_tab("ch-stable", "Stable", SelectedChannel::Stable))
                                    .child(channel_tab("ch-beta", "Beta", SelectedChannel::Beta))
                                    .child(channel_tab("ch-dev", "Dev", SelectedChannel::Dev)),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(13.0))
                                    .text_color(rgb(ASH))
                                    .child("Beta and Dev get changes early and can break."),
                            ),
                    )
                    .child(toggle_row(
                        "setting-nosync",
                        "Don't update the pack",
                        "Launch with the files already on disk. You may be unable to join the server if the pack has changed.",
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
                    .child(
                        div()
                            .pt_3()
                            .border_t_1()
                            .border_color(rgba(HAIRLINE))
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .font_weight(FontWeight::NORMAL)
                                    .text_size(px(14.0))
                                    .text_color(rgb(BONE))
                                    .child("Custom Java arguments"),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .child(app.java_args_input.clone()),
                                    )
                                    .child(
                                        btn_secondary("btn-save-java-args", "Save").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            let val =
                                                this.java_args_input.read(cx).value().to_string();
                                            let tokens = parse_java_args(&val);
                                            let classified = classify_java_args(&tokens);
                                            if classified.has_launch_target_override
                                                || classified.is_privileged
                                            {
                                                let mut reasons =
                                                    classified.launch_target_violations;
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
                                        }),
                                    )),
                            )
                            .when_some(app.java_args_error.as_ref(), |row, err| {
                                row.child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(11.0))
                                        .text_color(rgb(MIASMA))
                                        .child(err.clone()),
                                )
                            })
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(13.0))
                                    .text_color(rgb(ASH))
                                    .child("For advanced users. Added after the launcher's own settings. Put quotes around values with spaces."),
                            ),
                    )
                    .child(
                        div()
                            .pt_3()
                            .border_t_1()
                            .border_color(rgba(HAIRLINE))
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .font_weight(FontWeight::NORMAL)
                                    .text_size(px(14.0))
                                    .text_color(rgb(BONE))
                                    .child("Lampas website address"),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .child(app.portal_url_input.clone()),
                                    )
                                    .child(
                                        btn_secondary("btn-apply-portal", "Apply").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            let val =
                                                this.portal_url_input.read(cx).value().to_string();
                                            this.apply_settings_patch(
                                                UpdateSettingsDto {
                                                    portal_url: Some(val),
                                                    ..Default::default()
                                                },
                                                cx,
                                            );
                                        }),
                                    )),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(13.0))
                                    .text_color(rgb(ASH))
                                    .child("Used for sign-in and pack updates. Only change this if the Lampas team asks you to."),
                            ),
                    )
                }),
        )
        // Card 5: About
        .child(
            card()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .px(px(24.0))
                .py(px(20.0))
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .font_family(FONT_DISPLAY)
                        .text_size(px(22.0))
                        .text_color(rgb(BONE))
                        .child("About"),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(about_row("Launcher", format!("v{LAUNCHER_VERSION}")))
                        .child(about_row("Pack", pack_ver))
                        .child(about_row("Minecraft", mc_ver))
                        .child(about_row("Mod loader (Fabric)", loader_ver)),
                )
                .child(
                    div()
                        .pt_2()
                        .border_t_1()
                        .border_color(rgba(HAIRLINE))
                        .flex()
                        .gap_4()
                        .font_family(FONT_SANS)
                        .text_size(px(13.0))
                        .text_color(rgb(ASH))
                        .child(
                            div()
                                .id("about-privacy")
                                .cursor_pointer()
                                .hover(|s| s.text_color(rgb(BONE)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_external_url("https://dev.lampas.town/privacy", cx);
                                }))
                                .child("Privacy policy"),
                        )
                        .child(
                            div()
                                .id("about-terms")
                                .cursor_pointer()
                                .hover(|s| s.text_color(rgb(BONE)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_external_url("https://dev.lampas.town/terms", cx);
                                }))
                                .child("Terms of service"),
                        ),
                ),
        ),
                        ),
                )
                .when(scroll_max_y > 1.0, |wrap| {
                    let frac_pos = (scroll_off_y / scroll_max_y).clamp(0.0, 1.0);
                    wrap.child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .w(px(6.0))
                            .child(
                                div()
                                    .absolute()
                                    .top(gpui::relative(frac_pos * 0.72))
                                    .w(px(6.0))
                                    .h(gpui::relative(0.28))
                                    .bg(rgb(0x3b2a4f)),
                            ),
                    )
                }),
        )
}

fn about_row(label: &'static str, value: String) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .font_family(FONT_SANS)
                .text_size(px(14.0))
                .text_color(rgb(ASH))
                .child(label),
        )
        .child(
            div()
                .font_family(FONT_MONO)
                .text_size(px(13.0))
                .text_color(rgb(BONE))
                .child(value),
        )
}

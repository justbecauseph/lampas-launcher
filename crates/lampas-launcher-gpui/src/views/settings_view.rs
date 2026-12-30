use gpui::{Context, FontWeight, div, prelude::*, px, rgb, rgba};
use lampas_launcher_core::policy_config::java_args_policy::{classify_java_args, parse_java_args};
use lampas_launcher_core::types::{
    KnownLocationId, LAUNCHER_VERSION, SelectedChannel, UpdateSettingsDto,
};

use crate::action_guard::{open_location_key, open_subfolder_key, open_url_key};
use crate::app_state::LauncherApp;
use crate::assets::{ICON_FOLDER, icon_svg};
use crate::theme::{
    ASH, BONE, ButtonVisual, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, GILT_BRIGHT, HAIRLINE,
    MIASMA, VAULT, VAULT_DEEP, btn_danger_sm_state, btn_secondary_state, card,
};
use crate::utils::{format_storage_percent, format_storage_size};

pub fn render_settings_view(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let ram = app.ram_slider.read(cx).value_gb();
    let global_busy = app
        .actions
        .is_global_mutation_busy(app.game_running, app.is_operation_busy);
    if app.ram_slider.read(cx).is_disabled() != global_busy {
        app.ram_slider
            .update(cx, |s, _| s.set_disabled(global_busy));
    }
    let sync_or_launch_active = app.actions.is_sync_or_launch_active();

    let channel_tab = |id: &'static str, label: &'static str, ch: SelectedChannel| {
        let active = app.settings.selected_channel == ch;
        let pending = app.actions.is_setting_pending("selected_channel");
        let locked = global_busy || pending;
        let tab = div()
            .id(id)
            .pb_1()
            .border_b_2()
            .border_color(if active { rgb(GILT) } else { rgba(0x00000000) })
            .text_color(if active { rgb(BONE) } else { rgb(ASH) })
            .font_family(FONT_SANS)
            .font_weight(FontWeight::NORMAL)
            .text_size(px(14.0))
            .child(label);
        if locked || active {
            tab.when(pending && !active, |s| s.opacity(0.5))
                .when(locked && !pending, |s| s.opacity(0.45))
                .cursor_default()
        } else {
            tab.hover(|s| s.text_color(rgb(BONE)))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.apply_settings_patch_keyed(
                        "selected_channel",
                        UpdateSettingsDto {
                            selected_channel: Some(ch),
                            ..Default::default()
                        },
                        cx,
                    );
                }))
        }
    };

    type ToggleCallback = Box<dyn Fn(&mut LauncherApp, bool, &mut Context<LauncherApp>)>;
    let toggle_row = |id: &'static str,
                      setting_key: &'static str,
                      allow_while_game_running: bool,
                      title: &'static str,
                      help: &'static str,
                      value: bool,
                      on_toggle: ToggleCallback| {
        let pending = app.actions.is_setting_pending(setting_key);
        let blocked = if allow_while_game_running {
            app.is_operation_busy
                || app.actions.launching
                || app.actions.syncing
                || app.actions.moving_dir
                || app.actions.removing_files
        } else {
            global_busy
        };
        let locked = pending || blocked;
        let sw = div()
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
            .p(px(2.0))
            .flex()
            .items_center()
            .justify_end()
            .when(!value, |s| s.justify_start())
            .child(
                div()
                    .size(px(12.0))
                    .bg(if value { rgb(GILT) } else { rgb(ASH) }),
            );
        let sw = if locked {
            sw.opacity(if pending { 0.6 } else { 0.45 })
                .cursor_default()
        } else {
            sw.hover(|s| s.border_color(rgba(0xe2b45c99)))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_toggle(this, !value, cx);
                }))
        };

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
            .child(sw)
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
                                .child({
                                    let open_pending = app
                                        .actions
                                        .is_open_pending(open_location_key(KnownLocationId::GameDir));
                                    let btn = btn_secondary_state(
                                        "btn-settings-open-dir",
                                        if open_pending { "Opening…" } else { "Open" },
                                        if open_pending {
                                            ButtonVisual::Busy
                                        } else {
                                            ButtonVisual::Enabled
                                        },
                                    );
                                    if !open_pending {
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.open_known_location(KnownLocationId::GameDir, cx);
                                        }))
                                    } else {
                                        btn
                                    }
                                })
                                .child({
                                    let move_state = if app.actions.picking_move_dir {
                                        ButtonVisual::Busy
                                    } else if global_busy || app.active_modal.is_some() {
                                        ButtonVisual::Disabled
                                    } else {
                                        ButtonVisual::Enabled
                                    };
                                    let btn = btn_secondary_state(
                                        "btn-settings-move-dir",
                                        if app.actions.picking_move_dir {
                                            "Opening…"
                                        } else {
                                            "Move…"
                                        },
                                        move_state,
                                    );
                                    if move_state == ButtonVisual::Enabled {
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.prompt_move_directory(cx);
                                        }))
                                    } else {
                                        btn
                                    }
                                }),
                        ),
                )
                .child(toggle_row(
                    "setting-external-images",
                    "external_images",
                    false,
                    "Show player avatars and mod icons",
                    "Loads skins from Mojang and mod icons from approved image services. Turn off to show initials instead.",
                    app.settings.external_images,
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch_keyed(
                            "external_images",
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
                    "discord_presence",
                    true,
                    "Share activity on Discord",
                    "Shows your Lampas status and in-game location on your Discord profile while the launcher is open or in the system tray. Off by default. Closing the launcher on game start clears Discord activity.",
                    app.settings.discord_presence,
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch_keyed(
                            "discord_presence",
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
                    "close_on_game_start",
                    true,
                    "Close the launcher once Minecraft starts",
                    "Frees memory for the game while you play. The launcher closes shortly after Minecraft finishes starting; open it again any time. After that, live game output and crash notices won't show here, but the Minecraft log keeps everything.",
                    app.settings.close_on_game_start,
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch_keyed(
                            "close_on_game_start",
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
                    "tray_on_game_start",
                    true,
                    "Move the launcher to the tray once Minecraft starts",
                    "Frees most of the launcher's memory while you play, and brings it back when Minecraft closes or you click the tray icon. Crash notices still show; game output from while it was in the tray is only in the Minecraft log. Turning this on turns off closing the launcher.",
                    app.settings.tray_on_game_start,
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch_keyed(
                            "tray_on_game_start",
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
                    "minimize_to_tray",
                    true,
                    "Minimize to the tray",
                    "Minimizing the launcher puts it in the tray and frees most of its memory. Click the tray icon to bring it back. While a sync or repair is running, the launcher is only hidden so you can still see its progress.",
                    app.settings.minimize_to_tray,
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch_keyed(
                            "minimize_to_tray",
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
                    "skip_auto_join",
                    cfg!(windows),
                    "Don't join the server automatically",
                    "Minecraft opens at the title screen instead of connecting to Lampas when it starts.",
                    app.settings.skip_auto_join,
                    Box::new(|this, v, cx| {
                        this.apply_settings_patch_keyed(
                            "skip_auto_join",
                            UpdateSettingsDto {
                                skip_auto_join: Some(v),
                                ..Default::default()
                            },
                            cx,
                        );
                    }),
                ))
                .when(cfg!(windows), |el| {
                    el.child(toggle_row(
                        "setting-separate-music-audio",
                        "separate_music_audio",
                        false,
                        "Separate music audio channel (OBS / Twitch VOD)",
                        "Routes in-game music and jukebox discs through a separate Lampas Music Audio process so OBS can exclude music from Twitch VODs without muting game SFX or voice chat.",
                        app.settings.separate_music_audio,
                        Box::new(|this, v, cx| {
                            this.apply_settings_patch_keyed(
                                "separate_music_audio",
                                UpdateSettingsDto {
                                    separate_music_audio: Some(v),
                                    ..Default::default()
                                },
                                cx,
                            );
                        }),
                    ))
                }),
        )
        // Card 2: Storage
        .child(render_storage_card(app, cx))
        // Card 3: Something not working?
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
                .child({
                    let repair_state = if app.actions.syncing && app.actions.syncing_repair {
                        ButtonVisual::Busy
                    } else if global_busy || sync_or_launch_active {
                        ButtonVisual::Disabled
                    } else {
                        ButtonVisual::Enabled
                    };
                    let btn = btn_secondary_state(
                        "btn-repair-settings",
                        if repair_state == ButtonVisual::Busy {
                            "Repairing…"
                        } else {
                            "Repair game files"
                        },
                        repair_state,
                    )
                    .w(px(180.0));
                    if repair_state == ButtonVisual::Enabled {
                        btn.on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_sync_check(true, cx);
                        }))
                    } else {
                        btn
                    }
                }),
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
                .child({
                    let remove_state = if app.actions.planning_remove_files {
                        ButtonVisual::Busy
                    } else if global_busy || app.active_modal.is_some() {
                        ButtonVisual::Disabled
                    } else {
                        ButtonVisual::Enabled
                    };
                    let btn = btn_danger_sm_state(
                        "btn-remove-game-files",
                        if app.actions.planning_remove_files {
                            "Scanning…"
                        } else {
                            "Remove game files…"
                        },
                        remove_state,
                    )
                    .w(px(180.0));
                    if remove_state == ButtonVisual::Enabled {
                        btn.on_click(cx.listener(|this, _, _, cx| {
                            this.open_remove_files_modal(cx);
                        }))
                    } else {
                        btn
                    }
                }),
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
                        "no_sync",
                        false,
                        "Don't update the pack",
                        "Launch with the files already on disk. You may be unable to join the server if the pack has changed.",
                        app.settings.no_sync.unwrap_or(false),
                        Box::new(|this, v, cx| {
                            this.apply_settings_patch_keyed(
                                "no_sync",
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
                                    .child({
                                        let saving = app.actions.is_setting_pending("java_args");
                                        let state = if saving {
                                            ButtonVisual::Busy
                                        } else if global_busy {
                                            ButtonVisual::Disabled
                                        } else {
                                            ButtonVisual::Enabled
                                        };
                                        let btn = btn_secondary_state(
                                            "btn-save-java-args",
                                            if saving { "Saving…" } else { "Save" },
                                            state,
                                        );
                                        if state == ButtonVisual::Enabled {
                                            btn.on_click(cx.listener(|this, _, _, cx| {
                                                let val = this
                                                    .java_args_input
                                                    .read(cx)
                                                    .value()
                                                    .to_string();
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
                                                    this.apply_settings_patch_keyed(
                                                        "java_args",
                                                        UpdateSettingsDto {
                                                            java_args: Some(val),
                                                            ..Default::default()
                                                        },
                                                        cx,
                                                    );
                                                }
                                            }))
                                        } else {
                                            btn
                                        }
                                    }),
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
                                    .child({
                                        let applying = app.actions.is_setting_pending("portal_url");
                                        let state = if applying {
                                            ButtonVisual::Busy
                                        } else if global_busy {
                                            ButtonVisual::Disabled
                                        } else {
                                            ButtonVisual::Enabled
                                        };
                                        let btn = btn_secondary_state(
                                            "btn-apply-portal",
                                            if applying { "Applying…" } else { "Apply" },
                                            state,
                                        );
                                        if state == ButtonVisual::Enabled {
                                            btn.on_click(cx.listener(|this, _, _, cx| {
                                                let val = this
                                                    .portal_url_input
                                                    .read(cx)
                                                    .value()
                                                    .to_string();
                                                this.apply_settings_patch_keyed(
                                                    "portal_url",
                                                    UpdateSettingsDto {
                                                        portal_url: Some(val),
                                                        ..Default::default()
                                                    },
                                                    cx,
                                                );
                                            }))
                                        } else {
                                            btn
                                        }
                                    }),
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
                        .child({
                            let privacy_pending = app
                                .actions
                                .is_open_pending(&open_url_key("https://dev.lampas.town/privacy"));
                            let lnk = div().id("about-privacy");
                            if privacy_pending {
                                lnk.opacity(0.45).cursor_default().child("Privacy policy")
                            } else {
                                lnk.cursor_pointer()
                                    .hover(|s| s.text_color(rgb(BONE)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_external_url(
                                            "https://dev.lampas.town/privacy",
                                            cx,
                                        );
                                    }))
                                    .child("Privacy policy")
                            }
                        })
                        .child({
                            let terms_pending = app
                                .actions
                                .is_open_pending(&open_url_key("https://dev.lampas.town/terms"));
                            let lnk = div().id("about-terms");
                            if terms_pending {
                                lnk.opacity(0.45).cursor_default().child("Terms of service")
                            } else {
                                lnk.cursor_pointer()
                                    .hover(|s| s.text_color(rgb(BONE)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_external_url("https://dev.lampas.town/terms", cx);
                                    }))
                                    .child("Terms of service")
                            }
                        }),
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

fn render_storage_card(app: &LauncherApp, cx: &Context<LauncherApp>) -> impl IntoElement {
    let refresh_state = if app.storage_scanning {
        ButtonVisual::Busy
    } else if app.actions.moving_dir || app.actions.removing_files {
        ButtonVisual::Disabled
    } else {
        ButtonVisual::Enabled
    };
    let has_body =
        app.storage_report.is_some() || app.storage_scanning || app.storage_error.is_some();
    let refresh_btn = btn_secondary_state(
        "btn-refresh-storage",
        if app.storage_scanning {
            "Scanning…"
        } else {
            "Refresh"
        },
        refresh_state,
    );
    let refresh_btn = if refresh_state == ButtonVisual::Enabled {
        refresh_btn.on_click(cx.listener(|this, _, _, cx| {
            this.refresh_storage_report(cx);
        }))
    } else {
        refresh_btn
    };

    let total_label = app
        .storage_report
        .as_ref()
        .filter(|r| r.exists)
        .map(|r| format_storage_size(r.total_bytes));

    let subtitle = if app.storage_report.is_some() {
        "Largest folders in your game folder. Click a folder to open it."
    } else {
        "Check total size and the 5 largest folders inside your game folder."
    };

    card()
        .id("settings-storage-card")
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .py(px(20.0))
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .w_full()
                .min_w_0()
                .px(px(24.0))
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
                                .font_family(FONT_DISPLAY)
                                .text_size(px(22.0))
                                .text_color(rgb(BONE))
                                .child("Storage"),
                        )
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(13.0))
                                .line_height(px(19.5))
                                .text_color(rgb(ASH))
                                .child(subtitle),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_3()
                        .when_some(total_label, |row, total| {
                            row.child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .font_family(FONT_MONO)
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(px(15.0))
                                            .text_color(rgb(BONE))
                                            .child(total),
                                    )
                                    .child(
                                        div()
                                            .font_family(FONT_SANS)
                                            .text_size(px(13.0))
                                            .text_color(rgb(ASH))
                                            .child("total"),
                                    ),
                            )
                        })
                        .child(refresh_btn),
                ),
        )
        .when(has_body, |el| el.child(render_storage_body(app, cx)))
}

fn render_storage_body(app: &LauncherApp, cx: &Context<LauncherApp>) -> impl IntoElement {
    let divider = div().mx(px(24.0)).h(px(1.0)).bg(rgba(HAIRLINE));

    let container = div().w_full().min_w_0().flex().flex_col().child(divider);

    if let (None, Some(err)) = (app.storage_report.as_ref(), app.storage_error.as_ref()) {
        return container.child(
            div()
                .px(px(24.0))
                .pt_3()
                .font_family(FONT_SANS)
                .text_size(px(13.0))
                .line_height(px(19.5))
                .text_color(rgb(MIASMA))
                .child(format!("Couldn't read folder sizes. {err}")),
        );
    }

    let Some(report) = app.storage_report.as_ref() else {
        let skeleton_widths: [(f32, f32); 5] = [
            (136.0, 0.54),
            (84.0, 0.30),
            (108.0, 0.16),
            (92.0, 0.09),
            (78.0, 0.06),
        ];
        return container
            .child(div().pt_2().flex().flex_col().gap_0p5().children(
                skeleton_widths.into_iter().map(|(label_w, bar_frac)| {
                    div()
                        .w_full()
                        .px(px(24.0))
                        .py(px(7.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(div().w(px(label_w)).h(px(12.0)).bg(rgba(0xece6da14)))
                                .child(div().w(px(64.0)).h(px(12.0)).bg(rgba(0xece6da14))),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(6.0))
                                .bg(rgb(VAULT_DEEP))
                                .border_1()
                                .border_color(rgba(HAIRLINE))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(bar_frac))
                                        .bg(rgba(0xece6da1a)),
                                ),
                        )
                }),
            ))
            .child(
                div()
                    .pt_2()
                    .px(px(24.0))
                    .font_family(FONT_SANS)
                    .text_size(px(12.0))
                    .text_color(rgb(ASH))
                    .child("Calculating folder sizes…"),
            );
    };

    if !report.exists {
        return container.child(
            div()
                .px(px(24.0))
                .pt_3()
                .font_family(FONT_SANS)
                .text_size(px(13.0))
                .line_height(px(19.5))
                .text_color(rgb(ASH))
                .child("Game folder hasn't been created yet. Launch or repair the pack to install files here."),
        );
    }

    if report.top_folders.is_empty() {
        let msg = if report.total_bytes == 0 {
            "Game folder is empty.".to_string()
        } else {
            format!(
                "No subfolders with files yet ({} in top-level files).",
                format_storage_size(report.root_files_bytes)
            )
        };
        return container.child(
            div()
                .px(px(24.0))
                .pt_3()
                .font_family(FONT_SANS)
                .text_size(px(13.0))
                .line_height(px(19.5))
                .text_color(rgb(ASH))
                .child(msg),
        );
    }

    let total_bytes = report.total_bytes;
    let other_summary = if report.other_bytes > 0 {
        let label = match (report.other_folder_count, report.root_files_bytes > 0) {
            (0, _) => "Other files in game folder".to_string(),
            (1, true) => "1 other folder & loose files".to_string(),
            (1, false) => "1 other folder".to_string(),
            (n, true) => format!("{n} other folders & loose files"),
            (n, false) => format!("{n} other folders"),
        };
        Some((
            label,
            format_storage_size(report.other_bytes),
            format_storage_percent(report.other_bytes, total_bytes),
        ))
    } else {
        None
    };

    container
        .when(app.storage_scanning, |el| el.opacity(0.68))
        .when_some(app.storage_error.as_ref(), |el, err| {
            el.child(
                div()
                    .px(px(24.0))
                    .pt_2()
                    .font_family(FONT_SANS)
                    .text_size(px(12.0))
                    .text_color(rgb(MIASMA))
                    .child(format!("Refresh failed: {err}")),
            )
        })
        .child(div().pt_2().flex().flex_col().gap_0p5().children(
            report.top_folders.iter().enumerate().map(|(ix, entry)| {
                let share = if total_bytes > 0 {
                    (entry.bytes as f32 / total_bytes as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let fill_frac = if entry.bytes > 0 {
                    share.max(0.015)
                } else {
                    0.0
                };
                let bar_color = if ix == 0 {
                    rgba(0xe2b45cff)
                } else {
                    rgba(0xe2b45cb3)
                };
                let icon_color = if ix == 0 { GILT } else { ASH };
                let opening = app
                    .actions
                    .is_open_pending(&open_subfolder_key(&entry.name));
                let folder_name = entry.name.clone();
                let size_text = format_storage_size(entry.bytes);
                let pct_text = format_storage_percent(entry.bytes, total_bytes);

                let row = div()
                    .id(("storage-folder-row", ix))
                    .w_full()
                    .min_w_0()
                    .px(px(24.0))
                    .py(px(7.0))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(icon_svg(ICON_FOLDER, 13.0, icon_color))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .font_family(FONT_MONO)
                                            .text_size(px(13.0))
                                            .text_color(rgb(BONE))
                                            .child(entry.name.clone()),
                                    )
                                    .when(opening, |el| {
                                        el.child(
                                            div()
                                                .flex_shrink_0()
                                                .font_family(FONT_SANS)
                                                .text_size(px(12.0))
                                                .text_color(rgb(GILT))
                                                .child("Opening…"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_baseline()
                                    .gap_3()
                                    .child(
                                        div()
                                            .font_family(FONT_MONO)
                                            .text_size(px(12.0))
                                            .text_color(rgb(BONE))
                                            .child(size_text),
                                    )
                                    .child(
                                        div()
                                            .w(px(36.0))
                                            .text_right()
                                            .font_family(FONT_MONO)
                                            .text_size(px(12.0))
                                            .text_color(rgb(ASH))
                                            .child(pct_text),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(6.0))
                            .bg(rgb(VAULT_DEEP))
                            .border_1()
                            .border_color(rgba(HAIRLINE))
                            .overflow_hidden()
                            .child(div().h_full().w(gpui::relative(fill_frac)).bg(bar_color)),
                    );

                if opening {
                    row.opacity(0.6).cursor_default()
                } else {
                    row.cursor_pointer()
                        .hover(|s| s.bg(rgba(0x14102680)).text_color(rgb(GILT_BRIGHT)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_game_subfolder(folder_name.clone(), cx);
                        }))
                }
            }),
        ))
        .when_some(other_summary, |el, (label, size_text, pct_text)| {
            el.child(
                div()
                    .mt_1p5()
                    .mx(px(24.0))
                    .pt_2p5()
                    .border_t_1()
                    .border_color(rgba(HAIRLINE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .font_family(FONT_SANS)
                            .text_size(px(12.0))
                            .text_color(rgb(ASH))
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_baseline()
                            .gap_3()
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(12.0))
                                    .text_color(rgb(ASH))
                                    .child(size_text),
                            )
                            .child(
                                div()
                                    .w(px(36.0))
                                    .text_right()
                                    .font_family(FONT_MONO)
                                    .text_size(px(12.0))
                                    .text_color(rgb(ASH))
                                    .child(pct_text),
                            ),
                    ),
            )
        })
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

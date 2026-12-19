use gpui::{Context, FontWeight, div, prelude::*, px, rgb, rgba};
use lampas_launcher_core::types::DirectoryMovePhase;

use crate::app_state::{ActiveModal, LauncherApp};
use crate::theme::{
    ASH, BONE, ButtonVisual, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, GILT_BRIGHT, HAIRLINE,
    MIASMA, VAULT_DEEP, btn_danger_sm_state, btn_primary_state, btn_secondary_state, card,
    maraha_progress_bar,
};
use crate::utils::{format_bytes_for_dialog, format_iso_expiry, prefers_reduced_motion};

pub fn render_modal_overlay(
    app: &LauncherApp,
    modal: &ActiveModal,
    cx: &mut Context<LauncherApp>,
) -> impl IntoElement {
    let body = match modal {
        ActiveModal::InitialDir {
            validation_error, ..
        } => card()
            .id("modal-initial-dir")
            .max_w(px(540.0))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .font_family(FONT_SANS)
                            .text_size(px(11.0))
                            .text_color(rgb(ASH))
                            .child("FIRST-TIME SETUP"),
                    )
                    .child(
                        div()
                            .font_family(FONT_DISPLAY)
                            .text_size(px(26.0))
                            .text_color(rgb(BONE))
                            .child("Choose where to install Minecraft"),
                    )
                    .child(
                        div()
                            .font_family(FONT_SANS)
                            .text_size(px(14.0))
                            .text_color(rgb(ASH))
                            .child(
                                "Lampas will keep Minecraft, mods, worlds, resource packs and Java here.",
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .font_family(FONT_SANS)
                            .text_size(px(14.0))
                            .text_color(rgb(BONE))
                            .child("Folder"),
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
                                    .child(app.initial_dir_input.clone()),
                            )
                            .child({
                                let browse_state = if app.actions.picking_initial_dir {
                                    ButtonVisual::Busy
                                } else if app.actions.confirming_initial_dir {
                                    ButtonVisual::Disabled
                                } else {
                                    ButtonVisual::Enabled
                                };
                                let btn = btn_secondary_state(
                                    "btn-initial-browse",
                                    if app.actions.picking_initial_dir {
                                        "Opening…"
                                    } else {
                                        "Browse…"
                                    },
                                    browse_state,
                                );
                                if browse_state == ButtonVisual::Enabled {
                                    btn.on_click(cx.listener(|this, _, _, cx| {
                                        this.prompt_initial_directory(cx);
                                    }))
                                } else {
                                    btn
                                }
                            }),
                    )
                    .when(app.directory_status.default_is_app_storage, |el| {
                        el.child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(12.0))
                                .text_color(rgb(ASH))
                                .child(
                                    "This is the launcher's own storage in Windows, set up for you. Uninstalling Lampas Launcher deletes it, including your worlds and screenshots. To keep them after an uninstall, choose another folder with Browse, such as one on another drive.",
                                ),
                        )
                    })
                    .when_some(validation_error.as_ref(), |el, err| {
                        el.child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(13.0))
                                .text_color(rgb(MIASMA))
                                .child(err.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .pt_4()
                    .border_t_1()
                    .border_color(rgba(HAIRLINE))
                    .flex()
                    .justify_end()
                    .child({
                        let confirm_state = if app.actions.confirming_initial_dir {
                            ButtonVisual::Busy
                        } else if app.actions.picking_initial_dir {
                            ButtonVisual::Disabled
                        } else {
                            ButtonVisual::Enabled
                        };
                        let btn = btn_primary_state(
                            "btn-initial-confirm",
                            if app.actions.confirming_initial_dir {
                                "Saving…"
                            } else {
                                "Use this folder"
                            },
                            confirm_state,
                        );
                        if confirm_state == ButtonVisual::Enabled {
                            btn.on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_initial_directory(cx);
                            }))
                        } else {
                            btn
                        }
                    }),
            ),

        ActiveModal::MoveDir {
            target,
            progress,
            error,
        } => {
            let target_ok = target.clone();
            if let Some(p) = progress {
                let phase_label = match p.phase {
                    DirectoryMovePhase::Preparing => "Getting ready…",
                    DirectoryMovePhase::Moving => "Copying files…",
                    DirectoryMovePhase::Verifying => "Verifying copied files…",
                    DirectoryMovePhase::Cleaning => "Cleaning up old folder…",
                    DirectoryMovePhase::Complete => "Finishing up…",
                };
                let pct = p.percent.clamp(0.0, 100.0) as f32;
                let reduced_motion = prefers_reduced_motion();
                let is_indeterminate = matches!(
                    p.phase,
                    DirectoryMovePhase::Preparing | DirectoryMovePhase::Cleaning
                ) || (p.total_files == 0
                    && p.total_bytes == 0
                    && p.phase != DirectoryMovePhase::Complete);

                let done_size = format_bytes_for_dialog(p.bytes_completed);
                let total_size = format_bytes_for_dialog(p.total_bytes);
                let (detail_left, detail_right) = match p.phase {
                    DirectoryMovePhase::Preparing if p.total_files == 0 => {
                        ("Scanning source folder…".to_string(), String::new())
                    }
                    DirectoryMovePhase::Preparing => (
                        format!(
                            "{} files ({total_size}) · Preparing destination folder…",
                            p.total_files
                        ),
                        String::new(),
                    ),
                    DirectoryMovePhase::Cleaning => (
                        format!(
                            "{} / {} files ({total_size}) · Removing old folder…",
                            p.total_files, p.total_files
                        ),
                        String::new(),
                    ),
                    _ if is_indeterminate => {
                        ("Preparing files…".to_string(), String::new())
                    }
                    _ => (
                        format!(
                            "{} / {} files ({done_size} / {total_size})",
                            p.files_completed, p.total_files
                        ),
                        format!("{pct:.0}%"),
                    ),
                };

                card()
                    .id("modal-move-dir")
                    .max_w(px(540.0))
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .font_family(FONT_DISPLAY)
                                    .text_size(px(26.0))
                                    .text_color(rgb(BONE))
                                    .child("Moving the Minecraft folder…"),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(14.0))
                                    .text_color(rgb(ASH))
                                    .child(phase_label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .gap_2()
                                    .font_family(FONT_MONO)
                                    .text_size(px(12.0))
                                    .child(div().text_color(rgb(ASH)).child(detail_left))
                                    .when(!detail_right.is_empty(), |row| {
                                        row.child(div().text_color(rgb(BONE)).child(detail_right))
                                    }),
                            )
                            .child(maraha_progress_bar(
                                "move-dir-progress-fill",
                                6.0,
                                pct,
                                is_indeterminate,
                                reduced_motion,
                                true,
                            ))
                            .child(
                                div()
                                    .h(px(16.0))
                                    .flex_shrink_0()
                                    .w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis_middle()
                                    .font_family(FONT_MONO)
                                    .text_size(px(10.0))
                                    .line_height(px(16.0))
                                    .text_color(rgb(ASH))
                                    .child(
                                        p.current_file
                                            .clone()
                                            .unwrap_or_else(|| " ".to_string()),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .p_3()
                            .bg(rgb(VAULT_DEEP))
                            .border_1()
                            .border_color(rgba(HAIRLINE))
                            .font_family(FONT_SANS)
                            .text_size(px(12.0))
                            .text_color(rgb(ASH))
                            .child("Keep the launcher open until the move finishes."),
                    )
            } else {
                card()
                    .id("modal-move-dir")
                    .max_w(px(540.0))
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .font_family(FONT_DISPLAY)
                                    .text_size(px(26.0))
                                    .text_color(rgb(BONE))
                                    .child("Move the Minecraft folder?"),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(14.0))
                                    .text_color(rgb(ASH))
                                    .child(
                                        "This moves Minecraft, mods, worlds, screenshots, resource packs and Java.",
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .p_3()
                            .bg(rgb(VAULT_DEEP))
                            .border_1()
                            .border_color(rgba(HAIRLINE))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_family(FONT_SANS)
                                            .text_size(px(11.0))
                                            .text_color(rgb(ASH))
                                            .child("FROM"),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis_middle()
                                            .font_family(FONT_MONO)
                                            .text_size(px(12.0))
                                            .text_color(rgb(BONE))
                                            .child(app.settings.game_dir.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_family(FONT_SANS)
                                            .text_size(px(11.0))
                                            .text_color(rgb(ASH))
                                            .child("TO"),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis_middle()
                                            .font_family(FONT_MONO)
                                            .text_size(px(12.0))
                                            .text_color(rgb(BONE))
                                            .child(target.clone()),
                                    ),
                            ),
                    )
                    .when_some(error.as_ref(), |el, err| {
                        el.child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(13.0))
                                .text_color(rgb(MIASMA))
                                .child(err.clone()),
                        )
                    })
                    .child(
                        div()
                            .pt_4()
                            .border_t_1()
                            .border_color(rgba(HAIRLINE))
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child({
                                let state = if app.actions.moving_dir {
                                    ButtonVisual::Disabled
                                } else {
                                    ButtonVisual::Enabled
                                };
                                let btn = btn_secondary_state("btn-cancel-move", "Cancel", state);
                                if state == ButtonVisual::Enabled {
                                    btn.on_click(cx.listener(|this, _, _, cx| {
                                        this.active_modal = None;
                                        cx.notify();
                                    }))
                                } else {
                                    btn
                                }
                            })
                            .child({
                                let state = if app.actions.moving_dir {
                                    ButtonVisual::Busy
                                } else {
                                    ButtonVisual::Enabled
                                };
                                let btn = btn_primary_state(
                                    "btn-confirm-move",
                                    if app.actions.moving_dir {
                                        "Moving…"
                                    } else {
                                        "Move folder"
                                    },
                                    state,
                                );
                                if state == ButtonVisual::Enabled {
                                    btn.on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_move_directory(target_ok.clone(), cx);
                                    }))
                                } else {
                                    btn
                                }
                            }),
                    )
            }
        }

        ActiveModal::RemoveFilesConfirm {
            plan,
            reset_settings,
        } => {
            let size_str = format_bytes_for_dialog(plan.total_bytes);
            let reset_val = *reset_settings;
            card()
                .id("modal-remove-files")
                .max_w(px(540.0))
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .p_6()
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .font_family(FONT_DISPLAY)
                        .text_size(px(26.0))
                        .text_color(rgb(BONE))
                        .child(format!("Remove {size_str} of game files?")),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .font_family(FONT_SANS)
                        .text_size(px(14.0))
                        .text_color(rgb(ASH))
                        .child(format!(
                            "Deletes {} entries in {} (worlds and personal saves outside managed folders are preserved).",
                            plan.entries.len(),
                            plan.game_dir
                        )),
                )
                .child({
                    let removing = app.actions.removing_files;
                    let chk = div()
                        .id("chk-reset-settings")
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .size(px(14.0))
                                .border_1()
                                .border_color(if reset_val { rgb(GILT) } else { rgba(HAIRLINE) })
                                .bg(if reset_val { rgb(GILT) } else { rgb(VAULT_DEEP) }),
                        )
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(13.0))
                                .text_color(rgb(BONE))
                                .child("Also reset launcher settings and sign out"),
                        );
                    if removing {
                        chk.opacity(0.45).cursor_default()
                    } else {
                        chk.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                            if let Some(ActiveModal::RemoveFilesConfirm { reset_settings, .. }) =
                                &mut this.active_modal
                            {
                                *reset_settings = !*reset_settings;
                                cx.notify();
                            }
                        }))
                    }
                })
                .child(
                    div()
                        .pt_4()
                        .border_t_1()
                        .border_color(rgba(HAIRLINE))
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child({
                            let state = if app.actions.removing_files {
                                ButtonVisual::Disabled
                            } else {
                                ButtonVisual::Enabled
                            };
                            let btn = btn_secondary_state("mdl-rm-cancel", "Cancel", state);
                            if state == ButtonVisual::Enabled {
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.active_modal = None;
                                    cx.notify();
                                }))
                            } else {
                                btn
                            }
                        })
                        .child({
                            let global_busy = app
                                .actions
                                .is_global_mutation_busy(app.game_running, app.is_operation_busy);
                            let state = if app.actions.removing_files {
                                ButtonVisual::Busy
                            } else if global_busy {
                                ButtonVisual::Disabled
                            } else {
                                ButtonVisual::Enabled
                            };
                            let btn = btn_danger_sm_state(
                                "mdl-rm-confirm",
                                if app.actions.removing_files {
                                    "Removing…"
                                } else {
                                    "Remove files"
                                },
                                state,
                            );
                            if state == ButtonVisual::Enabled {
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirm_remove_game_files(reset_val, cx);
                                }))
                            } else {
                                btn
                            }
                        }),
                )
        }

        ActiveModal::Diagnostics {
            consent_checked,
            upload_result,
            error,
        } => {
            if let Some(uploaded) = upload_result {
                let ref_id = uploaded.id.clone();
                let ref_id_copy = ref_id.clone();
                let expiry = format_iso_expiry(&uploaded.expires_at);
                let size_str = format_bytes_for_dialog(uploaded.size_bytes);
                let file_noun = if uploaded.file_count == 1 {
                    "file"
                } else {
                    "files"
                };
                let copied = app.actions.diagnostics_id_copied;

                card()
                    .id("modal-diagnostics-result")
                    .max_w(px(540.0))
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(11.0))
                                    .text_color(rgb(GILT))
                                    .child("DIAGNOSTICS SENT"),
                            )
                            .child(
                                div()
                                    .font_family(FONT_DISPLAY)
                                    .text_size(px(26.0))
                                    .text_color(rgb(BONE))
                                    .child("Diagnostic bundle uploaded"),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(14.0))
                                    .text_color(rgb(ASH))
                                    .child(
                                        "Paste this reference ID into #new-ticket or #feedback-qa so staff can review your logs.",
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .p_4()
                            .bg(rgb(VAULT_DEEP))
                            .border_1()
                            .border_color(rgba(HAIRLINE))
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
                                            .font_family(FONT_SANS)
                                            .text_size(px(11.0))
                                            .text_color(rgb(ASH))
                                            .child("REFERENCE ID"),
                                    )
                                    .child(
                                        div()
                                            .font_family(FONT_MONO)
                                            .text_size(px(11.0))
                                            .text_color(rgb(ASH))
                                            .child(format!(
                                                "{} {file_noun} · {size_str}",
                                                uploaded.file_count
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(22.0))
                                    .text_color(rgb(GILT_BRIGHT))
                                    .child(ref_id),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(12.0))
                                    .text_color(rgb(ASH))
                                    .child(format!(
                                        "Expires {expiry} · automatically deleted after 14 days."
                                    )),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(12.0))
                                    .text_color(rgb(MIASMA))
                                    .child("Copied to clipboard automatically."),
                            ),
                    )
                    .child(
                        div()
                            .pt_4()
                            .border_t_1()
                            .border_color(rgba(HAIRLINE))
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child({
                                let btn = btn_secondary_state(
                                    "btn-diag-copy-id",
                                    if copied { "Copied" } else { "Copy ID" },
                                    ButtonVisual::Enabled,
                                );
                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_diagnostic_reference_id(ref_id_copy.clone(), cx);
                                }))
                            })
                            .child(
                                btn_primary_state(
                                    "btn-diag-done",
                                    "Done",
                                    ButtonVisual::Enabled,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_diagnostics_modal(cx);
                                })),
                            ),
                    )
            } else {
                let checked = *consent_checked;
                let signed_in = app.user.is_some();
                let uploading = app.actions.diagnostics_uploading;
                let exporting = app.actions.diagnostics_exporting;
                let busy = uploading || exporting;

                let send_state = if uploading {
                    ButtonVisual::Busy
                } else if exporting || !checked || !signed_in {
                    ButtonVisual::Disabled
                } else {
                    ButtonVisual::Enabled
                };

                let save_state = if exporting {
                    ButtonVisual::Busy
                } else if uploading {
                    ButtonVisual::Disabled
                } else {
                    ButtonVisual::Enabled
                };

                let cancel_state = if busy {
                    ButtonVisual::Disabled
                } else {
                    ButtonVisual::Enabled
                };

                card()
                    .id("modal-diagnostics-confirm")
                    .max_w(px(560.0))
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(11.0))
                                    .text_color(rgb(ASH))
                                    .child("DIAGNOSTICS"),
                            )
                            .child(
                                div()
                                    .font_family(FONT_DISPLAY)
                                    .text_size(px(26.0))
                                    .text_color(rgb(BONE))
                                    .child("Send diagnostic bundle"),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(14.0))
                                    .text_color(rgb(ASH))
                                    .child(
                                        "Create a redacted troubleshooting archive to share with Lampas staff or save on your computer.",
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .p_3p5()
                            .bg(rgb(VAULT_DEEP))
                            .border_1()
                            .border_color(rgba(HAIRLINE))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(11.0))
                                    .text_color(rgb(ASH))
                                    .child("WHAT IS BUNDLED"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .font_family(FONT_SANS)
                                    .text_size(px(13.0))
                                    .text_color(rgb(BONE))
                                    .child("• Redacted latest.log and recent Minecraft crash reports")
                                    .child("• Redacted launcher.log")
                                    .child("• Hardware, OS, Java, and Lampas pack metadata"),
                            )
                            .child(
                                div()
                                    .pt_1()
                                    .border_t_1()
                                    .border_color(rgba(HAIRLINE))
                                    .font_family(FONT_SANS)
                                    .text_size(px(12.0))
                                    .text_color(rgb(ASH))
                                    .child(
                                        "Sent to Lampas Portal for staff troubleshooting only and auto-deleted after 14 days. Redaction is best-effort (credentials, chat lines, OS usernames, and tokens are stripped; save a .zip locally first if you want to inspect it).",
                                    ),
                            ),
                    )
                    .child({
                        let chk = div()
                            .id("chk-diagnostics-consent")
                            .flex()
                            .items_start()
                            .gap_2p5()
                            .child(
                                div()
                                    .mt(px(2.0))
                                    .size(px(14.0))
                                    .flex_shrink_0()
                                    .border_1()
                                    .border_color(if checked {
                                        rgb(GILT)
                                    } else {
                                        rgba(HAIRLINE)
                                    })
                                    .bg(if checked {
                                        rgb(GILT)
                                    } else {
                                        rgb(VAULT_DEEP)
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(FONT_SANS)
                                    .text_size(px(13.0))
                                    .text_color(rgb(BONE))
                                    .child(
                                        "I understand this sends redacted logs and system info to Lampas Portal for staff troubleshooting.",
                                    ),
                            );
                        if busy {
                            chk.opacity(0.45).cursor_default()
                        } else {
                            chk.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_diagnostics_consent(cx);
                            }))
                        }
                    })
                    .when(!signed_in, |el| {
                        el.child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(13.0))
                                .text_color(rgb(ASH))
                                .child("Sign in to send to staff, or save a .zip locally."),
                        )
                    })
                    .when_some(error.as_ref(), |el, err| {
                        el.child(
                            div()
                                .p_2p5()
                                .bg(rgb(VAULT_DEEP))
                                .border_l_2()
                                .border_color(rgb(MIASMA))
                                .font_family(FONT_SANS)
                                .text_size(px(13.0))
                                .text_color(rgb(MIASMA))
                                .child(err.clone()),
                        )
                    })
                    .child(
                        div()
                            .pt_4()
                            .border_t_1()
                            .border_color(rgba(HAIRLINE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child({
                                let btn = btn_secondary_state(
                                    "btn-diag-cancel",
                                    "Cancel",
                                    cancel_state,
                                );
                                if cancel_state == ButtonVisual::Enabled {
                                    btn.on_click(cx.listener(|this, _, _, cx| {
                                        this.close_diagnostics_modal(cx);
                                    }))
                                } else {
                                    btn
                                }
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child({
                                        let btn = btn_secondary_state(
                                            "btn-diag-save-local",
                                            if exporting {
                                                "Saving…"
                                            } else {
                                                "Save .zip locally"
                                            },
                                            save_state,
                                        );
                                        if save_state == ButtonVisual::Enabled {
                                            btn.on_click(cx.listener(|this, _, _, cx| {
                                                this.export_diagnostic_bundle(cx);
                                            }))
                                        } else {
                                            btn
                                        }
                                    })
                                    .child({
                                        let btn = btn_primary_state(
                                            "btn-diag-send",
                                            if uploading {
                                                "Sending…"
                                            } else {
                                                "Send to staff"
                                            },
                                            send_state,
                                        );
                                        if send_state == ButtonVisual::Enabled {
                                            btn.on_click(cx.listener(|this, _, _, cx| {
                                                this.upload_diagnostic_bundle(cx);
                                            }))
                                        } else {
                                            btn
                                        }
                                    }),
                            ),
                    )
            }
        }
    };

    div()
        .id("modal-overlay")
        .occlude()
        .absolute()
        .inset_0()
        .p_6()
        .bg(rgba(0x0d0a18cc))
        .flex()
        .items_center()
        .justify_center()
        .child(body)
}

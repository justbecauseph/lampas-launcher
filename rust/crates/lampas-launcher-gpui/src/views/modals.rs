use gpui::{Context, FontWeight, div, prelude::*, px, rgb, rgba};
use lampas_launcher_core::types::DirectoryMovePhase;

use crate::app_state::{ActiveModal, LauncherApp};
use crate::theme::{
    ASH, BONE, DUSK_RAISED, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, GILT_BRIGHT, HAIRLINE,
    MIASMA, VAULT_DEEP, card, pill,
};
use crate::utils::format_bytes_for_dialog;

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
                            .font_family(FONT_MONO)
                            .text_size(px(10.0))
                            .text_color(rgb(ASH))
                            .child("FIRST-TIME SETUP"),
                    )
                    .child(
                        div()
                            .font_family(FONT_DISPLAY)
                            .text_size(px(22.0))
                            .text_color(rgb(BONE))
                            .child("Choose where to install Minecraft"),
                    )
                    .child(
                        div()
                            .font_family(FONT_SANS)
                            .text_size(px(13.0))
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
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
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
                            .child(
                                pill("Browse…", false)
                                    .id("btn-initial-browse")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.prompt_initial_directory(cx);
                                    })),
                            ),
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
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(rgb(MIASMA))
                                .child(err.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .id("btn-initial-confirm")
                            .px_4()
                            .py_2()
                            .bg(rgb(GILT))
                            .hover(|s| s.bg(rgb(GILT_BRIGHT)))
                            .text_color(rgb(VAULT_DEEP))
                            .font_family(FONT_SANS)
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(13.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_initial_directory(cx);
                            }))
                            .child("Use this folder"),
                    ),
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
                let mb_done = (p.bytes_completed as f64) / (1024.0 * 1024.0);
                let mb_total = (p.total_bytes as f64) / (1024.0 * 1024.0);
                let pct = p.percent.clamp(0.0, 100.0) as f32;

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
                                    .text_size(px(22.0))
                                    .text_color(rgb(BONE))
                                    .child("Moving the Minecraft folder…"),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(13.0))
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
                                    .font_family(FONT_MONO)
                                    .text_size(px(11.0))
                                    .text_color(rgb(ASH))
                                    .child(format!(
                                        "{} / {} files ({mb_done:.0} MB / {mb_total:.0} MB)",
                                        p.files_completed, p.total_files
                                    ))
                                    .child(format!("{pct:.0}%")),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(6.0))
                                    .bg(rgb(VAULT_DEEP))
                                    .border_1()
                                    .border_color(rgba(HAIRLINE))
                                    .child(
                                        div()
                                            .w(gpui::relative(pct / 100.0))
                                            .h_full()
                                            .bg(rgb(MIASMA)),
                                    ),
                            )
                            .when_some(p.current_file.as_ref(), |el, f| {
                                el.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis_middle()
                                        .font_family(FONT_MONO)
                                        .text_size(px(10.0))
                                        .text_color(rgb(ASH))
                                        .child(f.clone()),
                                )
                            }),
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
                                    .text_size(px(22.0))
                                    .text_color(rgb(BONE))
                                    .child("Move the Minecraft folder?"),
                            )
                            .child(
                                div()
                                    .font_family(FONT_SANS)
                                    .text_size(px(13.0))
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
                                            .font_family(FONT_MONO)
                                            .text_size(px(10.0))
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
                                            .text_size(px(11.0))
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
                                            .font_family(FONT_MONO)
                                            .text_size(px(10.0))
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
                                            .text_size(px(11.0))
                                            .text_color(rgb(BONE))
                                            .child(target.clone()),
                                    ),
                            ),
                    )
                    .when_some(error.as_ref(), |el, err| {
                        el.child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(rgb(MIASMA))
                                .child(err.clone()),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(pill("Cancel", false).id("btn-cancel-move").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.active_modal = None;
                                    cx.notify();
                                }),
                            ))
                            .child(
                                div()
                                    .id("btn-confirm-move")
                                    .px_4()
                                    .py_1p5()
                                    .bg(rgb(GILT))
                                    .hover(|s| s.bg(rgb(GILT_BRIGHT)))
                                    .text_color(rgb(VAULT_DEEP))
                                    .font_family(FONT_SANS)
                                    .font_weight(FontWeight::BOLD)
                                    .text_size(px(13.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_move_directory(target_ok.clone(), cx);
                                    }))
                                    .child("Move folder"),
                            ),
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
                        .text_size(px(22.0))
                        .text_color(rgb(BONE))
                        .child(format!("Remove {size_str} of game files?")),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .font_family(FONT_SANS)
                        .text_size(px(13.0))
                        .text_color(rgb(ASH))
                        .child(format!(
                            "Deletes {} entries in {} (worlds and personal saves outside managed folders are preserved).",
                            plan.entries.len(),
                            plan.game_dir
                        )),
                )
                .child(
                    div()
                        .id("chk-reset-settings")
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(ActiveModal::RemoveFilesConfirm { reset_settings, .. }) =
                                &mut this.active_modal
                            {
                                *reset_settings = !*reset_settings;
                                cx.notify();
                            }
                        }))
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
                        ),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(pill("Cancel", false).id("mdl-rm-cancel").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.active_modal = None;
                                cx.notify();
                            }),
                        ))
                        .child(
                            div()
                                .id("mdl-rm-confirm")
                                .px_4()
                                .py_1p5()
                                .bg(rgb(DUSK_RAISED))
                                .border_1()
                                .border_color(rgb(MIASMA))
                                .text_color(rgb(MIASMA))
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(13.0))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirm_remove_game_files(reset_val, cx);
                                }))
                                .child("Remove files"),
                        ),
                )
        }
    };

    div()
        .absolute()
        .inset_0()
        .p_6()
        .bg(rgba(0x0d0a18cc))
        .flex()
        .items_center()
        .justify_center()
        .child(body)
}

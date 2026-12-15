use gpui::{Context, FontWeight, div, prelude::*, px, rgb, rgba};

use crate::app_state::{ActiveModal, LauncherApp};
use crate::theme::{
    ASH, BONE, EMBER, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, HAIRLINE, MIASMA, VAULT_DEEP,
    card, pill,
};

pub fn render_modal_overlay(
    app: &LauncherApp,
    modal: &ActiveModal,
    cx: &mut Context<LauncherApp>,
) -> impl IntoElement {
    let body = match modal {
        ActiveModal::InitialDir {
            target,
            validation_error,
        } => {
            let target_ok = target.clone();
            card()
                .w(px(520.0))
                .p_6()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .font_family(FONT_DISPLAY)
                        .text_size(px(22.0))
                        .text_color(rgb(BONE))
                        .child("Choose Game Directory"),
                )
                .child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(px(11.0))
                        .text_color(rgb(ASH))
                        .child(target.clone()),
                )
                .when_some(validation_error.as_ref(), |el, err| {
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
                        .child(pill("Cancel", false).id("mdl-init-cancel").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.active_modal = None;
                                cx.notify();
                            }),
                        ))
                        .child(
                            div()
                                .id("mdl-init-confirm")
                                .px_4()
                                .py_1p5()
                                .bg(rgb(GILT))
                                .text_color(rgb(VAULT_DEEP))
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(13.0))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirm_move_directory(target_ok.clone(), cx);
                                }))
                                .child("Use Directory"),
                        ),
                )
        }
        ActiveModal::MoveDir {
            target,
            progress,
            error,
        } => {
            let target_ok = target.clone();
            card()
                .w(px(520.0))
                .p_6()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .font_family(FONT_DISPLAY)
                        .text_size(px(22.0))
                        .text_color(rgb(BONE))
                        .child("Move Game Directory"),
                )
                .child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(px(11.0))
                        .text_color(rgb(ASH))
                        .child(format!("Target: {target}")),
                )
                .when_some(progress.as_ref(), |el, p| {
                    el.child(
                        div()
                            .p_3()
                            .bg(rgb(VAULT_DEEP))
                            .border_1()
                            .border_color(rgba(HAIRLINE))
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .text_color(rgb(MIASMA))
                            .child(format!(
                                "{:?}: {}/{} files ({:.0}%)",
                                p.phase, p.files_completed, p.total_files, p.percent
                            )),
                    )
                })
                .when_some(error.as_ref(), |el, err| {
                    el.child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .text_color(rgb(EMBER))
                            .child(err.clone()),
                    )
                })
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(pill("Cancel", false).id("mdl-mv-cancel").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.active_modal = None;
                                cx.notify();
                            }),
                        ))
                        .child(
                            div()
                                .id("mdl-mv-confirm")
                                .px_4()
                                .py_1p5()
                                .bg(rgb(GILT))
                                .text_color(rgb(VAULT_DEEP))
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(13.0))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirm_move_directory(target_ok.clone(), cx);
                                }))
                                .child("Move Files"),
                        ),
                )
        }
        ActiveModal::RemoveFilesConfirm => card()
            .w(px(500.0))
            .p_6()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .font_family(FONT_DISPLAY)
                    .text_size(px(22.0))
                    .text_color(rgb(BONE))
                    .child("Remove Game Files?"),
            )
            .child(
                div()
                    .font_family(FONT_SANS)
                    .text_size(px(13.0))
                    .text_color(rgb(ASH))
                    .child(format!(
                        "This will delete managed Lampas files in {} while preserving pre-existing entries.",
                        app.settings.game_dir
                    )),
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
                            .bg(rgb(EMBER))
                            .text_color(rgb(VAULT_DEEP))
                            .font_family(FONT_SANS)
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(13.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_remove_game_files(cx);
                            }))
                            .child("Remove Files"),
                    ),
            ),
    };

    div()
        .absolute()
        .inset_0()
        .bg(rgba(0x0d0a18cc))
        .flex()
        .items_center()
        .justify_center()
        .child(body)
}

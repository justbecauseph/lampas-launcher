use gpui::{Context, ExternalPaths, FontWeight, div, prelude::*, px, rgb, rgba};
use lampas_launcher_core::types::{ResourcePackCompatibility, ResourcePackSource};

use crate::app_state::LauncherApp;
use crate::theme::{
    ASH, BONE, DUSK_RAISED, EMBER, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, HAIRLINE, MIASMA,
    VAULT, VAULT_DEEP, card,
};

pub fn render_resource_packs_view(
    app: &LauncherApp,
    cx: &mut Context<LauncherApp>,
) -> impl IntoElement {
    let listing = &app.resource_packs;
    let pack_managed: Vec<_> = listing
        .packs
        .iter()
        .filter(|p| p.source == ResourcePackSource::Pack)
        .collect();
    let custom_packs: Vec<_> = listing
        .packs
        .iter()
        .filter(|p| p.source == ResourcePackSource::Custom)
        .collect();

    let can_toggle = listing.options_readable && listing.game_options_exist;

    let render_row = |idx: usize,
                      filename: String,
                      enabled: bool,
                      compat: Option<ResourcePackCompatibility>,
                      is_custom: bool| {
        let (compat_label, compat_color) = match compat {
            Some(ResourcePackCompatibility::Compatible) => ("Compatible", MIASMA),
            Some(ResourcePackCompatibility::Old) => ("Old format", GILT),
            Some(ResourcePackCompatibility::New) => ("Newer format", GILT),
            _ => ("Unknown", ASH),
        };
        let fname_toggle = filename.clone();
        let fname_remove = filename.clone();

        card()
            .px_3()
            .py_2p5()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .font_family(FONT_SANS)
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(14.0))
                            .text_color(rgb(BONE))
                            .child(filename),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .bg(rgb(VAULT_DEEP))
                            .border_1()
                            .border_color(rgb(compat_color))
                            .font_family(FONT_MONO)
                            .text_size(px(10.0))
                            .text_color(rgb(compat_color))
                            .child(compat_label),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(is_custom, |el| {
                        el.child(
                            div()
                                .id(("rm-rp", idx))
                                .px_2()
                                .py_1()
                                .border_1()
                                .border_color(rgb(EMBER))
                                .text_color(rgb(EMBER))
                                .font_family(FONT_MONO)
                                .text_size(px(10.0))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_resource_pack(fname_remove.clone(), cx);
                                }))
                                .child("Remove"),
                        )
                    })
                    .child(
                        div()
                            .id(("tgl-rp", idx))
                            .px_2p5()
                            .py_1()
                            .border_1()
                            .border_color(if enabled { rgb(MIASMA) } else { rgba(HAIRLINE) })
                            .text_color(if !can_toggle {
                                rgb(ASH)
                            } else if enabled {
                                rgb(MIASMA)
                            } else {
                                rgb(ASH)
                            })
                            .font_family(FONT_MONO)
                            .text_size(px(10.0))
                            .when(can_toggle, |b| {
                                b.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_resource_pack(fname_toggle.clone(), !enabled, cx);
                                }))
                            })
                            .child(if enabled { "Enabled" } else { "Disabled" }),
                    ),
            )
    };

    div()
        .id("rp-drop-zone")
        .flex_1()
        .h_full()
        .bg(rgb(VAULT))
        .p_6()
        .flex()
        .flex_col()
        .gap_4()
        .drag_over::<ExternalPaths>(|style, _, _, _| {
            style.border_1().border_color(rgb(GILT))
        })
        .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
            let strs: Vec<String> = paths
                .paths()
                .iter()
                .filter_map(|p| p.to_str().map(str::to_string))
                .collect();
            if !strs.is_empty() {
                this.add_resource_pack_paths(strs, cx);
            }
        }))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(FONT_DISPLAY)
                        .text_size(px(26.0))
                        .text_color(rgb(BONE))
                        .child("Resource Packs"),
                )
                .child(
                    div()
                        .id("btn-add-rp")
                        .px_3()
                        .py_1p5()
                        .border_1()
                        .border_color(rgb(GILT))
                        .bg(rgb(DUSK_RAISED))
                        .text_color(rgb(BONE))
                        .font_family(FONT_MONO)
                        .text_size(px(11.0))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prompt_add_resource_packs(cx);
                        }))
                        .child("Add Resource Pack"),
                ),
        )
        .when(!can_toggle, |el| {
            el.child(
                div()
                    .p_3()
                    .bg(rgb(VAULT_DEEP))
                    .border_1()
                    .border_color(rgb(MIASMA))
                    .font_family(FONT_MONO)
                    .text_size(px(11.0))
                    .text_color(rgb(MIASMA))
                    .child(
                        listing
                            .message
                            .clone()
                            .unwrap_or_else(|| "options.txt not readable yet; toggles disabled.".into()),
                    ),
            )
        })
        .child(
            div()
                .font_family(FONT_MONO)
                .text_size(px(11.0))
                .text_color(rgb(ASH))
                .child("SERVER PACK-MANAGED"),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(pack_managed.into_iter().enumerate().map(|(i, p)| {
                    render_row(i, p.filename.clone(), p.enabled, p.compatibility, false)
                })),
        )
        .child(
            div()
                .font_family(FONT_MONO)
                .text_size(px(11.0))
                .text_color(rgb(ASH))
                .child("CUSTOM .ZIP PACKS (DROP .ZIP HERE)"),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(custom_packs.into_iter().enumerate().map(|(i, p)| {
                    render_row(
                        1000 + i,
                        p.filename.clone(),
                        p.enabled,
                        p.compatibility,
                        true,
                    )
                })),
        )
}

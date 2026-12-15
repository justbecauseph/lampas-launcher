use gpui::{Context, ExternalPaths, FontWeight, div, img, prelude::*, px, rgb, rgba, uniform_list};
use lampas_launcher_core::types::ModSource;

use crate::app_state::{LauncherApp, ModsFilter, ModsMode};
use crate::theme::{
    ASH, BONE, DUSK_RAISED, EMBER, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, HAIRLINE, MIASMA,
    VAULT, VAULT_DEEP, card, pill,
};

pub fn render_mods_view(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let categories = app.all_mod_categories();
    let filtered = app.filtered_mods();
    let filtered_len = filtered.len();
    let shaders_len = app.custom_shaders.len();
    let is_mods = app.mods_mode == ModsMode::Mods;

    let filter_pill = |id: &'static str, label: &'static str, f: ModsFilter| {
        let active = app.mods_filter == f;
        pill(label, active)
            .id(id)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.mods_filter = f;
                cx.notify();
            }))
    };

    div()
        .id("mods-drop-zone")
        .flex_1()
        .h_full()
        .bg(rgb(VAULT))
        .p_6()
        .flex()
        .flex_col()
        .gap_3()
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
                this.add_mod_paths(strs, cx);
            }
        }))
        .child(
            div()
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
                                .font_family(FONT_DISPLAY)
                                .text_size(px(26.0))
                                .text_color(rgb(BONE))
                                .child("Mods & Shaders"),
                        )
                        .child(
                            pill("Mods", is_mods)
                                .id("mode-mods")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mods_mode = ModsMode::Mods;
                                    cx.notify();
                                })),
                        )
                        .child(
                            pill("Shaders", !is_mods)
                                .id("mode-shaders")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mods_mode = ModsMode::Shaders;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("btn-add-mod-files")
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
                                    this.prompt_add_mod_files(cx);
                                }))
                                .child("Add Files"),
                        )
                        .child(
                            div()
                                .id("btn-repair-mods")
                                .px_3()
                                .py_1p5()
                                .border_1()
                                .border_color(rgb(MIASMA))
                                .text_color(rgb(MIASMA))
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.trigger_repair(cx);
                                }))
                                .child("Repair game files"),
                        ),
                ),
        )
        .when(is_mods, |el| {
            el.child(app.mods_search_input.clone())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child(filter_pill("mf-all", "All", ModsFilter::All))
                        .child(filter_pill("mf-opt", "Optional", ModsFilter::Optional))
                        .child(filter_pill("mf-req", "Required", ModsFilter::Required))
                        .child(filter_pill("mf-dis", "Disabled", ModsFilter::Disabled))
                        .child(filter_pill("mf-cus", "Custom", ModsFilter::Custom))
                        .children(categories.into_iter().enumerate().map(|(idx, cat)| {
                            let active = app.mods_category.as_deref() == Some(cat.as_str());
                            let cat_clone = cat.clone();
                            pill(cat, active)
                                .id(("mf-cat", idx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.mods_category.as_deref() == Some(cat_clone.as_str()) {
                                        this.mods_category = None;
                                    } else {
                                        this.mods_category = Some(cat_clone.clone());
                                    }
                                    cx.notify();
                                }))
                        })),
                )
                .child(
                    div()
                        .flex_1()
                        .w_full()
                        .bg(rgb(VAULT_DEEP))
                        .border_1()
                        .border_color(rgba(HAIRLINE))
                        .p_2()
                        .child(
                            uniform_list(
                                "mods-virtual-list",
                                filtered_len,
                                cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                                    let items = this.filtered_mods();
                                    range
                                        .filter_map(|ix| items.get(ix).copied())
                                        .enumerate()
                                        .map(|(offset, m)| {
                                            let title = m
                                                .name
                                                .clone()
                                                .or_else(|| m.filename.clone())
                                                .unwrap_or_else(|| m.id.clone());
                                            let initial = title
                                                .chars()
                                                .next()
                                                .unwrap_or('M')
                                                .to_uppercase()
                                                .to_string();
                                            let toggle_key = m
                                                .filename
                                                .clone()
                                                .unwrap_or_else(|| m.id.clone());
                                            let filename_for_remove = m.filename.clone();
                                            let next_enabled = !m.enabled;
                                            let is_custom = m.source == ModSource::Custom;
                                            let icon_url = if this.settings.external_images {
                                                m.icon_url.clone()
                                            } else {
                                                None
                                            };

                                            card()
                                                .id(("mod-row", offset))
                                                .w_full()
                                                .h(px(62.0))
                                                .mb_1p5()
                                                .px_3()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_3()
                                                        .child(match icon_url {
                                                            Some(url) => img(url)
                                                                .size(px(36.0))
                                                                .into_any_element(),
                                                            None => div()
                                                                .size(px(36.0))
                                                                .bg(rgb(VAULT_DEEP))
                                                                .border_1()
                                                                .border_color(rgba(HAIRLINE))
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .font_family(FONT_MONO)
                                                                .text_size(px(14.0))
                                                                .text_color(rgb(GILT))
                                                                .child(initial)
                                                                .into_any_element(),
                                                        })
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
                                                                        .child(title),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .font_family(FONT_MONO)
                                                                        .text_size(px(10.0))
                                                                        .text_color(rgb(ASH))
                                                                        .child(
                                                                            m.description
                                                                                .clone()
                                                                                .unwrap_or_default(),
                                                                        ),
                                                                ),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .when(is_custom, |row| {
                                                            let fname = filename_for_remove
                                                                .clone()
                                                                .unwrap_or_default();
                                                            row.child(
                                                                div()
                                                                    .id(("rm-mod", offset))
                                                                    .px_2()
                                                                    .py_1()
                                                                    .border_1()
                                                                    .border_color(rgb(EMBER))
                                                                    .text_color(rgb(EMBER))
                                                                    .font_family(FONT_MONO)
                                                                    .text_size(px(10.0))
                                                                    .cursor_pointer()
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.remove_custom_mod(
                                                                                fname.clone(),
                                                                                cx,
                                                                            );
                                                                        },
                                                                    ))
                                                                    .child("Remove"),
                                                            )
                                                        })
                                                        .child(if m.can_disable {
                                                            div()
                                                                .id(("tgl-mod", offset))
                                                                .px_2p5()
                                                                .py_1()
                                                                .border_1()
                                                                .border_color(if m.enabled {
                                                                    rgb(MIASMA)
                                                                } else {
                                                                    rgba(HAIRLINE)
                                                                })
                                                                .text_color(if m.enabled {
                                                                    rgb(MIASMA)
                                                                } else {
                                                                    rgb(ASH)
                                                                })
                                                                .font_family(FONT_MONO)
                                                                .text_size(px(10.0))
                                                                .cursor_pointer()
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.toggle_mod(
                                                                            toggle_key.clone(),
                                                                            next_enabled,
                                                                            cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .child(if m.enabled {
                                                                    "Enabled"
                                                                } else {
                                                                    "Disabled"
                                                                })
                                                                .into_any_element()
                                                        } else {
                                                            div()
                                                                .px_2p5()
                                                                .py_1()
                                                                .border_1()
                                                                .border_color(rgba(HAIRLINE))
                                                                .font_family(FONT_MONO)
                                                                .text_size(px(10.0))
                                                                .text_color(rgb(ASH))
                                                                .child("Required")
                                                                .into_any_element()
                                                        }),
                                                )
                                        })
                                        .collect()
                                }),
                            )
                            .track_scroll(&app.mods_scroll_handle)
                            .size_full(),
                        ),
                )
        })
        .when(!is_mods, |el| {
            el.child(
                div()
                    .flex_1()
                    .w_full()
                    .bg(rgb(VAULT_DEEP))
                    .border_1()
                    .border_color(rgba(HAIRLINE))
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(11.0))
                            .text_color(rgb(ASH))
                            .child(format!(
                                "{shaders_len} custom shader packs (drop .zip files here or click Add Files)"
                            )),
                    )
                    .children(app.custom_shaders.iter().enumerate().map(|(idx, sh)| {
                        let fname = sh.filename.clone();
                        card()
                            .px_3()
                            .py_2()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(12.0))
                                    .text_color(rgb(BONE))
                                    .child(sh.filename.clone()),
                            )
                            .child(
                                div()
                                    .id(("rm-shader", idx))
                                    .px_2()
                                    .py_1()
                                    .border_1()
                                    .border_color(rgb(EMBER))
                                    .text_color(rgb(EMBER))
                                    .font_family(FONT_MONO)
                                    .text_size(px(10.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_custom_shader(fname.clone(), cx);
                                    }))
                                    .child("Remove"),
                            )
                    })),
            )
        })
}

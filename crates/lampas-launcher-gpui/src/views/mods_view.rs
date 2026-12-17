use gpui::{Context, ExternalPaths, FontWeight, div, img, prelude::*, px, rgb, rgba, uniform_list};
use lampas_launcher_core::types::{KnownLocationId, ModCatalogEntry, ModSource};

use crate::action_guard::{open_location_key, open_url_key};
use crate::app_state::{LauncherApp, ModsFilter};
use crate::assets::{ICON_CHECK_SYNC, ICON_FOLDER, ICON_PLUS, ICON_REPAIR_COG};
use crate::theme::{
    ASH, BONE, ButtonVisual, DUSK_RAISED, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, GILT_BRIGHT,
    HAIRLINE, MIASMA, VAULT, VAULT_DEEP, btn_primary_icon_state, btn_secondary_icon_state,
};
use crate::utils::{clean_mod_display_name, format_size};

const MOD_CARD_HEIGHT: f32 = 128.0;
const MOD_ROW_GAP: f32 = 12.0;
const MOD_ROW_STRIDE: f32 = MOD_CARD_HEIGHT + MOD_ROW_GAP;

pub fn render_mods_view(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    let is_shaders = app.mods_filter == ModsFilter::Shaders;
    let total_count = if is_shaders {
        app.custom_shaders.len()
    } else {
        app.mod_catalog.len()
    };
    let filtered_count = if is_shaders {
        app.cached_filtered_shader_indices.len()
    } else {
        app.cached_filtered_mod_indices.len()
    };

    let global_busy = app
        .actions
        .is_global_mutation_busy(app.game_running, app.is_operation_busy);
    let sync_or_launch_active = app.actions.is_sync_or_launch_active();
    let add_state = if app.actions.adding_mods {
        ButtonVisual::Busy
    } else if global_busy {
        ButtonVisual::Disabled
    } else {
        ButtonVisual::Enabled
    };
    let repair_state = if app.actions.syncing && app.actions.syncing_repair {
        ButtonVisual::Busy
    } else if global_busy || sync_or_launch_active {
        ButtonVisual::Disabled
    } else {
        ButtonVisual::Enabled
    };
    let verify_state = if app.actions.syncing && !app.actions.syncing_repair {
        ButtonVisual::Busy
    } else if global_busy || sync_or_launch_active {
        ButtonVisual::Disabled
    } else {
        ButtonVisual::Enabled
    };
    let open_mods_dir_pending = app
        .actions
        .is_open_pending(open_location_key(KnownLocationId::ModsDir));
    let open_dir_state = if open_mods_dir_pending {
        ButtonVisual::Busy
    } else {
        ButtonVisual::Enabled
    };

    let (drop_mark, drop_title, drop_hint, add_label) = if is_shaders {
        (
            ".zip",
            "Drop shader packs (.zip) here",
            "Then pick it in-game under Options → Video Settings → Shader Packs.",
            "Add shader packs",
        )
    } else {
        (
            ".jar",
            "Drop mod files (.jar) here",
            "Mods you add here stay when the pack updates.",
            "Add your mods",
        )
    };

    let tab_btn = |id: &'static str, label: &'static str, f: ModsFilter| {
        let active = app.mods_filter == f;
        div()
            .id(id)
            .pb_1p5()
            .border_b_2()
            .border_color(if active { rgb(GILT) } else { rgba(0x00000000) })
            .text_color(if active { rgb(BONE) } else { rgb(ASH) })
            .hover(|s| s.text_color(rgb(BONE)))
            .font_family(FONT_SANS)
            .font_weight(FontWeight::NORMAL)
            .text_size(px(14.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_mods_filter(f, cx);
            }))
            .child(label)
    };

    let row_count = filtered_count.div_ceil(2);

    let (scroll_max_y, scroll_off_y) = {
        let state = app.mods_scroll_handle.0.borrow();
        let max_y = f32::from(state.base_handle.max_offset().y);
        let off_y = (-f32::from(state.base_handle.offset().y)).clamp(0.0, max_y.max(0.0));
        (max_y, off_y)
    };

    div()
        .id("mods-drop-zone")
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .h_full()
        .bg(rgb(VAULT))
        .px(px(36.0))
        .py(px(28.0))
        .flex()
        .flex_col()
        .gap_4()
        .drag_over::<ExternalPaths>(|style, _, _, _| style.border_1().border_color(rgb(GILT)))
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
        // .page-header
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_family(FONT_DISPLAY)
                                .text_size(px(32.0))
                                .line_height(px(35.2))
                                .text_color(rgb(BONE))
                                .child("Mods"),
                        )
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(14.0))
                                .text_color(rgb(ASH))
                                .child("Turn optional mods on or off, and add your own. Mods you add stay when the pack updates."),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child({
                            let btn = btn_primary_icon_state(
                                "btn-add-mods",
                                ICON_PLUS,
                                if app.actions.adding_mods {
                                    "Adding…"
                                } else {
                                    add_label
                                },
                                add_state,
                            );
                            if add_state == ButtonVisual::Enabled {
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.prompt_add_mod_files(cx);
                                }))
                            } else {
                                btn
                            }
                        })
                        .child({
                            let btn = btn_secondary_icon_state(
                                "btn-repair-pack",
                                ICON_REPAIR_COG,
                                if repair_state == ButtonVisual::Busy {
                                    "Repairing…"
                                } else {
                                    "Repair game files"
                                },
                                repair_state,
                            );
                            if repair_state == ButtonVisual::Enabled {
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.trigger_sync_check(true, cx);
                                }))
                            } else {
                                btn
                            }
                        })
                        .child({
                            let btn = btn_secondary_icon_state(
                                "btn-verify-pack",
                                ICON_CHECK_SYNC,
                                if verify_state == ButtonVisual::Busy {
                                    "Checking…"
                                } else {
                                    "Check files"
                                },
                                verify_state,
                            );
                            if verify_state == ButtonVisual::Enabled {
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.trigger_sync_check(false, cx);
                                }))
                            } else {
                                btn
                            }
                        })
                        .child({
                            let btn = btn_secondary_icon_state(
                                "btn-mods-open-dir",
                                ICON_FOLDER,
                                if open_mods_dir_pending {
                                    "Opening…"
                                } else {
                                    "Open mods folder"
                                },
                                open_dir_state,
                            );
                            if open_dir_state == ButtonVisual::Enabled {
                                btn.on_click(cx.listener(|this, _, _, cx| {
                                    this.open_known_location(KnownLocationId::ModsDir, cx);
                                }))
                            } else {
                                btn
                            }
                        }),
                ),
        )
        // .mods-panel
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .w_full()
                .bg(rgb(DUSK_RAISED))
                .border_1()
                .border_color(rgba(HAIRLINE))
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                // Header + Search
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
                                        .font_family(FONT_SANS)
                                        .text_size(px(11.0))
                                        .text_color(rgb(ASH))
                                        .child(if is_shaders {
                                            "INSTALLED SHADERS"
                                        } else {
                                            "INSTALLED MODS"
                                        }),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(11.0))
                                        .text_color(rgb(MIASMA))
                                        .child(format!("{filtered_count} of {total_count}")),
                                ),
                        )
                        .child(div().w(px(256.0)).child(app.mods_search_input.clone())),
                )
                // Underline filter bar
                .child(
                    div()
                        .border_b_1()
                        .border_color(rgba(HAIRLINE))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_4()
                        .child(tab_btn("mf-all", "All", ModsFilter::All))
                        .child(tab_btn("mf-mine", "My mods", ModsFilter::MyMods))
                        .child(tab_btn("mf-shaders", "Shaders", ModsFilter::Shaders))
                        .child(tab_btn("mf-opt", "Optional", ModsFilter::Optional))
                        .child(tab_btn("mf-dis", "Disabled", ModsFilter::Disabled))
                        .child(div().w(px(1.0)).h(px(14.0)).bg(rgba(HAIRLINE)))
                        .child(tab_btn(
                            "mf-cat-opt",
                            "Optimization",
                            ModsFilter::Category("Optimization"),
                        ))
                        .child(tab_btn(
                            "mf-cat-wg",
                            "World gen",
                            ModsFilter::Category("World gen"),
                        ))
                        .child(tab_btn(
                            "mf-cat-dec",
                            "Decoration",
                            ModsFilter::Category("Decoration"),
                        ))
                        .child(tab_btn(
                            "mf-cat-adv",
                            "Adventure",
                            ModsFilter::Category("Adventure"),
                        ))
                        .child(tab_btn(
                            "mf-cat-utl",
                            "Utility",
                            ModsFilter::Category("Utility"),
                        ))
                        .child(div().w(px(1.0)).h(px(14.0)).bg(rgba(HAIRLINE)))
                        .child(tab_btn("mf-req", "Required", ModsFilter::Required)),
                )
                // Drop zone
                .child({
                    let banner = div()
                        .id("mod-drop-banner")
                        .px_4()
                        .py_2p5()
                        .bg(rgb(VAULT_DEEP))
                        .border_1()
                        .border_dashed()
                        .border_color(rgba(HAIRLINE))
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
                                        .flex_shrink_0()
                                        .px_2()
                                        .py_1()
                                        .bg(rgb(DUSK_RAISED))
                                        .border_1()
                                        .border_color(rgba(HAIRLINE))
                                        .font_family(FONT_MONO)
                                        .text_size(px(11.0))
                                        .text_color(rgb(GILT))
                                        .child(drop_mark),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .font_family(FONT_SANS)
                                                .text_size(px(14.0))
                                                .text_color(rgb(BONE))
                                                .child(if app.actions.adding_mods {
                                                    "Adding files…"
                                                } else {
                                                    drop_title
                                                }),
                                        )
                                        .child(
                                            div()
                                                .font_family(FONT_SANS)
                                                .text_size(px(12.0))
                                                .text_color(rgb(ASH))
                                                .child(drop_hint),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px_2()
                                .py_0p5()
                                .border_1()
                                .border_color(rgba(HAIRLINE))
                                .font_family(FONT_MONO)
                                .text_size(px(10.0))
                                .text_color(rgb(ASH))
                                .child(if app.actions.adding_mods {
                                    "busy"
                                } else {
                                    "or click to browse"
                                }),
                        );
                    if add_state == ButtonVisual::Enabled {
                        banner
                            .hover(|s| s.border_color(rgb(GILT)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.prompt_add_mod_files(cx);
                            }))
                    } else {
                        banner.opacity(0.6).cursor_default()
                    }
                })
                // 2-column virtualized grid + 6px --dusk scrollbar
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .w_full()
                        .child(
                            div()
                                .size_full()
                                .pr(px(10.0))
                                .child(
                                    uniform_list(
                                        "mods-grid-2col",
                                        row_count,
                                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                            if this.mods_filter == ModsFilter::Shaders {
                                                range
                                                    .map(|row_idx| {
                                                        let left = this
                                                            .cached_filtered_shader_indices
                                                            .get(row_idx * 2)
                                                            .and_then(|&i| this.custom_shaders.get(i))
                                                            .cloned();
                                                        let right = this
                                                            .cached_filtered_shader_indices
                                                            .get(row_idx * 2 + 1)
                                                            .and_then(|&i| this.custom_shaders.get(i))
                                                            .cloned();
                                                        div()
                                                            .id(("sh-row", row_idx))
                                                            .w_full()
                                                            .min_w_0()
                                                            .h(px(MOD_ROW_STRIDE))
                                                            .pb(px(MOD_ROW_GAP))
                                                            .flex()
                                                            .gap_3()
                                                            .child(render_shader_slot(
                                                                this,
                                                                row_idx * 2,
                                                                left,
                                                                cx,
                                                            ))
                                                            .child(render_shader_slot(
                                                                this,
                                                                row_idx * 2 + 1,
                                                                right,
                                                                cx,
                                                            ))
                                                    })
                                                    .collect()
                                            } else {
                                                range
                                                    .map(|row_idx| {
                                                        let left = this
                                                            .cached_filtered_mod_indices
                                                            .get(row_idx * 2)
                                                            .and_then(|&i| this.mod_catalog.get(i));
                                                        let right = this
                                                            .cached_filtered_mod_indices
                                                            .get(row_idx * 2 + 1)
                                                            .and_then(|&i| this.mod_catalog.get(i));
                                                        div()
                                                            .id(("mod-grid-row", row_idx))
                                                            .w_full()
                                                            .min_w_0()
                                                            .h(px(MOD_ROW_STRIDE))
                                                            .pb(px(MOD_ROW_GAP))
                                                            .flex()
                                                            .gap_3()
                                                            .child(render_mod_slot(
                                                                this,
                                                                row_idx * 2,
                                                                left,
                                                                cx,
                                                            ))
                                                            .child(render_mod_slot(
                                                                this,
                                                                row_idx * 2 + 1,
                                                                right,
                                                                cx,
                                                            ))
                                                    })
                                                    .collect()
                                            }
                                        }),
                                    )
                                    .track_scroll(&app.mods_scroll_handle)
                                    .size_full(),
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
                ),
        )
}

fn render_mod_slot(
    app: &LauncherApp,
    slot_idx: usize,
    entry: Option<&ModCatalogEntry>,
    cx: &mut Context<LauncherApp>,
) -> impl IntoElement {
    let Some(m) = entry else {
        return div().flex_1().h_full().into_any_element();
    };
    let name = m
        .name
        .clone()
        .unwrap_or_else(|| clean_mod_display_name(m.filename.as_deref(), &m.id));
    let initial = name
        .chars()
        .next()
        .unwrap_or('M')
        .to_uppercase()
        .to_string();
    let is_custom = m.source == ModSource::Custom;
    let badge_text = if is_custom {
        "ADDED BY YOU"
    } else if m.can_disable {
        "OPTIONAL"
    } else {
        "REQUIRED"
    };
    let description = m
        .description
        .as_deref()
        .filter(|d| !d.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if is_custom {
                "Added by you. Stays when the pack updates.".to_string()
            } else {
                "Part of the Lampas pack.".to_string()
            }
        });
    let toggle_key = m.filename.clone().unwrap_or_else(|| m.id.clone());
    let next_enabled = !m.enabled;
    let fname_rm = m.filename.clone().unwrap_or_default();
    let cats = m
        .categories
        .as_ref()
        .map(|list| {
            list.iter()
                .take(3)
                .map(|c| format!("#{c}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let size_text = m.size.map(format_size).unwrap_or_else(|| "N/A".into());
    let source_url = m.source_url.clone();
    let icon_img = app.mod_icons.get(&m.id).cloned();
    let global_busy = app
        .actions
        .is_global_mutation_busy(app.game_running, app.is_operation_busy);
    let toggle_pending = app.actions.pending_mod_toggles.contains(&toggle_key);
    let remove_pending = app.actions.pending_mod_removals.contains(&fname_rm);

    div()
        .id(("mod-card", slot_idx))
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .p(px(14.0))
        .bg(rgba(0x14102699))
        .border_1()
        .border_color(rgba(HAIRLINE))
        .hover(|s| s.border_color(rgba(0xe2b45c59)))
        .when(!m.enabled, |s| s.opacity(0.55))
        .flex()
        .flex_col()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .child(match icon_img {
                    Some(image) => img(image).size(px(36.0)).flex_shrink_0().into_any_element(),
                    None => div()
                        .size(px(36.0))
                        .flex_shrink_0()
                        .bg(rgb(VAULT_DEEP))
                        .border_1()
                        .border_color(rgba(HAIRLINE))
                        .flex()
                        .items_center()
                        .justify_center()
                        .font_family(FONT_DISPLAY)
                        .text_size(px(16.0))
                        .text_color(rgb(GILT))
                        .child(initial)
                        .into_any_element(),
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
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
                                        .font_family(FONT_SANS)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_size(px(15.0))
                                        .line_height(px(20.0))
                                        .text_color(rgb(BONE))
                                        .truncate()
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .border_1()
                                                .border_color(rgba(HAIRLINE))
                                                .font_family(FONT_SANS)
                                                .text_size(px(11.0))
                                                .line_height(px(15.0))
                                                .text_color(if is_custom {
                                                    rgb(GILT)
                                                } else {
                                                    rgb(ASH)
                                                })
                                                .child(badge_text),
                                        )
                                        .when(m.can_disable, |row| {
                                            let sw_locked = global_busy || toggle_pending;
                                            let sw = div()
                                                .id(("mod-sw", slot_idx))
                                                .w(px(28.0))
                                                .h(px(16.0))
                                                .bg(if m.enabled {
                                                    rgb(MIASMA)
                                                } else {
                                                    rgb(VAULT_DEEP)
                                                })
                                                .border_1()
                                                .border_color(rgba(HAIRLINE))
                                                .p(px(2.0))
                                                .flex()
                                                .items_center()
                                                .justify_end()
                                                .when(!m.enabled, |s| s.justify_start())
                                                .child(div().size(px(10.0)).bg(rgb(BONE)));
                                            let sw = if sw_locked {
                                                sw.opacity(0.55).cursor_default()
                                            } else {
                                                sw.cursor_pointer().on_click(cx.listener(
                                                    move |this, _, _, cx| {
                                                        this.toggle_mod(
                                                            toggle_key.clone(),
                                                            next_enabled,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                            };
                                            row.child(sw)
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .mt_1()
                                .h(px(36.0))
                                .font_family(FONT_SANS)
                                .text_size(px(13.0))
                                .line_height(px(18.0))
                                .text_color(rgb(ASH))
                                .line_clamp(2)
                                .child(description),
                        ),
                ),
        )
        .child(
            div()
                .pt(px(8.0))
                .border_t_1()
                .border_color(rgba(HAIRLINE))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .font_family(FONT_MONO)
                        .text_size(px(10.0))
                        .text_color(rgb(ASH))
                        .truncate()
                        .child(cats),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(rgb(ASH))
                                .child(size_text),
                        )
                        .when(is_custom, |row| {
                            let rm_locked = global_busy || remove_pending;
                            let rm = div()
                                .id(("mod-rm", slot_idx))
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(rgb(MIASMA));
                            let rm = if rm_locked {
                                rm.opacity(0.55).cursor_default().child(if remove_pending {
                                    "Removing…"
                                } else {
                                    "Remove"
                                })
                            } else {
                                rm.hover(|s| s.text_color(rgb(BONE)))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_custom_mod(fname_rm.clone(), cx);
                                    }))
                                    .child("Remove")
                            };
                            row.child(rm)
                        })
                        .when_some(source_url, |row, url| {
                            let url_pending = app.actions.is_open_pending(&open_url_key(&url));
                            let btn = div()
                                .id(("mod-view", slot_idx))
                                .px(px(7.0))
                                .py(px(1.0))
                                .border_1()
                                .border_color(rgba(HAIRLINE))
                                .font_family(FONT_SANS)
                                .text_size(px(12.0))
                                .text_color(rgb(ASH));
                            let btn = if url_pending {
                                btn.opacity(0.55).cursor_default().child("Opening…")
                            } else {
                                btn.hover(|s| {
                                    s.border_color(rgba(0xe2b45c99))
                                        .text_color(rgb(GILT_BRIGHT))
                                })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_external_url(url.clone(), cx);
                                }))
                                .child("View ↗")
                            };
                            row.child(btn)
                        }),
                ),
        )
        .into_any_element()
}

fn render_shader_slot(
    app: &LauncherApp,
    slot_idx: usize,
    entry: Option<lampas_launcher_core::types::CustomShaderPack>,
    cx: &mut Context<LauncherApp>,
) -> impl IntoElement {
    let Some(sh) = entry else {
        return div().flex_1().h_full().into_any_element();
    };
    let display = clean_mod_display_name(Some(&sh.filename), "Shader");
    let initial = display
        .chars()
        .next()
        .unwrap_or('S')
        .to_uppercase()
        .to_string();
    let fname = sh.filename.clone();
    let global_busy = app
        .actions
        .is_global_mutation_busy(app.game_running, app.is_operation_busy);
    let remove_pending = app.actions.pending_shader_removals.contains(&fname);

    div()
        .id(("sh-card", slot_idx))
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .p(px(14.0))
        .bg(rgba(0x14102699))
        .border_1()
        .border_color(rgba(HAIRLINE))
        .hover(|s| s.border_color(rgba(0xe2b45c59)))
        .flex()
        .flex_col()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .size(px(36.0))
                        .flex_shrink_0()
                        .bg(rgb(VAULT_DEEP))
                        .border_1()
                        .border_color(rgba(HAIRLINE))
                        .flex()
                        .items_center()
                        .justify_center()
                        .font_family(FONT_DISPLAY)
                        .text_size(px(16.0))
                        .text_color(rgb(GILT))
                        .child(initial),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(15.0))
                                .line_height(px(20.0))
                                .text_color(rgb(BONE))
                                .truncate()
                                .child(display),
                        )
                        .child(
                            div()
                                .mt_1()
                                .h(px(36.0))
                                .font_family(FONT_SANS)
                                .text_size(px(13.0))
                                .line_height(px(18.0))
                                .text_color(rgb(ASH))
                                .line_clamp(2)
                                .child("Pick it in-game under Options → Video Settings → Shader Packs."),
                        ),
                ),
        )
        .child(
            div()
                .pt(px(8.0))
                .border_t_1()
                .border_color(rgba(HAIRLINE))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(px(10.0))
                        .text_color(rgb(ASH))
                        .child("#shader"),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(rgb(ASH))
                                .child(format_size(sh.size)),
                        )
                        .child({
                            let rm_locked = global_busy || remove_pending;
                            let rm = div()
                                .id(("sh-rm", slot_idx))
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(rgb(MIASMA));
                            if rm_locked {
                                rm.opacity(0.55).cursor_default().child(if remove_pending {
                                    "Removing…"
                                } else {
                                    "Remove"
                                })
                            } else {
                                rm.hover(|s| s.text_color(rgb(BONE)))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_custom_shader(fname.clone(), cx);
                                    }))
                                    .child("Remove")
                            }
                        }),
                ),
        )
        .into_any_element()
}

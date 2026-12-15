use gpui::{Context, ExternalPaths, FontWeight, div, prelude::*, px, rgb, rgba};
use lampas_launcher_core::types::{
    KnownLocationId, ResourcePackCompatibility, ResourcePackEntry, ResourcePackSource,
};

use crate::app_state::LauncherApp;
use crate::assets::{ICON_FOLDER, ICON_PLUS, icon_svg};
use crate::theme::{
    ASH, BONE, DUSK_RAISED, FONT_DISPLAY, FONT_MONO, FONT_SANS, GILT, HAIRLINE, MIASMA, VAULT,
    VAULT_DEEP,
};
use crate::utils::{clean_mod_display_name, format_size};

pub fn render_resource_packs_view(
    app: &LauncherApp,
    cx: &mut Context<LauncherApp>,
) -> impl IntoElement {
    let listing = &app.resource_packs;
    let custom_packs: Vec<_> = listing
        .packs
        .iter()
        .filter(|p| p.source == ResourcePackSource::Custom)
        .collect();
    let server_packs: Vec<_> = listing
        .packs
        .iter()
        .filter(|p| p.source == ResourcePackSource::Pack)
        .collect();
    let can_toggle = listing.options_readable && listing.game_options_exist;

    let action_btn = |id: &'static str, icon: &'static [u8], label: &'static str| {
        div()
            .id(id)
            .px_3()
            .py_1p5()
            .border_1()
            .border_color(rgba(HAIRLINE))
            .bg(rgb(DUSK_RAISED))
            .hover(|s| s.border_color(rgb(GILT)))
            .flex()
            .items_center()
            .gap_1p5()
            .font_family(FONT_SANS)
            .text_size(px(12.0))
            .text_color(rgb(BONE))
            .cursor_pointer()
            .child(icon_svg(icon, 14.0, BONE))
            .child(label)
    };

    div()
        .id("rp-drop-zone")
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
                this.add_resource_pack_paths(strs, cx);
            }
        }))
        // .page-header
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
                .gap_4()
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
                                .text_size(px(26.0))
                                .text_color(rgb(BONE))
                                .child("Resource packs"),
                        )
                        .child(
                            div()
                                .font_family(FONT_SANS)
                                .text_size(px(13.0))
                                .text_color(rgb(ASH))
                                .child("Turn on extra resource packs, or drop your own .zip packs here. Server packs stay on."),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            action_btn("btn-add-rp", ICON_PLUS, "Add resource packs").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.prompt_add_resource_packs(cx);
                                }),
                            ),
                        )
                        .child(
                            action_btn(
                                "btn-open-rp-dir",
                                ICON_FOLDER,
                                "Open resource packs folder",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_known_location(KnownLocationId::ResourcePacksDir, cx);
                            })),
                        ),
                ),
        )
        // .mods-panel
        .child(
            div()
                .id("rp-panel-scroll")
                .flex_1()
                .min_w_0()
                .min_h_0()
                .w_full()
                .bg(rgb(DUSK_RAISED))
                .border_1()
                .border_color(rgba(HAIRLINE))
                .p_4()
                .overflow_y_scroll()
                .track_scroll(&app.rp_scroll_handle)
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_4()
                // Drop zone
                .child(
                    div()
                        .id("rp-drop-banner")
                        .px_4()
                        .py_2p5()
                        .bg(rgb(VAULT_DEEP))
                        .border_1()
                        .border_dashed()
                        .border_color(rgba(HAIRLINE))
                        .hover(|s| s.border_color(rgb(GILT)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prompt_add_resource_packs(cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .px_2()
                                        .py_1()
                                        .bg(rgb(DUSK_RAISED))
                                        .border_1()
                                        .border_color(rgba(HAIRLINE))
                                        .font_family(FONT_MONO)
                                        .text_size(px(11.0))
                                        .text_color(rgb(GILT))
                                        .child(".zip"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .font_family(FONT_SANS)
                                                .text_size(px(13.0))
                                                .text_color(rgb(BONE))
                                                .child("Drop resource packs (.zip) here"),
                                        )
                                        .child(
                                            div()
                                                .font_family(FONT_SANS)
                                                .text_size(px(11.0))
                                                .text_color(rgb(ASH))
                                                .child("Turned on when added. Change their order in Minecraft under Options → Resource Packs."),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .px_2()
                                .py_0p5()
                                .border_1()
                                .border_color(rgba(HAIRLINE))
                                .font_family(FONT_MONO)
                                .text_size(px(10.0))
                                .text_color(rgb(ASH))
                                .child("or click to browse"),
                        ),
                )
                .when(!can_toggle, |el| {
                    el.child(
                        div()
                            .font_family(FONT_SANS)
                            .text_size(px(12.0))
                            .text_color(rgb(MIASMA))
                            .child(listing.message.clone().unwrap_or_else(|| {
                                "Start Minecraft once so options.txt exists before toggling resource packs.".into()
                            })),
                    )
                })
                // YOUR PACKS
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(rgb(ASH))
                                .child("YOUR PACKS"),
                        )
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(rgb(MIASMA))
                                .child(custom_packs.len().to_string()),
                        ),
                )
                .child(if custom_packs.is_empty() {
                    div()
                        .font_family(FONT_SANS)
                        .text_size(px(13.0))
                        .text_color(rgb(ASH))
                        .child("No custom resource packs added yet.")
                        .into_any_element()
                } else {
                    render_two_col_packs(&custom_packs, 0, can_toggle, cx).into_any_element()
                })
                // SERVER PACKS
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(rgb(ASH))
                                .child("SERVER PACKS"),
                        )
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(11.0))
                                .text_color(rgb(MIASMA))
                                .child(server_packs.len().to_string()),
                        ),
                )
                .child(if server_packs.is_empty() {
                    div()
                        .font_family(FONT_SANS)
                        .text_size(px(13.0))
                        .text_color(rgb(ASH))
                        .child("No server resource packs in this pack.")
                        .into_any_element()
                } else {
                    render_two_col_packs(&server_packs, 1000, can_toggle, cx).into_any_element()
                })),
        )
}

fn render_two_col_packs(
    packs: &[&ResourcePackEntry],
    id_base: usize,
    can_toggle: bool,
    cx: &mut Context<LauncherApp>,
) -> impl IntoElement {
    let rows = packs.chunks(2).enumerate().map(|(r, chunk)| {
        let left = chunk.first().copied();
        let right = chunk.get(1).copied();
        div()
            .flex()
            .gap_3()
            .child(render_pack_card(id_base + r * 2, left, can_toggle, cx))
            .child(render_pack_card(id_base + r * 2 + 1, right, can_toggle, cx))
    });
    div().flex().flex_col().gap_3().children(rows)
}

fn render_pack_card(
    slot_idx: usize,
    entry: Option<&ResourcePackEntry>,
    can_toggle: bool,
    cx: &mut Context<LauncherApp>,
) -> impl IntoElement {
    let Some(pack) = entry else {
        return div().flex_1().into_any_element();
    };
    let name = clean_mod_display_name(Some(&pack.filename), "Resource Pack");
    let initial = name
        .chars()
        .next()
        .unwrap_or('R')
        .to_uppercase()
        .to_string();
    let size_text = pack.size.map(format_size).unwrap_or_default();

    if pack.source == ResourcePackSource::Pack {
        let desc = if pack.installed {
            "The server needs this pack, so the launcher keeps it on."
        } else {
            "The server needs this pack. It downloads when you press Play."
        };
        return div()
            .id(("rp-srv", slot_idx))
            .flex_1()
            .min_w_0()
            .h(px(128.0))
            .overflow_hidden()
            .bg(rgba(0x14102699))
            .border_1()
            .border_color(rgba(HAIRLINE))
            .p(px(14.0))
            .flex()
            .flex_col()
            .justify_between()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .min_w_0()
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
                            .gap_1()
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
                                            .font_weight(FontWeight::BOLD)
                                            .text_size(px(14.0))
                                            .line_height(px(20.0))
                                            .text_color(rgb(BONE))
                                            .truncate()
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .px_1p5()
                                            .py_0p5()
                                            .border_1()
                                            .border_color(rgba(HAIRLINE))
                                            .font_family(FONT_MONO)
                                            .text_size(px(9.0))
                                            .text_color(rgb(ASH))
                                            .child("REQUIRED"),
                                    ),
                            )
                            .child(
                                div()
                                    .h(px(36.0))
                                    .overflow_hidden()
                                    .font_family(FONT_SANS)
                                    .text_size(px(12.0))
                                    .line_height(px(18.0))
                                    .text_color(rgb(ASH))
                                    .line_clamp(2)
                                    .child(desc),
                            ),
                    ),
            )
            .child(
                div()
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(rgba(HAIRLINE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .font_family(FONT_MONO)
                    .text_size(px(10.0))
                    .text_color(rgb(ASH))
                    .child("#server")
                    .child(size_text),
            )
            .into_any_element();
    }

    let version_note = match pack.compatibility {
        Some(ResourcePackCompatibility::Old) => {
            " Made for an older Minecraft version, so parts may look wrong."
        }
        Some(ResourcePackCompatibility::New) => {
            " Made for a newer Minecraft version, so parts may look wrong."
        }
        _ => "",
    };
    let desc = if !pack.installed {
        "The file is missing from the resource packs folder. Remove it and add it again."
            .to_string()
    } else if pack.enabled {
        format!("On. Stays when the pack updates.{version_note}")
    } else {
        format!("Off. Turn it on to use it in-game.{version_note}")
    };

    let fname_toggle = pack.filename.clone();
    let fname_remove = pack.filename.clone();
    let next_enabled = !pack.enabled;
    let switch_active = can_toggle && pack.installed;

    div()
        .id(("rp-cus", slot_idx))
        .flex_1()
        .min_w_0()
        .h(px(128.0))
        .overflow_hidden()
        .bg(rgba(0x14102699))
        .border_1()
        .border_color(rgba(HAIRLINE))
        .p(px(14.0))
        .flex()
        .flex_col()
        .justify_between()
        .gap_1p5()
        .child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .min_w_0()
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
                        .gap_1()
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
                                        .font_weight(FontWeight::BOLD)
                                        .text_size(px(14.0))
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
                                                .font_family(FONT_MONO)
                                                .text_size(px(9.0))
                                                .text_color(rgb(GILT))
                                                .child("ADDED BY YOU"),
                                        )
                                        .child(
                                            div()
                                                .id(("rp-sw", slot_idx))
                                                .w(px(28.0))
                                                .h(px(16.0))
                                                .bg(if pack.enabled {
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
                                                .when(!pack.enabled, |s| s.justify_start())
                                                .when(switch_active, |s| {
                                                    s.cursor_pointer().on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.toggle_resource_pack(
                                                                fname_toggle.clone(),
                                                                next_enabled,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                })
                                                .child(div().size(px(10.0)).bg(rgb(BONE))),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .h(px(36.0))
                                .overflow_hidden()
                                .font_family(FONT_SANS)
                                .text_size(px(12.0))
                                .line_height(px(18.0))
                                .text_color(rgb(ASH))
                                .line_clamp(2)
                                .child(desc),
                        ),
                ),
        )
        .child(
            div()
                .pt(px(8.0))
                .border_t_1()
                .border_color(rgba(HAIRLINE))
                .flex()
                .items_center()
                .justify_between()
                .font_family(FONT_MONO)
                .text_size(px(10.0))
                .text_color(rgb(ASH))
                .child("#custom")
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(size_text)
                        .child(
                            div()
                                .id(("rp-rm", slot_idx))
                                .text_color(rgb(MIASMA))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_resource_pack(fname_remove.clone(), cx);
                                }))
                                .child("Remove"),
                        ),
                ),
        )
        .into_any_element()
}

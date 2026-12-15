use std::time::Duration;

use gpui::{
    Animation, AnimationExt, Div, ElementId, FontWeight, Stateful, div, ease_in_out, prelude::*,
    px, rgb, rgba,
};

use crate::assets::icon_svg;

pub const VAULT: u32 = 0x141026;
pub const VAULT_DEEP: u32 = 0x0d0a18;
pub const DUSK: u32 = 0x3b2a4f;
pub const DUSK_RAISED: u32 = 0x2a1f3b;
pub const MIASMA: u32 = 0x9daf95;
pub const MIASMA_DEEP: u32 = 0x5e6f5a;
pub const GILT: u32 = 0xe2b45c;
pub const GILT_BRIGHT: u32 = 0xf0cb7e;
pub const BONE: u32 = 0xece6da;
pub const ASH: u32 = 0xa49db0;
pub const EMBER: u32 = 0xe0685c;
pub const HAIRLINE: u32 = 0xece6da24; // rgba(236, 230, 218, 0.14)

pub const FONT_DISPLAY: &str = "IM FELL English";
pub const FONT_SANS: &str = "Alegreya Sans";
pub const FONT_MONO: &str = "Geist Mono";
pub const FONT_CONSOLE: &str = "IosevkaTerm NF";

pub fn card() -> Div {
    div()
        .bg(rgb(DUSK_RAISED))
        .border_1()
        .border_color(rgba(HAIRLINE))
}

pub fn btn_primary(id: impl Into<ElementId>, label: impl Into<String>) -> Stateful<Div> {
    div()
        .id(id.into())
        .h(px(36.0))
        .px(px(18.0))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .flex_shrink_0()
        .cursor_pointer()
        .bg(rgb(GILT))
        .hover(|s| s.bg(rgb(GILT_BRIGHT)))
        .active(|s| s.opacity(0.9))
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(15.0))
        .text_color(rgb(VAULT))
        .child(label.into())
}

pub fn btn_secondary(id: impl Into<ElementId>, label: impl Into<String>) -> Stateful<Div> {
    div()
        .id(id.into())
        .h(px(36.0))
        .px(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .flex_shrink_0()
        .cursor_pointer()
        .border_1()
        .border_color(rgba(HAIRLINE))
        .bg(rgba(0x00000000))
        .hover(|s| {
            s.border_color(rgba(0xe2b45c99))
                .text_color(rgb(GILT_BRIGHT))
        })
        .active(|s| s.bg(rgb(VAULT)))
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(14.0))
        .text_color(rgb(BONE))
        .child(label.into())
}

pub fn btn_danger_sm(id: impl Into<ElementId>, label: impl Into<String>) -> Stateful<Div> {
    div()
        .id(id.into())
        .h(px(36.0))
        .px(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .flex_shrink_0()
        .cursor_pointer()
        .border_1()
        .border_color(rgb(MIASMA_DEEP))
        .bg(rgba(0x14102659))
        .text_color(rgb(MIASMA))
        .hover(|s| {
            s.border_color(rgb(MIASMA))
                .bg(rgb(MIASMA))
                .text_color(rgb(VAULT_DEEP))
        })
        .active(|s| s.opacity(0.9))
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(14.0))
        .child(label.into())
}

pub fn btn_primary_icon(
    id: impl Into<ElementId>,
    icon_bytes: &'static [u8],
    label: impl Into<String>,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .h(px(36.0))
        .px(px(18.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .whitespace_nowrap()
        .flex_shrink_0()
        .cursor_pointer()
        .bg(rgb(GILT))
        .hover(|s| s.bg(rgb(GILT_BRIGHT)))
        .active(|s| s.opacity(0.9))
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(15.0))
        .text_color(rgb(VAULT))
        .child(icon_svg(icon_bytes, 14.0, VAULT))
        .child(label.into())
}

pub fn btn_secondary_icon(
    id: impl Into<ElementId>,
    icon_bytes: &'static [u8],
    label: impl Into<String>,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .h(px(36.0))
        .px(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .whitespace_nowrap()
        .flex_shrink_0()
        .cursor_pointer()
        .border_1()
        .border_color(rgba(HAIRLINE))
        .bg(rgba(0x00000000))
        .hover(|s| {
            s.border_color(rgba(0xe2b45c99))
                .text_color(rgb(GILT_BRIGHT))
        })
        .active(|s| s.bg(rgb(VAULT)))
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(14.0))
        .text_color(rgb(BONE))
        .child(icon_svg(icon_bytes, 14.0, BONE))
        .child(label.into())
}

pub fn maraha_progress_bar(
    id: impl Into<ElementId>,
    height_px: f32,
    percent: f32,
    indeterminate: bool,
    reduced_motion: bool,
    bordered: bool,
) -> Div {
    let fill_id = id.into();
    let track = div()
        .relative()
        .w_full()
        .h(px(height_px))
        .bg(rgb(VAULT_DEEP))
        .overflow_hidden()
        .when(bordered, |d| d.border_1().border_color(rgba(HAIRLINE)));

    if indeterminate {
        if reduced_motion {
            track.child(
                div()
                    .id(fill_id)
                    .w_full()
                    .h_full()
                    .bg(rgb(GILT))
                    .with_animation(
                        "maraha-indeterminate-reduced",
                        Animation::new(Duration::from_millis(1800)).repeat(),
                        |bar, delta| {
                            let wave = 0.5 - 0.5 * (delta * std::f32::consts::TAU).cos();
                            bar.opacity(0.24 + 0.32 * wave)
                        },
                    ),
            )
        } else {
            track.child(
                div()
                    .id(fill_id)
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .h_full()
                    .w(gpui::relative(0.30))
                    .bg(rgb(GILT))
                    .with_animation(
                        "maraha-indeterminate-sweep",
                        Animation::new(Duration::from_millis(1350))
                            .repeat()
                            .with_easing(ease_in_out),
                        |bar, delta| bar.left(gpui::relative(-0.30 + 1.30 * delta)),
                    ),
            )
        }
    } else {
        let clamped = (percent.clamp(0.0, 100.0)) / 100.0;
        track.child(
            div()
                .id(fill_id)
                .w(gpui::relative(clamped))
                .h_full()
                .bg(rgb(GILT)),
        )
    }
}

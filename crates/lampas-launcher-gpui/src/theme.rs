use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Div, ElementId, FontWeight, SharedString, Stateful, div,
    ease_in_out, prelude::*, px, rgb, rgba,
};

use crate::assets::icon_svg;
use crate::utils::prefers_reduced_motion;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVisual {
    Enabled,
    Busy,
    Disabled,
}

pub fn busy_dot(
    id: impl Into<ElementId>,
    size_px: f32,
    color: u32,
    reduced_motion: bool,
) -> AnyElement {
    let dot = div()
        .id(id.into())
        .size(px(size_px))
        .flex_shrink_0()
        .rounded_full()
        .border_1()
        .border_color(rgb(color));
    if reduced_motion {
        dot.into_any_element()
    } else {
        dot.with_animation(
            "maraha-busy-dot",
            Animation::new(Duration::from_millis(900)).repeat(),
            |el, delta| {
                let wave = 0.5 - 0.5 * (delta * std::f32::consts::TAU).cos();
                el.opacity(0.35 + 0.65 * wave)
            },
        )
        .into_any_element()
    }
}

pub fn btn_primary_state(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    state: ButtonVisual,
) -> Stateful<Div> {
    let id = id.into();
    let dot_id = SharedString::from(format!("{id:?}-busy-dot"));
    let base = div()
        .id(id)
        .h(px(36.0))
        .px(px(18.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .whitespace_nowrap()
        .flex_shrink_0()
        .bg(rgb(GILT))
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(15.0))
        .text_color(rgb(VAULT));
    match state {
        ButtonVisual::Enabled => base
            .cursor_pointer()
            .hover(|s| s.bg(rgb(GILT_BRIGHT)))
            .active(|s| s.opacity(0.9))
            .child(label.into()),
        ButtonVisual::Busy => base
            .cursor_default()
            .opacity(0.72)
            .child(busy_dot(dot_id, 8.0, VAULT, prefers_reduced_motion()))
            .child(label.into()),
        ButtonVisual::Disabled => base.cursor_default().opacity(0.45).child(label.into()),
    }
}

pub fn btn_secondary_state(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    state: ButtonVisual,
) -> Stateful<Div> {
    let id = id.into();
    let dot_id = SharedString::from(format!("{id:?}-busy-dot"));
    let base = div()
        .id(id)
        .h(px(36.0))
        .px(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .whitespace_nowrap()
        .flex_shrink_0()
        .border_1()
        .border_color(rgba(HAIRLINE))
        .bg(rgba(0x00000000))
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(14.0))
        .text_color(rgb(BONE));
    match state {
        ButtonVisual::Enabled => base
            .cursor_pointer()
            .hover(|s| {
                s.border_color(rgba(0xe2b45c99))
                    .text_color(rgb(GILT_BRIGHT))
            })
            .active(|s| s.bg(rgb(VAULT)))
            .child(label.into()),
        ButtonVisual::Busy => base
            .cursor_default()
            .opacity(0.72)
            .child(busy_dot(dot_id, 8.0, BONE, prefers_reduced_motion()))
            .child(label.into()),
        ButtonVisual::Disabled => base.cursor_default().opacity(0.45).child(label.into()),
    }
}

pub fn btn_danger_sm_state(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    state: ButtonVisual,
) -> Stateful<Div> {
    let id = id.into();
    let dot_id = SharedString::from(format!("{id:?}-busy-dot"));
    let base = div()
        .id(id)
        .h(px(36.0))
        .px(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .whitespace_nowrap()
        .flex_shrink_0()
        .border_1()
        .border_color(rgb(MIASMA_DEEP))
        .bg(rgba(0x14102659))
        .text_color(rgb(MIASMA))
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(14.0));
    match state {
        ButtonVisual::Enabled => base
            .cursor_pointer()
            .hover(|s| {
                s.border_color(rgb(MIASMA))
                    .bg(rgb(MIASMA))
                    .text_color(rgb(VAULT_DEEP))
            })
            .active(|s| s.opacity(0.9))
            .child(label.into()),
        ButtonVisual::Busy => base
            .cursor_default()
            .opacity(0.72)
            .child(busy_dot(dot_id, 8.0, MIASMA, prefers_reduced_motion()))
            .child(label.into()),
        ButtonVisual::Disabled => base.cursor_default().opacity(0.45).child(label.into()),
    }
}

pub fn btn_primary_icon_state(
    id: impl Into<ElementId>,
    icon_bytes: &'static [u8],
    label: impl Into<String>,
    state: ButtonVisual,
) -> Stateful<Div> {
    let id = id.into();
    let dot_id = SharedString::from(format!("{id:?}-busy-dot"));
    let base = div()
        .id(id)
        .h(px(36.0))
        .px(px(18.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .whitespace_nowrap()
        .flex_shrink_0()
        .bg(rgb(GILT))
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(15.0))
        .text_color(rgb(VAULT));
    match state {
        ButtonVisual::Enabled => base
            .cursor_pointer()
            .hover(|s| s.bg(rgb(GILT_BRIGHT)))
            .active(|s| s.opacity(0.9))
            .child(icon_svg(icon_bytes, 14.0, VAULT))
            .child(label.into()),
        ButtonVisual::Busy => base
            .cursor_default()
            .opacity(0.72)
            .child(busy_dot(dot_id, 8.0, VAULT, prefers_reduced_motion()))
            .child(label.into()),
        ButtonVisual::Disabled => base
            .cursor_default()
            .opacity(0.45)
            .child(icon_svg(icon_bytes, 14.0, VAULT))
            .child(label.into()),
    }
}

pub fn btn_secondary_icon_state(
    id: impl Into<ElementId>,
    icon_bytes: &'static [u8],
    label: impl Into<String>,
    state: ButtonVisual,
) -> Stateful<Div> {
    let id = id.into();
    let dot_id = SharedString::from(format!("{id:?}-busy-dot"));
    let base = div()
        .id(id)
        .h(px(36.0))
        .px(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .whitespace_nowrap()
        .flex_shrink_0()
        .border_1()
        .border_color(rgba(HAIRLINE))
        .bg(rgba(0x00000000))
        .font_family(FONT_SANS)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(14.0))
        .text_color(rgb(BONE));
    match state {
        ButtonVisual::Enabled => base
            .cursor_pointer()
            .hover(|s| {
                s.border_color(rgba(0xe2b45c99))
                    .text_color(rgb(GILT_BRIGHT))
            })
            .active(|s| s.bg(rgb(VAULT)))
            .child(icon_svg(icon_bytes, 14.0, BONE))
            .child(label.into()),
        ButtonVisual::Busy => base
            .cursor_default()
            .opacity(0.72)
            .child(busy_dot(dot_id, 8.0, BONE, prefers_reduced_motion()))
            .child(label.into()),
        ButtonVisual::Disabled => base
            .cursor_default()
            .opacity(0.45)
            .child(icon_svg(icon_bytes, 14.0, BONE))
            .child(label.into()),
    }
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

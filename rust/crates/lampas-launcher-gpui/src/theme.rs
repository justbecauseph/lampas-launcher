use gpui::{Div, Rgba, div, prelude::*, px, rgb, rgba};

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
pub const HAIRLINE_STRONG: u32 = 0xece6da40;

pub const FONT_DISPLAY: &str = "IM FELL English";
pub const FONT_SANS: &str = "Alegreya Sans";
pub const FONT_MONO: &str = "Geist Mono";
pub const FONT_CONSOLE: &str = "IosevkaTerm NF";

pub fn c(hex: u32) -> Rgba {
    rgb(hex)
}

pub fn ca(hex_rgba: u32) -> Rgba {
    rgba(hex_rgba)
}

pub fn card() -> Div {
    div().bg(rgb(DUSK_RAISED)).border_1().border_color(rgba(HAIRLINE))
}

pub fn deep_panel() -> Div {
    div().bg(rgb(VAULT_DEEP)).border_1().border_color(rgba(HAIRLINE))
}

pub fn pill(label: impl Into<String>, active: bool) -> Div {
    div()
        .px_3()
        .py_1()
        .border_1()
        .border_color(if active { rgb(GILT) } else { rgba(HAIRLINE) })
        .bg(if active { rgb(DUSK_RAISED) } else { rgb(VAULT_DEEP) })
        .text_color(if active { rgb(BONE) } else { rgb(ASH) })
        .font_family(FONT_MONO)
        .text_size(px(11.0))
        .cursor_pointer()
        .child(label.into())
}

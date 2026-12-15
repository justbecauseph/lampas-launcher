use gpui::{Context, div, prelude::*, px, rgb, rgba};

use crate::app_state::{LauncherApp, ToastKind};
use crate::theme::{BONE, DUSK_RAISED, FONT_SANS, HAIRLINE, MIASMA};

pub fn render_toasts(app: &LauncherApp, cx: &mut Context<LauncherApp>) -> impl IntoElement {
    div()
        .id("toast-container")
        .absolute()
        .bottom(px(20.0))
        .right(px(20.0))
        .flex()
        .flex_col()
        .gap_2()
        .children(app.toasts.iter().map(|toast| {
            let border = match toast.kind {
                ToastKind::Error | ToastKind::Info => MIASMA,
                ToastKind::Success => MIASMA,
            };
            let id_val = toast.id;
            div()
                .id(("toast", id_val as usize))
                .w(px(320.0))
                .px_3p5()
                .py_2p5()
                .bg(rgb(DUSK_RAISED))
                .border_1()
                .border_color(rgba(HAIRLINE))
                .border_l_2()
                .border_color(rgb(border))
                .font_family(FONT_SANS)
                .text_size(px(13.0))
                .text_color(rgb(BONE))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toasts.retain(|t| t.id != id_val);
                    cx.notify();
                }))
                .child(toast.message.clone())
        }))
}

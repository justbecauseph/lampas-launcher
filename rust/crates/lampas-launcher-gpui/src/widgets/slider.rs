use gpui::{
    App, Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Window, div, prelude::*, px, rgb, rgba,
};

use crate::theme::{ASH, FONT_MONO, GILT, HAIRLINE, VAULT_DEEP};

pub const RAM_MIN_GB: i32 = 2;
pub const RAM_MAX_GB: i32 = 16;

pub struct RamSlider {
    value_gb: i32,
    dragging: bool,
    track_bounds: Option<Bounds<Pixels>>,
    on_commit: Box<dyn Fn(i32, &mut Window, &mut App) + 'static>,
}

impl RamSlider {
    pub fn new(
        value_gb: i32,
        on_commit: impl Fn(i32, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            value_gb: value_gb.clamp(RAM_MIN_GB, RAM_MAX_GB),
            dragging: false,
            track_bounds: None,
            on_commit: Box::new(on_commit),
        }
    }

    pub fn set_value(&mut self, value_gb: i32, cx: &mut Context<Self>) {
        let clamped = value_gb.clamp(RAM_MIN_GB, RAM_MAX_GB);
        if self.value_gb != clamped {
            self.value_gb = clamped;
            cx.notify();
        }
    }

    fn value_for_position(&self, pos: Point<Pixels>) -> i32 {
        let Some(bounds) = self.track_bounds else {
            return self.value_gb;
        };
        let width = f32::from(bounds.size.width).max(1.0);
        let rel = (f32::from(pos.x - bounds.origin.x) / width).clamp(0.0, 1.0);
        let span = (RAM_MAX_GB - RAM_MIN_GB) as f32;
        (RAM_MIN_GB as f32 + rel * span).round() as i32
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dragging = true;
        self.value_gb = self.value_for_position(event.position);
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dragging {
            let next = self.value_for_position(event.position);
            if next != self.value_gb {
                self.value_gb = next;
                cx.notify();
            }
        }
    }

    fn on_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dragging {
            self.dragging = false;
            self.value_gb = self.value_for_position(event.position);
            (self.on_commit)(self.value_gb, window, cx);
            cx.notify();
        }
    }
}

impl Render for RamSlider {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pct = ((self.value_gb - RAM_MIN_GB) as f32) / ((RAM_MAX_GB - RAM_MIN_GB) as f32);
        let entity = cx.entity().clone();

        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .id("ram-slider-hit")
                    .relative()
                    .w_full()
                    .h(px(20.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .child(
                        gpui::canvas(
                            move |bounds, _, cx| {
                                entity.update(cx, |slider, _| {
                                    slider.track_bounds = Some(bounds);
                                });
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(6.0))
                            .bg(rgb(VAULT_DEEP))
                            .border_1()
                            .border_color(rgba(HAIRLINE))
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(pct))
                                    .bg(rgb(GILT)),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(gpui::relative(pct))
                            .ml(px(-8.0))
                            .size(px(16.0))
                            .bg(rgb(GILT))
                            .border_1()
                            .border_color(rgb(VAULT_DEEP)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .font_family(FONT_MONO)
                    .text_size(px(11.0))
                    .text_color(rgb(ASH))
                    .child("2 GB")
                    .child("4 GB")
                    .child("8 GB")
                    .child("12 GB")
                    .child("16 GB"),
            )
    }
}

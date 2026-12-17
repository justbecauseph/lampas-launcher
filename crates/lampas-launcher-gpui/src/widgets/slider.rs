use gpui::{
    App, Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    Window, div, prelude::*, px, rgb, rgba,
};

use crate::theme::{ASH, BONE, FONT_MONO, GILT, HAIRLINE, VAULT_DEEP};

pub const RAM_MIN_GB: i32 = 2;
pub const RAM_MAX_GB: i32 = 16;
pub const THUMB_SIZE_PX: f32 = 16.0;
pub const THUMB_HALF_PX: f32 = 8.0;

/// Linear `[0.0, 1.0]` position along the slider's thumb-center travel range.
pub fn ram_fraction(value_gb: i32) -> f32 {
    let clamped = value_gb.clamp(RAM_MIN_GB, RAM_MAX_GB);
    ((clamped - RAM_MIN_GB) as f32) / ((RAM_MAX_GB - RAM_MIN_GB) as f32)
}

/// Maps a local `x` coordinate within the outer slider track `[0, track_width]`
/// to an integer GB value using the thumb center's `[8px, track_width - 8px]` travel range.
pub fn value_for_track_x(local_x: f32, track_width: f32) -> i32 {
    let travel = (track_width - THUMB_SIZE_PX).max(1.0);
    let rel = ((local_x - THUMB_HALF_PX) / travel).clamp(0.0, 1.0);
    let span = (RAM_MAX_GB - RAM_MIN_GB) as f32;
    (RAM_MIN_GB as f32 + rel * span).round() as i32
}

type CommitCallback = Box<dyn Fn(i32, &mut Window, &mut App) + 'static>;

pub struct RamSlider {
    value_gb: i32,
    dragging: bool,
    disabled: bool,
    track_bounds: Option<Bounds<Pixels>>,
    on_commit: CommitCallback,
}

impl RamSlider {
    pub fn new(value_gb: i32, on_commit: impl Fn(i32, &mut Window, &mut App) + 'static) -> Self {
        Self {
            value_gb: value_gb.clamp(RAM_MIN_GB, RAM_MAX_GB),
            dragging: false,
            disabled: false,
            track_bounds: None,
            on_commit: Box::new(on_commit),
        }
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub fn set_disabled(&mut self, disabled: bool) {
        self.disabled = disabled;
        if disabled {
            self.dragging = false;
        }
    }

    pub fn value_gb(&self) -> i32 {
        self.value_gb
    }

    pub fn set_value(&mut self, value_gb: i32, cx: &mut Context<Self>) {
        let clamped = value_gb.clamp(RAM_MIN_GB, RAM_MAX_GB);
        if self.value_gb != clamped {
            self.value_gb = clamped;
            cx.notify();
        }
    }

    fn select_tick(&mut self, tick_gb: i32, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        let clamped = tick_gb.clamp(RAM_MIN_GB, RAM_MAX_GB);
        self.value_gb = clamped;
        (self.on_commit)(self.value_gb, window, cx);
        cx.notify();
    }

    fn value_for_position(&self, pos: Point<Pixels>) -> i32 {
        let Some(bounds) = self.track_bounds else {
            return self.value_gb;
        };
        value_for_track_x(
            f32::from(pos.x - bounds.origin.x),
            f32::from(bounds.size.width),
        )
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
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
        if self.disabled {
            self.dragging = false;
            return;
        }
        if self.dragging {
            let next = self.value_for_position(event.position);
            if next != self.value_gb {
                self.value_gb = next;
                cx.notify();
            }
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            self.dragging = false;
            return;
        }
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
        let pct = ram_fraction(self.value_gb);
        let entity = cx.entity().clone();

        let interior_ticks: [(i32, &'static str, &'static str); 3] = [
            (4, "ram-tick-4", "4 GB"),
            (8, "ram-tick-8", "8 GB"),
            (12, "ram-tick-12", "12 GB"),
        ];

        let disabled = self.disabled;
        let hit = div()
            .id("ram-slider-hit")
            .relative()
            .w_full()
            .h(px(20.0))
            .flex()
            .items_center();
        let hit = if disabled {
            hit.cursor_default()
        } else {
            hit.cursor_pointer()
                .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                .on_mouse_move(cx.listener(Self::on_mouse_move))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
        };

        let tick_2 = div()
            .id("ram-tick-2")
            .absolute()
            .left(px(-THUMB_HALF_PX))
            .child("2 GB");
        let tick_2 = if disabled {
            tick_2.cursor_default()
        } else {
            tick_2
                .cursor_pointer()
                .hover(|s| s.text_color(rgb(BONE)))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.select_tick(2, window, cx);
                }))
        };

        let tick_16 = div()
            .id("ram-tick-16")
            .absolute()
            .right(px(-THUMB_HALF_PX))
            .child("16 GB");
        let tick_16 = if disabled {
            tick_16.cursor_default()
        } else {
            tick_16
                .cursor_pointer()
                .hover(|s| s.text_color(rgb(BONE)))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.select_tick(16, window, cx);
                }))
        };

        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .when(disabled, |d| d.opacity(0.45))
            .child(
                hit.child(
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
                // Outer 6px track with 8px gilt left end-cap so fill under thumb is continuous
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .h(px(6.0))
                        .bg(rgb(VAULT_DEEP))
                        .border_1()
                        .border_color(rgba(HAIRLINE))
                        .child(div().w(px(THUMB_HALF_PX)).h_full().bg(rgb(GILT))),
                )
                // Inner [8px .. W - 8px] travel rail shared by fill, thumb, and tick labels
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .mx(px(THUMB_HALF_PX))
                        .h(px(20.0))
                        .flex()
                        .items_center()
                        .child(div().h(px(4.0)).w(gpui::relative(pct)).bg(rgb(GILT)))
                        .child(
                            div()
                                .absolute()
                                .left(gpui::relative(pct))
                                .ml(px(-THUMB_HALF_PX))
                                .size(px(THUMB_SIZE_PX))
                                .bg(rgb(GILT))
                                .border_1()
                                .border_color(rgb(VAULT_DEEP)),
                        ),
                ),
            )
            .child(
                div()
                    .relative()
                    .mx(px(THUMB_HALF_PX))
                    .h(px(16.0))
                    .font_family(FONT_MONO)
                    .text_size(px(11.0))
                    .text_color(rgb(ASH))
                    .child(tick_2)
                    .children(interior_ticks.into_iter().map(|(gb, id, label)| {
                        let t = div()
                            .id(id)
                            .absolute()
                            .left(gpui::relative(ram_fraction(gb)))
                            .w(px(48.0))
                            .ml(px(-24.0))
                            .flex()
                            .justify_center()
                            .child(label);
                        if disabled {
                            t.cursor_default()
                        } else {
                            t.cursor_pointer()
                                .hover(|s| s.text_color(rgb(BONE)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_tick(gb, window, cx);
                                }))
                        }
                    }))
                    .child(tick_16),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proportional_fractions_match_linear_ram_scale() {
        assert!((ram_fraction(2) - 0.0).abs() < 1e-6);
        assert!((ram_fraction(4) - (2.0 / 14.0)).abs() < 1e-6);
        assert!((ram_fraction(8) - (6.0 / 14.0)).abs() < 1e-6);
        assert!((ram_fraction(9) - 0.5).abs() < 1e-6);
        assert!((ram_fraction(12) - (10.0 / 14.0)).abs() < 1e-6);
        assert!((ram_fraction(16) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn track_x_round_trips_every_integer_gb() {
        let track_width = 600.0;
        let travel = track_width - THUMB_SIZE_PX;
        for gb in RAM_MIN_GB..=RAM_MAX_GB {
            let tick_x = THUMB_HALF_PX + ram_fraction(gb) * travel;
            assert_eq!(value_for_track_x(tick_x, track_width), gb);
        }
        // Center of the track (50%) is 9 GB, whereas the 8 GB tick is at 6/14 (~42.86%)
        assert_eq!(value_for_track_x(track_width * 0.5, track_width), 9);
    }
}

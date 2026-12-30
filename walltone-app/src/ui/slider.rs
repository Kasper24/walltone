//! egui's slider draws its handle in the colour of its rail, and cannot be told otherwise.

use super::style::{ease, mix, palette};
use egui::emath::{remap_clamp, smart_aim, Numeric};
use egui::{
    pos2, vec2, Color32, DragValue, EventFilter, Key, Rect, Response, Sense, Stroke, Ui, Widget,
    WidgetInfo,
};
use std::ops::RangeInclusive;

const RADIUS: f32 = 8.0;
const VALUE_WIDTH: f32 = 70.0;

/// Fills the width it is given, with a number at its end that can be typed as well.
pub struct Slider<'a> {
    get_set: Box<dyn FnMut(Option<f64>) -> f64 + 'a>,
    scale: Scale,
    decimals: Option<usize>,
    suffix: &'static str,
    show_value: bool,
    format: Option<fn(f64) -> String>,
    parse: Option<fn(&str) -> Option<f64>>,
}

/// Which place on the rail stands for which value.
#[derive(Clone)]
struct Scale {
    range: RangeInclusive<f64>,
    step: f64,
    logarithmic: bool,
}

impl<'a> Slider<'a> {
    pub fn new<N: Numeric>(value: &'a mut N, range: RangeInclusive<N>) -> Self {
        let get_set = move |new: Option<f64>| {
            if let Some(new) = new {
                *value = N::from_f64(new);
            }
            value.to_f64()
        };
        let range = range.start().to_f64()..=range.end().to_f64();
        let step = if N::INTEGRAL { 1.0 } else { 0.0 };
        Self {
            get_set: Box::new(get_set),
            scale: Scale { range, step, logarithmic: false },
            decimals: None,
            suffix: "",
            show_value: true,
            format: None,
            parse: None,
        }
    }

    pub fn step_by(mut self, step: f64) -> Self {
        self.scale.step = step;
        self
    }

    /// Only for values above zero.
    pub fn logarithmic(mut self) -> Self {
        self.scale.logarithmic = true;
        self
    }

    pub fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = Some(decimals);
        self
    }

    pub fn suffix(mut self, suffix: &'static str) -> Self {
        self.suffix = suffix;
        self
    }

    /// How to print the value, and how to understand what was typed.
    pub fn text(mut self, format: fn(f64) -> String, parse: fn(&str) -> Option<f64>) -> Self {
        (self.format, self.parse) = (Some(format), Some(parse));
        self
    }

    pub fn without_value(mut self) -> Self {
        self.show_value = false;
        self
    }
}

impl Scale {
    fn value(&self, place: f64) -> f64 {
        let (start, end) = (*self.range.start(), *self.range.end());
        let place = place.clamp(0.0, 1.0);
        if self.logarithmic {
            start * (end / start).powf(place)
        } else {
            start + (end - start) * place
        }
    }

    fn place(&self, value: f64) -> f64 {
        let (start, end) = (*self.range.start(), *self.range.end());
        let value = value.clamp(start, end);
        if self.logarithmic {
            (value / start).ln() / (end / start).ln()
        } else {
            (value - start) / (end - start)
        }
    }

    /// The roundest value close to a place, where a pixel is `pixel` wide.
    fn aim(&self, place: f64, pixel: f64) -> f64 {
        let value = if self.step > 0.0 {
            let start = *self.range.start();
            start + ((self.value(place) - start) / self.step).round() * self.step
        } else {
            smart_aim::best_in_range_f64(self.value(place - pixel), self.value(place + pixel))
        };
        value.clamp(*self.range.start(), *self.range.end())
    }

    fn nudge(&self, value: f64, steps: f64) -> f64 {
        let value = if self.step > 0.0 {
            value + steps * self.step
        } else {
            self.value(self.place(value) + steps / 100.0)
        };
        value.clamp(*self.range.start(), *self.range.end())
    }
}

impl Widget for Slider<'_> {
    fn ui(mut self, ui: &mut Ui) -> Response {
        let gap = 10.0;
        let width = if self.show_value {
            (ui.available_width() - VALUE_WIDTH - gap).clamp(60.0, 280.0)
        } else {
            ui.spacing().slider_width
        };
        let size = vec2(width, ui.spacing().interact_size.y);
        let (rect, mut response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let rail = Rect::from_center_size(rect.center(), vec2(width - 2.0 * RADIUS, 4.0));

        let before = (self.get_set)(None);
        let mut value = before;
        if let Some(pointer) = response.interact_pointer_pos() {
            let place = remap_clamp(f64::from(pointer.x), range(rail), 0.0..=1.0);
            value = self.scale.aim(place, 1.0 / f64::from(rail.width()));
        }
        if response.has_focus() {
            let filter = EventFilter { horizontal_arrows: true, ..EventFilter::default() };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, filter));
            let presses = ui.input(|input| {
                input.num_presses(Key::ArrowRight) as f64 - input.num_presses(Key::ArrowLeft) as f64
            });
            if presses != 0.0 {
                value = self.scale.nudge(value, presses);
            }
        }
        #[expect(clippy::float_cmp, reason = "either untouched or not")]
        if value != before {
            value = (self.get_set)(Some(value));
            response.mark_changed();
        }
        response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), value, ""));
        self.paint(ui, rail, &response, value);

        if self.show_value {
            ui.add_space(gap - ui.spacing().item_spacing.x);
            response |= self.number(ui);
        }
        response
    }
}

impl Slider<'_> {
    fn paint(&self, ui: &Ui, rail: Rect, response: &Response, value: f64) {
        let palette = palette(ui);
        let active = response.hovered() || response.dragged() || response.has_focus();
        let hover = ease(ui, response.id, active, 0.12);
        let x = egui::lerp(rail.x_range(), self.scale.place(value) as f32);
        let painter = ui.painter();
        painter.rect_filled(rail.expand2(vec2(2.0, 0.0)), 2, palette.control);
        let full = Rect::from_min_max(rail.min - vec2(2.0, 0.0), pos2(x, rail.bottom()));
        painter.rect_filled(
            full,
            2,
            mix(palette.accent.gamma_multiply(0.85), palette.accent, hover),
        );
        let handle = pos2(x, rail.center().y);
        painter.circle_filled(handle, RADIUS + 5.0, palette.accent.gamma_multiply(0.22 * hover));
        painter.circle_filled(handle + vec2(0.0, 1.0), RADIUS + 1.0, Color32::from_black_alpha(50));
        let edge = Stroke::new(1.0_f32, Color32::from_black_alpha(30));
        painter.circle(handle, RADIUS, Color32::from_gray(250), edge);
    }

    fn number(&mut self, ui: &mut Ui) -> Response {
        let decimals = self.decimals.unwrap_or(match self.scale.step {
            step if step >= 1.0 => 0,
            step if (step * 10.0).fract() < 1e-6 && step > 0.0 => 1,
            _ => 2,
        });
        let speed = if self.scale.step > 0.0 { self.scale.step * 0.5 } else { 0.01 };
        let mut number = DragValue::from_get_set(&mut self.get_set)
            .range(self.scale.range.clone())
            .speed(speed)
            .fixed_decimals(decimals)
            .suffix(self.suffix);
        if let Some(format) = self.format {
            number = number.custom_formatter(move |value, _| format(value)).speed(0.25);
        }
        if let Some(parse) = self.parse {
            number = number.custom_parser(parse);
        }
        ui.scope(|ui| {
            ui.spacing_mut().button_padding = vec2(4.0, 4.0);
            ui.spacing_mut().interact_size.y = 28.0;
            ui.add_sized(vec2(VALUE_WIDTH, 28.0), number)
        })
        .inner
    }
}

fn range(rail: Rect) -> RangeInclusive<f64> {
    f64::from(rail.left())..=f64::from(rail.right())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_and_values_belong_together() {
        for logarithmic in [false, true] {
            let scale = Scale { range: 0.25..=1440.0, step: 0.0, logarithmic };
            for value in [0.25, 1.0, 30.0, 1440.0] {
                assert!((scale.value(scale.place(value)) - value).abs() < 1e-9);
            }
            assert!((scale.value(-1.0) - 0.25).abs() < 1e-9);
            assert!((scale.place(5000.0) - 1.0).abs() < 1e-9);
        }
    }

    #[test]
    fn values_are_round() {
        let steps = Scale { range: 0.1..=5.0, step: 0.1, logarithmic: false };
        assert!((steps.aim(0.5, 0.01) - 2.6).abs() < 1e-9);
        assert!((steps.nudge(5.0, 3.0) - 5.0).abs() < 1e-9);
        let smooth = Scale { range: 0.25..=1440.0, step: 0.0, logarithmic: true };
        assert!((smooth.aim(smooth.place(30.3), 0.01) - 30.0).abs() < 1e-9);
    }
}

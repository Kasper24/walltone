//! The menu with everything that wallpapers can be narrowed down by.

use super::style::{self, palette, Label};
use egui::{vec2, Color32, Frame, Margin, Response, Sense, Ui, WidgetInfo, WidgetType};

const WIDTH: f32 = 580.0;
/// How many of a long list are there at first.
const FEW: usize = 6;

/// The button that opens a panel. It stands out while something is chosen.
pub fn button(ui: &mut Ui, icon: &str, name: &str, chosen: usize) -> Response {
    let title = match chosen {
        0 if style::is_narrow(ui) => icon.into(),
        0 => format!("{icon} {name}"),
        _ if style::is_narrow(ui) => format!("{icon} {chosen}"),
        _ => format!("{icon} {name} ({chosen})"),
    };
    let button = egui::Button::new(title);
    let accent = palette(ui).accent;
    ui.add(if chosen > 0 { button.fill(accent.gamma_multiply(0.28)) } else { button })
}

/// Opens below its button, and stays there until somebody clicks somewhere else.
/// Tells whether to clear everything, or nothing if it is closed.
pub fn show(
    button: &Response,
    title: &str,
    found: Option<&str>,
    can_clear: bool,
    contents: impl FnOnce(&mut Ui),
) -> Option<bool> {
    let style = button.ctx.style();
    let room = button.ctx.content_rect();
    let width = WIDTH.min(room.width() - 60.0);
    let shown = egui::Popup::menu(button)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .style(|_: &mut egui::Style| ())
        .frame(Frame::popup(&style).inner_margin(Margin { right: 10, ..Margin::same(20) }))
        .gap(8.0)
        .width(width)
        .show(|ui| {
            // Or else it would grow with whatever is a bit too wide.
            ui.set_width(width);
            let clear = ui.horizontal(|ui| {
                ui.set_height(30.0);
                ui.label(style::bold(title, 18.0));
                if let Some(found) = found {
                    ui.add_space(4.0);
                    ui.weak(found);
                }
                let side = egui::Layout::right_to_left(egui::Align::Center);
                ui.with_layout(side, |ui| {
                    ui.add_space(10.0);
                    can_clear && ui.button("Clear all").clicked()
                })
                .inner
            });
            // As high as it has to be, if the window is.
            let height = (room.bottom() - ui.cursor().top() - 70.0).clamp(180.0, 660.0);
            let area = egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height);
            area.show(ui, |ui| {
                // Room for the bar.
                ui.set_width(width - 10.0);
                contents(ui);
            });
            clear.inner
        });
    shown.map(|shown| shown.inner)
}

/// Things that belong together, with a title above them.
pub fn section(ui: &mut Ui, title: &str, contents: impl FnOnce(&mut Ui)) {
    ui.add_space(10.0);
    let color = palette(ui).weak;
    ui.label(style::bold(title, 13.0).color(color));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        ui.spacing_mut().interact_size.y = HEIGHT;
        contents(ui);
    });
}

/// Which of a long list to show. The rest comes with a click on [`more`].
pub fn is_shown(ui: &Ui, id: &str, index: usize, chosen: bool) -> bool {
    index < FEW || chosen || ui.data(|data| data.get_temp(ui.id().with(id))).unwrap_or(false)
}

pub fn more(ui: &mut Ui, id: &str, count: usize) {
    let id = ui.id().with(id);
    let all = ui.data(|data| data.get_temp(id)).unwrap_or(false);
    let text = if all { "Fewer".into() } else { format!("{} more…", count - FEW) };
    let color = palette(ui).weak;
    let size = vec2(0.0, HEIGHT);
    let button = egui::Button::new(egui::RichText::new(text).size(13.5).color(color));
    if ui.add(button.frame(false).min_size(size)).clicked() {
        ui.data_mut(|data| data.insert_temp(id, !all));
    }
}

const HEIGHT: f32 = 31.0;

/// What is on an option besides its name.
#[derive(Default, Clone, Copy)]
pub struct Extra<'a> {
    pub icon: &'a str,
    pub color: Option<Color32>,
    /// How many wallpapers there are.
    pub count: Option<usize>,
}

/// Something that can be chosen with a click, and dropped with another one.
pub fn option(ui: &mut Ui, on: bool, name: &str, extra: Extra<'_>) -> Response {
    let palette = palette(ui);
    let label = Label::new(ui, extra.icon, name, style::font(13.5));
    let count = extra.count.map(|count| {
        let text = count.to_string();
        ui.painter().layout_no_wrap(text, style::font(12.0), Color32::PLACEHOLDER)
    });
    let dot = if extra.color.is_some() { 20.0 } else { 0.0 };
    let tail = count.as_ref().map_or(0.0, |count| count.size().x + 7.0);
    let width = label.width();
    let size = vec2(dot + width + tail + 26.0, HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), on, name)
    });
    let hover = style::ease(ui, response.id, response.hovered(), 0.12);
    let chosen = style::ease(ui, response.id.with("on"), on, 0.12);
    let off = style::mix(palette.button, palette.hovered, hover);
    let full = style::mix(palette.primary, palette.accent, 0.45 * hover);
    let painter = ui.painter();
    painter.rect_filled(rect, style::RADIUS, style::mix(off, full, chosen));
    let text = style::mix(palette.text, palette.on_primary, chosen);
    let mut x = rect.left() + 13.0;
    if let Some(color) = extra.color {
        let middle = egui::pos2(x + 6.0, rect.center().y);
        painter.circle_filled(middle, 6.5, color);
        // Black and white would be lost on some backgrounds.
        painter.circle_stroke(middle, 6.5, egui::Stroke::new(1.0_f32, palette.control));
        x += dot;
    }
    label.paint(painter, egui::pos2(x + width / 2.0, rect.center().y), text);
    if let Some(count) = count {
        let at = egui::pos2(x + width + 7.0, rect.center().y - count.size().y / 2.0);
        painter.galley_with_override_text_color(at, count, text.gamma_multiply(0.55));
    }
    style::focus_ring(ui, &response, rect, style::RADIUS);
    response
}

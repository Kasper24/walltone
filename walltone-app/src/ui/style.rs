//! Colours, and widgets that egui does not have.

use super::icons;
use crate::settings::UiTheme;
use crate::theme::color::Color;
use egui::{
    pos2, vec2, Align2, Color32, Context, CornerRadius, CursorIcon, FontFamily, FontId, Frame,
    Galley, Id, Margin, Pos2, Rect, Response, RichText, Sense, Shadow, Stroke, StrokeKind,
    TextStyle, Theme, Ui, Visuals, WidgetInfo, WidgetType,
};
use std::sync::Arc;

pub const RADIUS: u8 = 10;

/// Colours that are not part of egui's own.
#[derive(Clone, Copy)]
pub struct Palette {
    /// Taken from the wallpaper.
    pub accent: Color32,
    pub on_accent: Color32,
    /// What the main button of a page is made of.
    pub primary: Color32,
    pub on_primary: Color32,
    pub background: Color32,
    /// Menus and dialogs.
    pub surface: Color32,
    /// Lies on top of the wallpaper's glow, so it lets some of it through.
    pub card: Color32,
    pub button: Color32,
    pub hovered: Color32,
    pub line: Color32,
    /// Switches and the like, which are small and need to stand out.
    pub control: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub error: Color32,
    pub success: Color32,
}

const DARK: Palette = Palette {
    accent: Color32::from_rgb(0xe5, 0xe5, 0xe5),
    on_accent: Color32::from_rgb(0x0a, 0x0a, 0x0a),
    primary: Color32::from_rgb(0xf5, 0xf5, 0xf5),
    on_primary: Color32::from_rgb(0x0a, 0x0a, 0x0a),
    background: Color32::from_rgb(0x0a, 0x0a, 0x0b),
    surface: Color32::from_rgb(0x17, 0x17, 0x19),
    card: Color32::from_rgba_premultiplied(9, 9, 9, 110),
    button: Color32::from_rgba_premultiplied(18, 18, 18, 18),
    hovered: Color32::from_rgba_premultiplied(34, 34, 34, 34),
    line: Color32::from_rgba_premultiplied(24, 24, 24, 24),
    control: Color32::from_rgba_premultiplied(52, 52, 52, 52),
    text: Color32::from_rgb(0xfa, 0xfa, 0xfa),
    weak: Color32::from_rgb(0xa6, 0xa6, 0xab),
    error: Color32::from_rgb(0xff, 0x8a, 0x80),
    success: Color32::from_rgb(0x7f, 0xe0, 0xa3),
};
const LIGHT: Palette = Palette {
    accent: Color32::from_rgb(0x26, 0x26, 0x26),
    on_accent: Color32::WHITE,
    primary: Color32::from_rgb(0x17, 0x17, 0x17),
    on_primary: Color32::from_rgb(0xfa, 0xfa, 0xfa),
    background: Color32::from_rgb(0xfc, 0xfc, 0xfd),
    surface: Color32::WHITE,
    card: Color32::from_rgba_premultiplied(170, 170, 170, 170),
    button: Color32::from_rgba_premultiplied(0, 0, 0, 14),
    hovered: Color32::from_rgba_premultiplied(0, 0, 0, 28),
    line: Color32::from_rgba_premultiplied(0, 0, 0, 26),
    control: Color32::from_rgba_premultiplied(0, 0, 0, 56),
    text: Color32::from_rgb(0x0a, 0x0a, 0x0a),
    weak: Color32::from_rgb(0x5f, 0x5f, 0x66),
    error: Color32::from_rgb(0xb3, 0x26, 0x1e),
    success: Color32::from_rgb(0x1d, 0x7a, 0x3e),
};

fn accent_id() -> Id {
    Id::new("accent")
}

fn tinted(context: &Context, base: Palette) -> Palette {
    match context.data(|data| data.get_temp::<Color32>(accent_id())) {
        Some(accent) if base.text == DARK.text => {
            Palette { accent: legible(accent, 0.70, 0.86), ..base }
        }
        Some(accent) => Palette { accent: legible(accent, 0.30, 0.46), ..base },
        None => base,
    }
}

/// The same hue, but light or dark enough to be told from the background.
fn legible(color: Color32, darkest: f64, lightest: f64) -> Color32 {
    let [hue, saturation, lightness] = Color::new(color.r(), color.g(), color.b()).hsl();
    let color = Color::from_hsl([hue, saturation.min(0.9), lightness.clamp(darkest, lightest)]);
    let [r, g, b] = color.to_bytes();
    Color32::from_rgb(r, g, b)
}

pub fn palette(ui: &Ui) -> Palette {
    tinted(ui.ctx(), if ui.visuals().dark_mode { DARK } else { LIGHT })
}

/// Always the dark one, for what is drawn on top of a picture.
pub fn on_picture(context: &Context) -> Palette {
    tinted(context, DARK)
}

pub fn apply(context: &Context, theme: UiTheme) {
    context.set_theme(match theme {
        UiTheme::Dark => Theme::Dark,
        UiTheme::Light => Theme::Light,
    });
    for (theme, palette) in [(Theme::Dark, DARK), (Theme::Light, LIGHT)] {
        context.style_mut_of(theme, |style| {
            style.visuals = visuals(theme, palette);
            style.interaction.selectable_labels = false;
            let spacing = &mut style.spacing;
            spacing.item_spacing = vec2(8.0, 8.0);
            spacing.button_padding = vec2(13.0, 7.0);
            spacing.interact_size.y = 34.0;
            spacing.slider_width = 150.0;
            spacing.slider_rail_height = 4.0;
            spacing.icon_width = 18.0;
            spacing.icon_width_inner = 11.0;
            spacing.combo_width = 150.0;
            spacing.menu_margin = Margin::same(8);
            spacing.scroll = egui::style::ScrollStyle::thin();
            style.text_styles = [
                (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
                (TextStyle::Body, FontId::new(14.5, FontFamily::Proportional)),
                (TextStyle::Button, FontId::new(14.5, FontFamily::Proportional)),
                (TextStyle::Heading, bold_font(20.0)),
                (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
            ]
            .into();
        });
    }
    let accent = context.data(|data| data.get_temp::<Color32>(accent_id()));
    tint(context, accent);
}

/// Gives everything the colour of a wallpaper.
pub fn tint(context: &Context, accent: Option<Color32>) {
    context.data_mut(|data| match accent {
        Some(accent) => data.insert_temp(accent_id(), accent),
        None => data.remove::<Color32>(accent_id()),
    });
    for (theme, base) in [(Theme::Dark, DARK), (Theme::Light, LIGHT)] {
        let palette = tinted(context, base);
        context.style_mut_of(theme, |style| tint_visuals(&mut style.visuals, palette));
    }
}

fn tint_visuals(visuals: &mut Visuals, palette: Palette) {
    visuals.hyperlink_color = palette.accent;
    visuals.selection.bg_fill = palette.accent.gamma_multiply(0.45);
    visuals.widgets.active.bg_stroke.color = palette.accent;
}

fn visuals(theme: Theme, palette: Palette) -> Visuals {
    let mut visuals = theme.default_visuals();
    let radius = CornerRadius::same(RADIUS);
    visuals.panel_fill = palette.background;
    visuals.window_fill = palette.surface;
    visuals.window_stroke = Stroke::new(1.0_f32, palette.line);
    visuals.window_corner_radius = CornerRadius::same(18);
    visuals.menu_corner_radius = CornerRadius::same(14);
    visuals.popup_shadow = Shadow {
        offset: [0, 12],
        blur: 40,
        spread: 0,
        color: Color32::from_black_alpha(if theme == Theme::Dark { 150 } else { 40 }),
    };
    visuals.window_shadow = visuals.popup_shadow;
    visuals.extreme_bg_color = palette.button;
    visuals.text_edit_bg_color = Some(palette.button);
    visuals.faint_bg_color = palette.button;
    visuals.code_bg_color = palette.button;
    visuals.error_fg_color = palette.error;
    visuals.weak_text_color = Some(palette.weak);
    visuals.selection.stroke = Stroke::new(1.0_f32, palette.text);
    visuals.slider_trailing_fill = true;
    visuals.handle_shape = egui::style::HandleShape::Circle;
    visuals.indent_has_left_vline = false;
    visuals.interact_cursor = Some(CursorIcon::PointingHand);
    let widgets = &mut visuals.widgets;
    for (widget, fill, handle, stroke) in [
        (&mut widgets.noninteractive, palette.button, palette.control, palette.line),
        (&mut widgets.inactive, palette.button, palette.control, Color32::TRANSPARENT),
        (&mut widgets.hovered, palette.hovered, palette.text, palette.line),
        (&mut widgets.active, palette.hovered, palette.text, palette.accent),
        (&mut widgets.open, palette.hovered, palette.control, palette.line),
    ] {
        widget.bg_fill = handle;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0_f32, stroke);
        widget.fg_stroke = Stroke::new(1.0_f32, palette.text);
        widget.corner_radius = radius;
        widget.expansion = 0.0;
    }
    tint_visuals(&mut visuals, palette);
    visuals
}

// ---- text ---------------------------------------------------------------

pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

/// For nothing but icons, which fill a square of this size.
pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub fn bold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(bold_font(size))
}

/// One line that ends in an ellipsis if there is more of it than room.
pub fn short_text(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// One line of text, with an icon in front of it if there is one.
pub struct Label {
    icon: Option<Arc<Galley>>,
    text: Arc<Galley>,
    gap: f32,
}

impl Label {
    pub fn new(ui: &Ui, icon: &str, text: &str, font: FontId) -> Self {
        let layout =
            |text: &str, font| ui.painter().layout_no_wrap(text.into(), font, Color32::PLACEHOLDER);
        let gap = if text.is_empty() { 0.0 } else { (font.size * 0.55).round() };
        let icon_font = icon_font((font.size * 1.15).round());
        let icon = (!icon.is_empty()).then(|| layout(icon, icon_font));
        Self { icon, text: layout(text, font), gap }
    }

    pub fn width(&self) -> f32 {
        self.text.size().x + self.icon.as_ref().map_or(0.0, |icon| icon.size().x + self.gap)
    }

    pub fn paint(self, painter: &egui::Painter, center: Pos2, color: Color32) {
        let mut x = center.x - self.width() / 2.0;
        let mut paint = |galley: Arc<Galley>| {
            let (size, y) = (galley.size(), center.y - galley.size().y / 2.0);
            painter.galley_with_override_text_color(pos2(x, y), galley, color);
            x += size.x + self.gap;
        };
        self.icon.into_iter().for_each(&mut paint);
        paint(self.text);
    }
}

// ---- movement -----------------------------------------------------------

/// Goes from 0 to 1 while something applies, and back.
pub fn ease(ui: &Ui, id: Id, on: bool, seconds: f32) -> f32 {
    ui.ctx().animate_bool_with_time_and_easing(id, on, seconds, egui::emath::easing::cubic_out)
}

pub fn mix(from: Color32, to: Color32, amount: f32) -> Color32 {
    from.lerp_to_gamma(to, amount)
}

// ---- buttons ------------------------------------------------------------

struct Colors {
    fill: Color32,
    hovered: Color32,
    text: Color32,
}

fn filled_button(
    ui: &mut Ui,
    (icon, text): (&str, &str),
    width: Option<f32>,
    colors: &Colors,
) -> Response {
    let label = Label::new(ui, icon, text, bold_font(14.0));
    let size = vec2(width.unwrap_or(label.width() + 32.0), 40.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), text));
    let hover = ease(ui, response.id, response.hovered(), 0.12);
    let rect = rect.shrink(if response.is_pointer_button_down_on() { 1.0 } else { 0.0 });
    ui.painter().rect_filled(rect, 12, mix(colors.fill, colors.hovered, hover));
    focus_ring(ui, &response, rect, 12);
    label.paint(ui.painter(), rect.center(), colors.text);
    response
}

/// The button that does what a page is for.
pub fn primary_button(ui: &mut Ui, enabled: bool, icon: &str, text: &str) -> Response {
    primary_button_sized(ui, enabled, icon, text, None)
}

pub fn primary_button_sized(
    ui: &mut Ui,
    enabled: bool,
    icon: &str,
    text: &str,
    width: Option<f32>,
) -> Response {
    let palette = palette(ui);
    let colors = Colors {
        fill: palette.primary,
        hovered: mix(palette.primary, palette.accent, 0.45),
        text: palette.on_primary,
    };
    ui.add_enabled_ui(enabled, |ui| filled_button(ui, (icon, text), width, &colors)).inner
}

pub fn button(ui: &mut Ui, enabled: bool, icon: &str, text: &str, width: Option<f32>) -> Response {
    let palette = palette(ui);
    let colors = Colors { fill: palette.button, hovered: palette.hovered, text: palette.text };
    ui.add_enabled_ui(enabled, |ui| filled_button(ui, (icon, text), width, &colors)).inner
}

/// Round, with only a picture on it.
pub fn icon_button(ui: &mut Ui, icon: &str, about: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
    paint_icon_button(ui, rect, &response, icon, about, Color32::TRANSPARENT);
    response.on_hover_text(about)
}

/// Stays on until it is clicked again.
pub fn toggle_button(ui: &mut Ui, on: bool, icon: &str, about: &str) -> Response {
    let palette = palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, on, about));
    let hover = ease(ui, response.id, response.hovered(), 0.12);
    let (fill, color) = match on {
        true => (mix(palette.primary, palette.accent, 0.45 * hover), palette.on_primary),
        false => (mix(palette.button, palette.hovered, hover), palette.text),
    };
    ui.painter().rect_filled(rect, 12, fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, icon_font(16.0), color);
    focus_ring(ui, &response, rect, 12);
    response.on_hover_text(about)
}

/// The same at a certain place, for on top of pictures.
pub fn icon_button_at(ui: &Ui, rect: Rect, id: Id, icon: &str, about: &str) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    paint_icon_button(ui, rect, &response, icon, about, Color32::from_black_alpha(120));
    response.on_hover_text(about)
}

/// For inside of something else.
pub fn small_icon_button(ui: &mut Ui, icon: &str, about: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    paint_icon_button(ui, rect, &response, icon, about, Color32::TRANSPARENT);
    response.on_hover_text(about)
}

/// Something that was chosen, to click away.
pub fn chip(ui: &mut Ui, label: Label, about: &str) -> Response {
    let palette = palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(label.width() + 18.0, 26.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), about));
    let hover = ease(ui, response.id, response.hovered(), 0.12);
    ui.painter().rect_filled(rect, 8, mix(palette.button, palette.hovered, hover));
    focus_ring(ui, &response, rect, 8);
    label.paint(ui.painter(), rect.center(), palette.text);
    response.on_hover_text(about)
}

fn paint_icon_button(
    ui: &Ui,
    rect: Rect,
    response: &Response,
    icon: &str,
    about: &str,
    fill: Color32,
) {
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), about));
    let on_picture = fill != Color32::TRANSPARENT;
    let palette = if on_picture { on_picture_palette(ui) } else { palette(ui) };
    let hover = ease(ui, response.id, response.hovered(), 0.12);
    let radius = rect.width() / 2.0;
    let hovered = if on_picture { palette.primary } else { palette.hovered };
    ui.painter().circle_filled(rect.center(), radius, mix(fill, hovered, hover));
    let color = if on_picture {
        mix(palette.text, palette.on_primary, hover)
    } else {
        mix(palette.weak, palette.text, hover)
    };
    let size = rect.width() * 0.5;
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, icon_font(size), color);
    focus_ring(ui, response, rect, radius as u8);
}

fn on_picture_palette(ui: &Ui) -> Palette {
    on_picture(ui.ctx())
}

pub fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if response.has_focus() {
        let stroke = Stroke::new(2.0_f32, palette(ui).accent);
        ui.painter().rect_stroke(rect, radius, stroke, StrokeKind::Inside);
    }
}

// ---- choosing one of a few ----------------------------------------------

/// One of the large words at the top of the window.
pub fn heading_link(ui: &mut Ui, selected: bool, text: &str) -> Response {
    let palette = palette(ui);
    let galley = ui.painter().layout_no_wrap(text.into(), bold_font(25.0), palette.text);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, text));
    let hover = ease(ui, response.id, response.hovered(), 0.15);
    let on = ease(ui, response.id.with("on"), selected, 0.2);
    let dim = mix(palette.weak.gamma_multiply(0.75), palette.text, hover.max(on));
    ui.painter().galley_with_override_text_color(rect.min, galley, dim);
    focus_ring(ui, &response, rect.expand(4.0), 8);
    response
}

/// Whether there is little room, so that things have to be left out.
pub fn is_narrow(ui: &Ui) -> bool {
    ui.ctx().content_rect().width() < 1000.0
}

/// Something to choose with [`pills`] or [`segmented`].
pub type Choice<'a, T> = (T, &'a str, &'a str);

/// Loose tabs, where a highlight slides to the chosen one.
pub fn pills<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: &str,
    current: &mut T,
    options: &[Choice<'_, T>],
) -> bool {
    tabs(ui, id, current, options, None, false)
}

/// Something wide that scrolls sideways, with a button for those without a wheel.
pub fn scrolling<R>(ui: &mut Ui, id: &str, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let id = ui.id().with((id, "scrolling"));
    // The button only needs room if there was more than fits the last time.
    let wide = id.with("wide");
    let was = ui.data(|data| data.get_temp::<f32>(wide)).unwrap_or_default();
    let room = ui.available_width();
    let width = if was > room { room - 44.0 } else { room };
    ui.style_mut().always_scroll_the_only_direction = true;
    // Clicks arrive after what they are for has been drawn.
    let by = ui.data_mut(|data| data.remove_temp::<f32>(id)).unwrap_or_default();
    let output = egui::ScrollArea::horizontal()
        .id_salt(id)
        .max_width(width)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            let result = ui.horizontal(contents).inner;
            if by != 0.0 {
                ui.scroll_with_delta(vec2(-by, 0.0));
            }
            result
        });
    let (all, seen) = (output.content_size.x, output.inner_rect.width());
    if all != was {
        ui.data_mut(|data| data.insert_temp(wide, all));
        ui.ctx().request_repaint();
    }
    if was > room && all > seen + 1.0 {
        let at_end = output.state.offset.x + seen >= all - 1.0;
        let (icon, about) = match at_end {
            true => (icons::CHEVRON_LEFT, "Back to the start"),
            false => (icons::CHEVRON_RIGHT, "More"),
        };
        if icon_button(ui, icon, about).clicked() {
            let by = if at_end { -all } else { seen * 0.8 };
            ui.data_mut(|data| data.insert_temp(id, by));
            ui.ctx().request_repaint();
        }
    }
    output.inner
}

/// Tabs that share a box and fill the width.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: &str,
    current: &mut T,
    options: &[Choice<'_, T>],
    width: f32,
) -> bool {
    tabs(ui, id, current, options, Some(width), false)
}

/// The same with nothing but icons, which tell what they mean when pointed at.
pub fn segmented_icons<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: &str,
    current: &mut T,
    options: &[Choice<'_, T>],
) -> bool {
    tabs(ui, id, current, options, Some(36.0 * options.len() as f32 + 6.0), true)
}

fn tabs<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: &str,
    current: &mut T,
    options: &[Choice<'_, T>],
    width: Option<f32>,
    only_icons: bool,
) -> bool {
    let palette = palette(ui);
    let id = ui.id().with(id);
    let height = 34.0;
    let gap = 4.0;
    let inset = if width.is_some() { 3.0 } else { 0.0 };
    let texts: Vec<_> = options
        .iter()
        .map(|(_, icon, text)| Label::new(ui, icon, if only_icons { "" } else { text }, font(13.5)))
        .collect();
    let count = options.len() as f32;
    let texts_width: f32 = texts.iter().map(Label::width).sum();
    let padding = if ui.available_width() < texts_width + 30.0 * count { 17.0 } else { 26.0 };
    let natural = texts_width + padding * count;
    let total = width.unwrap_or(natural + gap * (count - 1.0));
    let (area, _) = ui.allocate_exact_size(vec2(total, height), Sense::hover());
    // In a box, what is left over is shared evenly.
    let spare = width.map_or(0.0, |width| (width - 2.0 * inset - natural) / count);
    if width.is_some() {
        ui.painter().rect_filled(area, 12, palette.button);
    }

    let mut left = area.left() + inset;
    let mut rects = Vec::with_capacity(options.len());
    for text in &texts {
        let size = vec2(text.width() + padding + spare, height - 2.0 * inset);
        rects.push(Rect::from_min_size(pos2(left, area.top() + inset), size));
        left += size.x + if width.is_some() { 0.0 } else { gap };
    }
    if let Some(chosen) = options.iter().position(|(value, ..)| value == current) {
        let target = rects[chosen];
        // It may be one of those that need scrolling.
        let known = ui.data(|data| data.get_temp(id.with("chosen")));
        if width.is_none() && known != Some(chosen) {
            ui.data_mut(|data| data.insert_temp(id.with("chosen"), chosen));
            ui.scroll_to_rect(target, None);
        }
        let slide = |name: &str, to: f32| {
            ui.ctx().animate_value_with_time(id.with(name), to - area.left(), 0.16) + area.left()
        };
        let highlight = Rect::from_min_max(
            pos2(slide("left", target.left()), target.top()),
            pos2(slide("right", target.right()), target.bottom()),
        );
        ui.painter().rect_filled(highlight, RADIUS, palette.primary);
    }
    let mut changed = false;
    for (((value, _, label), text), rect) in options.iter().zip(texts).zip(rects) {
        let selected = value == current;
        let mut response = ui.interact(rect, id.with(label), Sense::click());
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, *label)
        });
        if only_icons {
            response = response.on_hover_text(*label);
        }
        let hover = ease(ui, response.id, response.hovered() && !selected, 0.12);
        if hover > 0.0 {
            ui.painter().rect_filled(rect, RADIUS, palette.button.gamma_multiply(hover));
        }
        let on = ease(ui, response.id.with("on"), selected, 0.16);
        let color = mix(mix(palette.weak, palette.text, hover), palette.on_primary, on);
        text.paint(ui.painter(), rect.center(), color);
        focus_ring(ui, &response, rect, RADIUS);
        if response.clicked() && !selected {
            *current = *value;
            changed = true;
            // It may be half hidden at the edge of something that scrolls.
            ui.scroll_to_rect(rect.expand2(vec2(24.0, 0.0)), None);
        }
    }
    changed
}

pub fn choice<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    options: &[T],
    name: impl Fn(T) -> String,
) -> bool {
    let before = *value;
    egui::ComboBox::from_id_salt(id)
        .selected_text(name(before))
        .icon(|ui, rect, visuals, _| {
            let color = visuals.fg_stroke.color.gamma_multiply(0.7);
            let place = Align2::CENTER_CENTER;
            ui.painter().text(rect.center(), place, icons::CHEVRON_DOWN, icon_font(14.0), color);
        })
        .height(360.0)
        .show_ui(ui, |ui| {
            for option in options {
                ui.selectable_value(value, *option, name(*option));
            }
        });
    *value != before
}

/// Text with a switch at the end of the line.
pub fn switch(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let palette = palette(ui);
    let size = vec2(36.0, 20.0);
    let width = ui.available_width();
    let galley = ui.painter().layout(text.into(), font(14.5), palette.text, width - size.x - 14.0);
    let height = galley.size().y.max(30.0);
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *on, text));
    let place = Align2::LEFT_CENTER.align_size_within_rect(galley.size(), rect);
    ui.painter().galley(place.min, galley, palette.text);

    let track = Align2::RIGHT_CENTER.align_size_within_rect(size, rect);
    let amount = ease(ui, response.id, *on, 0.14);
    let hover = ease(ui, response.id.with("hover"), response.hovered(), 0.12);
    let off = mix(palette.control, palette.weak, hover * 0.4);
    ui.painter().rect_filled(track, 10, mix(off, palette.accent, amount));
    let x = egui::lerp(track.left() + 10.0..=track.right() - 10.0, amount);
    let knob = mix(Color32::WHITE, palette.on_accent, amount);
    ui.painter().circle_filled(pos2(x, track.center().y), 7.5, knob);
    focus_ring(ui, &response, track.expand(3.0), 13);
    response
}

// ---- boxes --------------------------------------------------------------

/// Lets some of the background through.
pub fn glass(ui: &Ui) -> Frame {
    let palette = palette(ui);
    Frame::new()
        .fill(palette.card)
        .stroke(Stroke::new(1.0_f32, palette.line))
        .corner_radius(CornerRadius::same(18))
}

/// The same as [`section`], but inside of a box.
pub fn card<R>(ui: &mut Ui, title: &str, contents: impl FnOnce(&mut Ui) -> R) -> R {
    glass(ui)
        .inner_margin(Margin::same(20))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold(title, 16.5));
            ui.add_space(4.0);
            contents(ui)
        })
        .inner
}

/// How much of a [`row`] is for the label.
pub fn label_width(ui: &Ui) -> f32 {
    (ui.available_width() * 0.34).clamp(84.0, 220.0)
}

/// A label on the left and its control on the right.
pub fn row<R>(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let width = label_width(ui);
        let (rect, response) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
        let color = palette(ui).weak;
        let galley = short_text(ui, label, font(14.0), color, width);
        let place = Align2::LEFT_CENTER.align_size_within_rect(galley.size(), rect);
        ui.painter().galley(place.min, galley, color);
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, label));
        control(ui)
    })
    .inner
}

/// Next to each other if there is room for it, or else below each other.
pub fn columns(ui: &mut Ui, count: usize, mut contents: impl FnMut(&mut Ui, usize)) {
    ui.spacing_mut().item_spacing.x = 14.0;
    if ui.available_width() / count as f32 > 460.0 {
        ui.columns(count, |columns| {
            for (index, ui) in columns.iter_mut().enumerate() {
                ui.spacing_mut().item_spacing.x = 8.0;
                contents(ui, index);
            }
        });
    } else {
        ui.spacing_mut().item_spacing.x = 8.0;
        (0..count).for_each(|index| contents(ui, index));
    }
}

/// Several things in a line, in the middle.
pub fn centered_row(ui: &mut Ui, id: &str, height: f32, contents: impl FnOnce(&mut Ui)) {
    let id = ui.id().with(id);
    // How wide it was the last time.
    let known = ui.data(|data| data.get_temp::<f32>(id));
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let left = area.center().x - known.unwrap_or(0.0) / 2.0;
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area.with_min_x(left.max(area.left())))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    contents(&mut ui);
    let width = ui.min_rect().width();
    if known.is_none_or(|known| (known - width).abs() > 0.5) {
        ui.data_mut(|data| data.insert_temp(id, width));
        ui.ctx().request_discard("the width of a row has changed");
    }
}

/// `date_added` becomes `Date added`.
pub fn title(name: &str) -> String {
    if name.starts_with(char::is_uppercase) {
        return name.into();
    }
    let name = name.replace(['_', '-'], " ");
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// A large message in the middle of an otherwise empty page.
pub fn empty<R>(ui: &mut Ui, icon: &str, title: &str, text: &str, more: impl FnOnce(&mut Ui) -> R) {
    let palette = palette(ui);
    ui.vertical_centered(|ui| {
        ui.add_space(((ui.available_height() - 400.0) * 0.45).max(8.0));
        let (rect, _) = ui.allocate_exact_size(vec2(92.0, 92.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 46.0, palette.accent.gamma_multiply(0.14));
        ui.painter().circle_stroke(
            rect.center(),
            46.0,
            Stroke::new(1.0_f32, palette.accent.gamma_multiply(0.3)),
        );
        let place = Align2::CENTER_CENTER;
        ui.painter().text(rect.center(), place, icon, icon_font(36.0), palette.accent);
        ui.add_space(10.0);
        ui.label(bold(title, 21.0));
        let mut job = egui::text::LayoutJob::simple(text.into(), font(14.5), palette.weak, 460.0);
        job.halign = egui::Align::Center;
        let galley = ui.painter().layout_job(job);
        let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, text));
        ui.painter().galley(rect.center_top(), galley, palette.weak);
        ui.add_space(12.0);
        more(ui)
    });
}

/// The part of a texture to show so that it covers `target` completely.
pub fn cover(texture: egui::Vec2, target: egui::Vec2) -> Rect {
    let (a, b) = (texture.x / texture.y.max(1.0), target.x / target.y.max(1.0));
    let part = if a > b { vec2(b / a, 1.0) } else { vec2(1.0, a / b) };
    Rect::from_center_size(pos2(0.5, 0.5), part)
}

/// The largest rectangle of a certain shape in the middle of another one.
pub fn contain(shape: egui::Vec2, area: Rect) -> Rect {
    let scale = (area.width() / shape.x.max(1.0)).min(area.height() / shape.y.max(1.0));
    Rect::from_center_size(area.center(), shape * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covering_keeps_the_shape() {
        assert_eq!(cover(vec2(200.0, 100.0), vec2(50.0, 50.0)).size(), vec2(0.5, 1.0));
        assert_eq!(cover(vec2(100.0, 200.0), vec2(50.0, 50.0)).size(), vec2(1.0, 0.5));
        assert_eq!(cover(vec2(16.0, 9.0), vec2(160.0, 90.0)).size(), vec2(1.0, 1.0));
    }

    #[test]
    fn containing_keeps_the_shape() {
        let area = Rect::from_min_size(pos2(10.0, 10.0), vec2(100.0, 100.0));
        let inside = contain(vec2(16.0, 9.0), area);
        assert_eq!(inside.size(), vec2(100.0, 56.25));
        assert_eq!(inside.center(), area.center());
    }

    #[test]
    fn accents_stay_readable() {
        for color in [Color32::BLACK, Color32::WHITE, Color32::from_rgb(20, 0, 90)] {
            let light = legible(color, 0.70, 0.86);
            let dark = legible(color, 0.30, 0.46);
            assert!(light.intensity() > 0.4, "{light:?}");
            assert!(dark.intensity() < 0.5, "{dark:?}");
        }
    }

    #[test]
    fn titles() {
        assert_eq!(title("black_and_white"), "Black and white");
        assert_eq!(title(""), "");
    }
}

//! Many wallpapers at once.

use super::backdrop;
use super::icons;
use super::pictures::{Origin, Picture, Pictures};
use super::style::{self, palette, Palette};
use crate::settings::{Arrangement, ThumbnailSize};
use egui::epaint::RectShape;
use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, TextStyle,
    Ui, Vec2, WidgetInfo, WidgetType,
};

pub const CORNER: u8 = 14;
const GAP: f32 = 14.0;
/// The height of a tile for its width.
const WIDE: f32 = 0.625;
/// Leaves room for what floats at the bottom of the window.
const END: f32 = 104.0;

pub struct Card<'a> {
    pub origin: Origin,
    pub name: &'a str,
    /// An icon and a word about what it is.
    pub badge: Option<(&'a str, &'a str)>,
    /// Shown next to the name.
    pub note: String,
    /// Whether a screen is showing it now.
    pub active: bool,
    /// Whether it is on this computer already, where that is not obvious.
    pub owned: bool,
    /// While it is being downloaded, and how much of it has arrived, if that is known.
    pub arriving: Option<Option<f32>>,
}

#[derive(Default)]
pub struct Clicked {
    /// Which one, and where it is on the screen.
    pub selected: Option<(usize, Rect)>,
    /// The button for using it right away.
    pub activated: Option<usize>,
    /// Where the one that is away belongs, if that can be seen.
    pub home: Option<Rect>,
    /// The end can be seen, so more would be useful.
    pub at_end: bool,
}

/// Where everything goes. A mosaic consists of bands that are two rows high
/// and have one large picture each, once on the left and once on the right.
struct Plan {
    columns: usize,
    tile: Vec2,
    mosaic: bool,
    count: usize,
}

impl Plan {
    fn new(width: f32, minimum: f32, count: usize, mosaic: bool, shape: f32) -> Self {
        let columns = ((width + GAP) / (minimum + GAP)).floor().max(1.0);
        let tile = (width - GAP * (columns - 1.0)) / columns;
        let columns = columns as usize;
        let mosaic = mosaic && columns >= 3;
        Self { columns, tile: vec2(tile, (tile * shape).round()), mosaic, count }
    }

    /// How many pictures a band has, and how high it is with the gap below.
    fn band(&self) -> (usize, f32) {
        if self.mosaic {
            (2 * self.columns - 3, 2.0 * (self.tile.y + GAP))
        } else {
            (self.columns, self.tile.y + GAP)
        }
    }

    /// The last band is an ordinary one if there is not enough for it.
    fn complete_bands(&self) -> usize {
        self.count / self.band().0
    }

    fn height(&self) -> f32 {
        let (per_band, height) = self.band();
        let rest = (self.count % per_band).div_ceil(self.columns);
        self.complete_bands() as f32 * height + rest as f32 * (self.tile.y + GAP) - GAP
    }

    /// The indices of everything that may be visible.
    fn visible(&self, top: f32, bottom: f32) -> std::ops::Range<usize> {
        let (per_band, height) = self.band();
        let first = (top / height).floor().max(0.0) as usize;
        let last = (bottom / height).ceil().max(0.0) as usize;
        let from = first.min(self.complete_bands()) * per_band;
        let to = if last > self.complete_bands() { self.count } else { last * per_band };
        from.min(self.count)..to.min(self.count)
    }

    fn place(&self, index: usize) -> Rect {
        let (per_band, height) = self.band();
        let (band, index) = (index / per_band, index % per_band);
        let step = self.tile + vec2(GAP, GAP);
        let at = |column: usize, row: usize| {
            pos2(column as f32 * step.x, row as f32 * step.y + band as f32 * height)
        };
        if !self.mosaic || band >= self.complete_bands() {
            let place = at(index % self.columns, index / self.columns);
            return Rect::from_min_size(place, self.tile);
        }
        let mirrored = band % 2 == 1;
        if index == 0 {
            let column = if mirrored { self.columns - 2 } else { 0 };
            return Rect::from_min_size(at(column, 0), self.tile * 2.0 + vec2(GAP, GAP));
        }
        let small = self.columns - 2;
        let column = (index - 1) % small + if mirrored { 0 } else { 2 };
        Rect::from_min_size(at(column, (index - 1) / small), self.tile)
    }
}

/// How to show many of them.
#[derive(Clone, Copy)]
pub struct Options {
    pub size: ThumbnailSize,
    pub arrangement: Arrangement,
    /// This one is somewhere else at the moment, and leaves a gap.
    pub away: Option<usize>,
    /// For previews from the workshop, which are small squares. Most of them move.
    pub squares: bool,
}

pub fn show<'a>(
    ui: &mut Ui,
    id: &str,
    pictures: &mut Pictures,
    options: Options,
    count: usize,
    card: impl Fn(usize) -> Card<'a>,
) -> Clicked {
    let (minimum, resolution) = match options.size {
        ThumbnailSize::Small => (150.0, 320),
        ThumbnailSize::Medium => (235.0, 480),
        ThumbnailSize::Large => (350.0, 640),
    };
    let mut clicked = Clicked::default();
    // Next to the pictures, and not on top of them.
    let plan = Plan::new(
        ui.available_width() - 14.0,
        minimum,
        count,
        // They are not sharp enough to be large.
        options.arrangement == Arrangement::Mosaic && !options.squares,
        if options.squares { 1.0 } else { WIDE },
    );
    egui::ScrollArea::vertical().id_salt(id).auto_shrink(false).show_viewport(ui, |ui, visible| {
        ui.set_height(plan.height() + END);
        let origin = ui.min_rect().min.to_vec2();
        // A little more than fits, so that it is there before one gets to it.
        let indices = plan.visible(visible.top() - 120.0, visible.bottom() + 320.0);
        clicked.at_end = indices.end >= count;
        for index in indices {
            let rect = plan.place(index).translate(origin);
            let large = rect.width() > plan.tile.x * 1.5;
            let resolution = if large { 640 } else { resolution };
            let hidden = options.away == Some(index);
            if hidden && ui.clip_rect().contains_rect(rect.shrink(rect.height() * 0.4)) {
                clicked.home = Some(rect);
            }
            let (selected, activated) =
                show_card(ui, pictures, (index, resolution), rect, hidden, options, &card(index));
            if selected {
                clicked.selected = Some((index, rect));
            }
            if activated {
                clicked.activated = Some(index);
            }
        }
    });
    clicked
}

/// Tells whether the picture and its button were clicked.
fn show_card(
    ui: &mut Ui,
    pictures: &mut Pictures,
    (index, resolution): (usize, u32),
    rect: Rect,
    hidden: bool,
    options: Options,
    card: &Card<'_>,
) -> (bool, bool) {
    let light = style::on_picture(ui.ctx());
    let id = ui.id().with(("card", index));
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, card.name));
    if response.gained_focus() {
        ui.scroll_to_rect(rect.expand(40.0), None);
    }
    if hidden {
        ui.painter().rect_filled(rect, CORNER, palette(ui).button);
        return (false, false);
    }
    // Buttons on top of it take the pointer away, but it still is hovered.
    let hovered = ui.rect_contains_pointer(rect) && ui.is_enabled();
    let hover = style::ease(ui, id.with("hover"), hovered || response.has_focus(), 0.2);

    let resolution = best_width(resolution, ui.ctx().pixels_per_point());
    let look = Look { radius: CORNER, zoom: 1.0 + 0.07 * hover, opacity: 1.0 };
    paint_picture(ui, pictures, &card.origin, resolution, rect, look);
    if options.squares && (hovered || response.has_focus()) {
        if let Some(texture) = pictures.moving(ui.ctx(), &card.origin) {
            let uv = style::cover(texture.size_vec2(), rect.size());
            paint_texture(ui, texture.id(), uv, rect, look);
        }
    }

    let painter = ui.painter();
    if hover > 0.0 {
        let shade = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 96.0), rect.max);
        backdrop::shade(painter, shade.intersect(rect), CORNER, hover);
    }
    let mut corner = rect.left_top() + vec2(10.0, 10.0);
    if card.active {
        let ring = Stroke::new(2.5_f32, light.accent);
        painter.rect_stroke(rect, CORNER, ring, StrokeKind::Inside);
        corner.x +=
            badge(ui, corner, icons::MONITOR, "On screen", light.accent, light.on_accent) + 6.0;
    }
    if let Some((icon, text)) = card.badge {
        badge(ui, corner, icon, text, Color32::from_black_alpha(150), Color32::WHITE);
    }
    if card.owned {
        let middle = rect.right_top() + vec2(-22.0, 22.0);
        painter.circle_filled(middle, 12.0, light.accent);
        let (place, font) = (Align2::CENTER_CENTER, style::icon_font(13.0));
        painter.text(middle, place, icons::CHECK, font, light.on_accent);
    }
    if let Some(share) = card.arriving {
        arriving(ui, rect, share, light.accent);
    }

    let mut activated = false;
    if hover > 0.0 {
        let size = 36.0;
        let place = rect.max - vec2(size + 10.0, size + 10.0);
        let button = Rect::from_min_size(place, vec2(size, size));
        let base = pos2(rect.left() + 14.0, rect.bottom() - 28.0 + 8.0 * (1.0 - hover));
        let color = light.text.gamma_multiply(hover);
        let width = rect.width() - size - 40.0;
        let name = style::short_text(ui, card.name, style::bold_font(14.0), color, width);
        let y = base.y - if card.note.is_empty() { name.size().y / 2.0 } else { 16.0 };
        painter.galley(pos2(base.x, y), name, color);
        if !card.note.is_empty() {
            let color = light.weak.gamma_multiply(hover);
            let note = style::short_text(ui, &card.note, style::font(12.0), color, width);
            painter.galley(pos2(base.x, base.y + 3.0), note, color);
        }
        if hovered && rect.width() > 130.0 && card.arriving.is_none() {
            let about = "Set as wallpaper";
            let response =
                style::icon_button_at(ui, button, id.with("set"), icons::WALLPAPER, about);
            activated = response.clicked();
        }
    }
    style::focus_ring(ui, &response, rect, CORNER);
    (response.clicked() && !activated, activated)
}

/// Dims a picture that is still on its way, with a bar for how much of it is there.
fn arriving(ui: &Ui, rect: Rect, share: Option<f32>, accent: Color32) {
    let painter = ui.painter();
    painter.rect_filled(rect, CORNER, Color32::from_black_alpha(120));
    let rail = Rect::from_center_size(rect.center(), vec2(rect.width() * 0.6, 6.0));
    painter.rect_filled(rail, 3, Color32::from_white_alpha(50));
    let part = match share {
        Some(share) => 0.0..=share.clamp(0.04, 1.0),
        None => {
            // Goes back and forth.
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
            let time = ui.input(|input| input.time);
            let at = 0.5 - 0.5 * (time * 2.4).cos() as f32;
            at * 0.7..=at * 0.7 + 0.3
        }
    };
    let bar = Rect::from_x_y_ranges(
        egui::lerp(rail.x_range(), *part.start())..=egui::lerp(rail.x_range(), *part.end()),
        rail.y_range(),
    );
    painter.rect_filled(bar, 3, accent);
}

/// The smallest thumbnail that still is sharp.
fn best_width(points: u32, scale: f32) -> u32 {
    let wanted = (points as f32 * scale.max(1.0)) as u32;
    super::pictures::WIDTHS.into_iter().rev().find(|width| *width >= wanted).unwrap_or(640)
}

/// Returns how wide it is.
pub fn badge(ui: &Ui, at: Pos2, icon: &str, text: &str, fill: Color32, color: Color32) -> f32 {
    let label = style::Label::new(ui, icon, text, style::font(12.0));
    let rect = Rect::from_min_size(at, vec2(label.width() + 18.0, 24.0));
    ui.painter().rect_filled(rect, 12, fill);
    label.paint(ui.painter(), rect.center(), color);
    rect.width()
}

#[derive(Clone, Copy)]
pub struct Look {
    pub radius: u8,
    pub zoom: f32,
    pub opacity: f32,
}

impl Look {
    pub fn rounded(radius: u8) -> Self {
        Self { radius, zoom: 1.0, opacity: 1.0 }
    }
}

/// Draws a thumbnail that covers the rectangle, or why there is none.
pub fn paint_picture(
    ui: &Ui,
    pictures: &mut Pictures,
    origin: &Origin,
    resolution: u32,
    rect: Rect,
    look: Look,
) {
    let palette = palette(ui);
    match pictures.get(origin, resolution) {
        Picture::Ready(texture, age) => {
            let fade = (age / 0.25).clamp(0.0, 1.0);
            if fade < 1.0 {
                placeholder(ui, rect, look, &palette);
                ui.ctx().request_repaint();
            }
            let uv = style::cover(texture.size_vec2(), rect.size());
            paint_texture(
                ui,
                texture.id(),
                uv,
                rect,
                Look { opacity: look.opacity * fade, ..look },
            );
        }
        Picture::Loading => placeholder(ui, rect, look, &palette),
        Picture::Failed(error) => {
            placeholder(ui, rect, look, &palette);
            let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            if rect.height() < 80.0 {
                let icon = icons::IMAGE_OFF;
                let place = Align2::CENTER_CENTER;
                painter.text(rect.center(), place, icon, style::icon_font(16.0), palette.weak);
                return;
            }
            let font = TextStyle::Small.resolve(ui.style());
            let text = format!("{}\n{error}", icons::IMAGE_OFF);
            let mut job =
                egui::text::LayoutJob::simple(text, font, palette.weak, rect.width() - 32.0);
            job.halign = egui::Align::Center;
            let text = painter.layout_job(job);
            let top = rect.center().y - text.size().y / 2.0;
            painter.galley(pos2(rect.center().x, top), text, palette.weak);
        }
    }
}

fn placeholder(ui: &Ui, rect: Rect, look: Look, palette: &Palette) {
    let fill = palette.button.gamma_multiply(look.opacity);
    ui.painter().rect_filled(rect, look.radius, fill);
}

pub fn paint_texture(ui: &Ui, texture: egui::TextureId, uv: Rect, rect: Rect, look: Look) {
    let uv = Rect::from_center_size(uv.center(), uv.size() / look.zoom);
    let tint = Color32::WHITE.gamma_multiply(look.opacity);
    let shape = RectShape::filled(rect, CornerRadius::same(look.radius), tint);
    ui.painter().add(shape.with_texture(texture, uv));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlaps(plan: &Plan) -> bool {
        let places: Vec<_> = (0..plan.count).map(|index| plan.place(index)).collect();
        places
            .iter()
            .enumerate()
            .any(|(i, a)| places[i + 1..].iter().any(|b| a.shrink(1.0).intersects(b.shrink(1.0))))
    }

    #[test]
    fn everything_has_a_place_of_its_own() {
        for width in [200.0, 500.0, 800.0, 1200.0, 2400.0] {
            for count in [0, 1, 4, 5, 6, 13, 50] {
                for (mosaic, shape) in [(false, WIDE), (true, WIDE), (false, 1.0)] {
                    let plan = Plan::new(width, 235.0, count, mosaic, shape);
                    assert!(!overlaps(&plan), "{width} {count} {mosaic}");
                    for index in 0..count {
                        let place = plan.place(index);
                        assert!(place.left() >= -0.1 && place.right() <= width + 0.1);
                        assert!(place.bottom() <= plan.height() + 0.1);
                        // Asking for that part has to include it.
                        assert!(plan.visible(place.top(), place.bottom()).contains(&index));
                    }
                }
            }
        }
    }

    #[test]
    fn only_a_few_are_visible() {
        let plan = Plan::new(1200.0, 235.0, 10_000, true, WIDE);
        assert!(plan.visible(50_000.0, 50_800.0).len() < 40);
    }

    #[test]
    fn thumbnails_are_sharp_enough() {
        assert_eq!(best_width(320, 1.0), 320);
        assert_eq!(best_width(320, 1.25), 480);
        assert_eq!(best_width(480, 2.0), 640);
    }
}

//! The glow behind everything, which has the colours of the wallpaper.

use super::pictures::{self, Origin, Picture, Pictures, GLOW};
use super::style;
use egui::{
    pos2, Color32, Context, Id, Mesh, Painter, Pos2, Rect, TextureHandle, TextureId,
    TextureOptions, Ui,
};

/// How long it takes to change into another one, in seconds.
const FADE: f32 = 0.7;

#[derive(Default)]
pub struct Backdrop {
    /// For when there is no wallpaper.
    aurora: Option<TextureHandle>,
    shown: Layer,
    before: Option<Layer>,
    since: f64,
    accents: (Option<Color32>, Option<Color32>),
    tinted: Option<Option<Color32>>,
}

/// The glow of a wallpaper, or the one for when there is none.
#[derive(Default)]
struct Layer(Option<(Origin, TextureId)>);

/// How strong the glow is at the top and at the bottom of an area.
pub struct Strength(pub f32, pub f32);

impl Backdrop {
    /// Changes to the glow of another picture, as soon as that has loaded.
    pub fn update(&mut self, context: &Context, pictures: &mut Pictures, wanted: Option<Origin>) {
        let time = context.input(|input| input.time);
        match wanted {
            Some(wanted) => {
                let is_shown = self.shown.0.as_ref().is_some_and(|(o, _)| o.key() == wanted.key());
                if let Picture::Ready(texture, _) = pictures.get(&wanted, GLOW) {
                    let texture = texture.id();
                    if !is_shown {
                        self.change(time, Layer(Some((wanted.clone(), texture))));
                        self.accents.1 = pictures.accent(&wanted).flatten();
                    }
                }
            }
            None if self.shown.0.is_some() => {
                self.change(time, Layer(None));
                self.accents.1 = None;
            }
            None => {}
        }
        // Whatever is visible must not be thrown away, and may have been.
        for layer in std::iter::once(&mut self.shown).chain(&mut self.before) {
            if let Some((origin, id)) = &mut layer.0 {
                match pictures.get(origin, GLOW) {
                    Picture::Ready(texture, _) => *id = texture.id(),
                    _ => layer.0 = None,
                }
            }
        }
        self.aurora.get_or_insert_with(|| {
            context.load_texture("aurora", pictures::aurora(), TextureOptions::LINEAR)
        });

        let progress = self.progress(time);
        if progress < 1.0 {
            context.request_repaint();
        } else {
            self.before = None;
        }
        let neutral = |accent: Option<Color32>| accent.unwrap_or(Color32::from_gray(222));
        let accent = match self.accents {
            (None, None) => None,
            (from, to) if progress < 1.0 => Some(style::mix(neutral(from), neutral(to), progress)),
            (_, to) => to,
        };
        if self.tinted != Some(accent) {
            self.tinted = Some(accent);
            style::tint(context, accent);
        }
    }

    fn change(&mut self, time: f64, to: Layer) {
        self.before = Some(std::mem::replace(&mut self.shown, to));
        self.accents.0 = self.accents.1;
        self.since = time;
    }

    fn progress(&self, time: f64) -> f32 {
        let linear = ((time - self.since) as f32 / FADE).clamp(0.0, 1.0);
        if self.since == 0.0 {
            return 1.0;
        }
        egui::emath::easing::cubic_out(linear)
    }

    pub fn paint(&self, ui: &Ui, painter: &Painter, rect: Rect, Strength(top, bottom): Strength) {
        let progress = self.progress(ui.input(|input| input.time));
        // The texture has one half for each theme, which must not run into each other.
        let half = if ui.visuals().dark_mode { 0.0 } else { 0.5 };
        let part = half + 0.01..=half + 0.49;
        // Added up, both together are as strong as one.
        let before = self.before.as_ref().map(|layer| (layer, 1.0));
        for (layer, share) in before.into_iter().chain([(&self.shown, progress)]) {
            let own = self.aurora.as_ref().map(TextureHandle::id);
            if let Some(texture) = layer.0.as_ref().map(|(_, texture)| *texture).or(own) {
                let strength = (top * share, bottom * share);
                painter.add(gradient(texture, part.clone(), rect, strength));
            }
        }
    }
}

/// A picture that gets more or less transparent towards the bottom.
fn gradient(
    texture: TextureId,
    part: std::ops::RangeInclusive<f32>,
    rect: Rect,
    (top, bottom): (f32, f32),
) -> Mesh {
    const ROWS: u32 = 12;
    let mut mesh = Mesh::with_texture(texture);
    for row in 0..=ROWS {
        let at = row as f32 / ROWS as f32;
        // Fades away softly instead of in a straight line.
        let amount = egui::lerp(top..=bottom, at * at * (3.0 - 2.0 * at));
        let color = Color32::WHITE.gamma_multiply(amount);
        let y = egui::lerp(rect.y_range(), at);
        let v = egui::lerp(part.clone(), at);
        for (x, u) in [(rect.left(), 0.0), (rect.right(), 1.0)] {
            mesh.vertices.push(vertex(pos2(x, y), pos2(u, v), color));
        }
        if row < ROWS {
            let i = row * 2;
            mesh.add_triangle(i, i + 1, i + 2);
            mesh.add_triangle(i + 1, i + 2, i + 3);
        }
    }
    mesh
}

fn vertex(pos: Pos2, uv: Pos2, color: Color32) -> egui::epaint::Vertex {
    egui::epaint::Vertex { pos, uv, color }
}

/// Darkens an area towards the bottom, so that text can be read there.
pub fn shade(painter: &Painter, rect: Rect, radius: u8, strength: f32) {
    // The rounded corners at the bottom are cut out of a texture's edge.
    let id = Id::new("shade");
    let texture = painter.ctx().data(|data| data.get_temp::<egui::TextureHandle>(id));
    let texture = texture.unwrap_or_else(|| {
        let shades = (0..32).map(|y| {
            let at = y as f32 / 31.0;
            Color32::from_black_alpha((at * at * 230.0) as u8)
        });
        let picture = egui::ColorImage::new([1, 32], shades.collect());
        let texture = painter.ctx().load_texture("shade", picture, egui::TextureOptions::LINEAR);
        painter.ctx().data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    let radius = egui::CornerRadius { nw: 0, ne: 0, sw: radius, se: radius };
    let uv = Rect::from_min_max(pos2(0.0, 0.02), pos2(1.0, 0.98));
    let shape =
        egui::epaint::RectShape::filled(rect, radius, Color32::WHITE.gamma_multiply(strength));
    painter.add(shape.with_texture(texture.id(), uv));
}

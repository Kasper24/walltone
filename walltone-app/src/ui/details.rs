//! What can be done with a wallpaper, and the controls for how it looks.

use super::pictures::Origin;
use super::slider::Slider;
use super::style::{self, choice, palette, row};
use super::{icons, App, Selection};
use crate::api;
use crate::engine::Clamping;
use crate::events::Event;
use crate::library::{Kind, Wallpaper};
use crate::theme::color::Color;
use crate::theme::{Family, Theme};
use egui::{vec2, Color32, Rect, Sense, Stroke, StrokeKind, Ui};
use std::path::{Path, PathBuf};
use walltone_protocol::{Easing, Effect, OutputStatus, Transition, TransitionKind};

#[derive(Default)]
pub struct ThemeState {
    /// Which picture it is of.
    key: String,
    pub theme: Option<Result<Theme, String>>,
    pub family: Option<Family>,
    pub light: bool,
    pub writing: bool,
}

/// What to do once a download is complete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    Nothing,
    Show,
}

pub struct Download {
    pub item: std::sync::Arc<api::Item>,
    pub progress: Option<f32>,
    pub then: Then,
}

impl Selection {
    pub fn origin(&self) -> Origin {
        match self {
            Self::Local(wallpaper) => Origin::Local(wallpaper.clone()),
            Self::Online(item) => Origin::Remote(item.thumbnail.as_str().into()),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Local(wallpaper) => &wallpaper.name,
            Self::Online(item) => &item.name,
        }
    }
}

/// A downloaded wallpaper, or one that still can be.
pub fn from_item(item: &api::Item, path: &Path) -> Result<Wallpaper, String> {
    let mut wallpaper = match item.kind {
        api::Kind::Workshop if path.is_dir() => Wallpaper::from_project(path)?,
        _ => Wallpaper::from_file(path),
    };
    wallpaper.kind = match item.kind {
        api::Kind::Image => Kind::Image,
        api::Kind::Video => Kind::Video,
        api::Kind::Workshop => Kind::Project,
    };
    wallpaper.id.clone_from(&item.id);
    wallpaper.name.clone_from(&item.name);
    Ok(wallpaper)
}

impl App {
    /// The Show button: right away, or after downloading it.
    pub fn show_wallpaper(&mut self, selection: &Selection) {
        match selection {
            Selection::Local(wallpaper) => {
                let wallpaper = wallpaper.as_ref().clone();
                self.show_local(wallpaper);
            }
            Selection::Online(item) => self.download(item, Then::Show),
        }
    }

    pub fn show_local(&mut self, wallpaper: Wallpaper) {
        self.showing = true;
        self.settings.desktop.transition = self.look.transition.clone();
        let (look, settings) = (self.look.clone(), self.settings.clone());
        self.jobs.run(move |_| Event::Shown(crate::apply::show(&wallpaper, &look, &settings)));
    }

    pub fn download(&mut self, item: &std::sync::Arc<api::Item>, then: Then) {
        if self.downloads.contains_key(&item.id) {
            return;
        }
        if item.kind == api::Kind::Workshop {
            let folder = crate::paths::downloads()
                .join("steamapps/workshop/content")
                .join(api::APP_ID)
                .join(&item.id);
            if folder.join("project.json").is_file() {
                return self.downloaded(item, folder, then);
            }
            self.steam = Some((item.clone(), then));
            return;
        }
        self.start_download(item, then, {
            let http = self.http.clone();
            move |item, progress| {
                http.download(item, &crate::paths::downloads(), |received, expected| {
                    progress(expected.map(|all| received as f32 / all.max(1) as f32));
                })
            }
        });
    }

    pub fn start_download(
        &mut self,
        item: &std::sync::Arc<api::Item>,
        then: Then,
        work: impl FnOnce(&api::Item, &mut dyn FnMut(Option<f32>)) -> Result<PathBuf, String>
            + Send
            + 'static,
    ) {
        let download = Download { item: item.clone(), progress: None, then };
        self.downloads.insert(item.id.clone(), download);
        let item = item.clone();
        self.jobs.run(move |jobs| {
            let mut last = 0.0;
            let result = work(&item, &mut |progress: Option<f32>| {
                // Whole percents are plenty.
                if progress.is_some_and(|progress| progress - last >= 0.01) {
                    last = progress.unwrap_or(0.0);
                    jobs.send(Event::Progress(item.id.clone(), progress));
                }
            });
            Event::Downloaded(item.id.clone(), result)
        });
    }

    pub fn downloaded(&mut self, item: &api::Item, path: PathBuf, then: Then) {
        match (from_item(item, &path), then) {
            (Ok(wallpaper), Then::Show) => self.show_local(wallpaper),
            (Ok(_), Then::Nothing) => {
                self.toast(false, format!("Saved to {}", path.display()));
            }
            (Err(error), _) => self.toast(true, error),
        }
    }

    /// Starts making a theme from a picture, unless that has been done.
    pub fn need_theme(&mut self, selection: &Selection) {
        let key = selection.origin().key();
        if self.theme.key == key {
            return;
        }
        self.theme.key.clone_from(&key);
        self.theme.theme = None;
        let settings = self.settings.theme_generation.clone();
        let (origin, http) = (selection.origin(), self.http.clone());
        self.jobs.run(move |_| {
            let picture = origin.load(&http, &crate::paths::thumbnails());
            let theme = picture.and_then(|picture| {
                crate::theme::generate(&super::pictures::shrink(picture, 640), &settings)
            });
            Event::Themed(key, theme)
        });
    }

    pub fn write_theme(&mut self, selection: &Selection, theme: Theme) {
        let wallpaper = match selection {
            Selection::Local(wallpaper) => Ok(wallpaper.as_ref().clone()),
            Selection::Online(item) => from_item(item, Path::new(&item.download)),
        };
        let templates = self.settings.theme_output.templates.clone();
        match wallpaper {
            Ok(wallpaper) => {
                self.theme.writing = true;
                self.jobs.run(move |_| {
                    Event::ThemeWritten(crate::apply::write_theme(&wallpaper, &theme, &templates))
                });
            }
            Err(error) => self.toast(true, error),
        }
    }

    pub fn themed(&mut self, key: &str, theme: Result<Theme, String>) {
        if self.theme.key == key {
            self.theme.theme = Some(theme);
        }
    }

    /// After changing how themes are generated.
    pub fn forget_theme(&mut self) {
        self.theme.key.clear();
        self.theme.theme = None;
    }
}

pub fn as_json(theme: &Theme) -> String {
    let mut root = serde_json::Map::new();
    for (name, family) in [("base16", Family::Base16), ("material", Family::Material)] {
        let mut variants = serde_json::Map::new();
        for (variant, dark) in [("dark", true), ("light", false)] {
            let scheme = theme.scheme(family, dark);
            let colors: serde_json::Map<_, _> =
                scheme.iter().map(|(key, c)| ((*key).to_string(), c.hex().into())).collect();
            variants.insert(variant.into(), colors.into());
        }
        root.insert(name.into(), variants.into());
    }
    serde_json::to_string_pretty(&root).unwrap_or_default()
}

/// Shows how the screens are arranged. Click to pick some of them.
/// `picture` draws what the picked ones are going to show.
pub fn screen_map(
    ui: &mut Ui,
    outputs: &[OutputStatus],
    chosen: &mut Vec<String>,
    mut picture: impl FnMut(&Ui, Rect),
) {
    let rect_of = |status: &OutputStatus| {
        let output = &status.output;
        Rect::from_min_size(
            egui::pos2(output.x as f32, output.y as f32),
            vec2(output.width as f32, output.height as f32),
        )
    };
    let all = outputs.iter().map(rect_of).reduce(Rect::union).unwrap_or(Rect::ZERO);
    if all.width() <= 0.0 || all.height() <= 0.0 {
        return;
    }
    let scale = (ui.available_width() / all.width()).min(150.0 / all.height());
    let (area, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), all.height() * scale), Sense::hover());
    let palette = palette(ui);
    let indent = vec2((area.width() - all.width() * scale) / 2.0, 0.0);
    let mut clicked = None;
    for status in outputs {
        let rect = rect_of(status);
        let min = area.min + indent + (rect.min - all.min) * scale;
        let rect = Rect::from_min_size(min, rect.size() * scale).shrink(3.0);
        let id = &status.output.id;
        let selected = chosen.is_empty() || chosen.contains(id);
        let response = ui
            .interact(rect, ui.id().with(("screen", id)), Sense::click())
            .on_hover_text(&status.output.description);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, selected, id)
        });
        ui.painter().rect_filled(rect, 6, palette.button);
        if selected {
            picture(ui, rect);
        }
        // Dark enough for the text on it, and lighter when it can be clicked.
        let hover = style::ease(ui, response.id, response.hovered(), 0.12);
        let shade = if selected { 0.62 - 0.17 * hover } else { 0.25 * hover };
        ui.painter().rect_filled(rect, 6, Color32::BLACK.gamma_multiply(shade));
        let line = if selected { palette.accent } else { palette.line };
        ui.painter().rect_stroke(rect, 6, Stroke::new(2.0_f32, line), StrokeKind::Inside);
        style::focus_ring(ui, &response, rect, 6);
        let color = if selected { Color32::WHITE } else { palette.weak };
        let size = format!("{}×{}", status.output.pixel_width, status.output.pixel_height);
        let width = rect.width() - 8.0;
        let name = style::short_text(ui, id, style::bold_font(12.5), color, width);
        let size = style::short_text(ui, &size, style::font(11.0), color, width);
        let middle = rect.center();
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        painter.galley(middle - vec2(name.size().x / 2.0, name.size().y - 1.0), name, color);
        painter.galley(middle + vec2(-size.size().x / 2.0, 2.0), size, color);
        if response.clicked() {
            clicked = Some(id);
        }
    }
    if let Some(id) = clicked {
        toggle_screen(outputs.iter().map(|status| status.output.id.as_str()), chosen, id);
    }
}

/// An empty selection means all of them, including future ones.
fn toggle_screen<'a>(all: impl Iterator<Item = &'a str>, chosen: &mut Vec<String>, id: &str) {
    if chosen.is_empty() {
        chosen.push(id.into());
        return;
    }
    if chosen.iter().any(|chosen| chosen == id) {
        chosen.retain(|chosen| chosen != id);
    } else {
        chosen.push(id.into());
    }
    if all.into_iter().all(|id| chosen.iter().any(|chosen| chosen == id)) {
        chosen.clear();
    }
}

/// Everything about a transition but its kind.
pub fn transition_controls(ui: &mut Ui, transition: &mut Transition) {
    if transition.kind == TransitionKind::Cut {
        return;
    }
    row(ui, "Duration", |ui| {
        let mut seconds = transition.duration_ms as f64 / 1000.0;
        if ui.add(Slider::new(&mut seconds, 0.1..=5.0).step_by(0.1).suffix(" s")).changed() {
            transition.duration_ms = (seconds * 1000.0).round() as u64;
        }
    });
    row(ui, "Easing", |ui| {
        let all = [Easing::Linear, Easing::EaseIn, Easing::EaseOut, Easing::EaseInOut];
        choice(ui, "easing", &mut transition.easing, &all, |easing| match easing {
            Easing::Linear => "Steady".into(),
            Easing::EaseIn => "Slow start".into(),
            Easing::EaseOut => "Slow end".into(),
            Easing::EaseInOut => "Slow start and end".into(),
        });
    });
    if matches!(
        transition.kind,
        TransitionKind::Wipe
            | TransitionKind::Slide
            | TransitionKind::Wave
            | TransitionKind::Blinds
    ) {
        row(ui, "Direction", |ui| {
            ui.add(Slider::new(&mut transition.angle, 0.0..=360.0).step_by(15.0).suffix("°"));
        });
    }
}

/// An effect with one amount, its range, and the amount at which it does nothing.
struct Knob {
    name: &'static str,
    range: std::ops::RangeInclusive<f32>,
    neutral: f32,
    get: fn(&Effect) -> Option<f32>,
    make: fn(f32) -> Effect,
}

macro_rules! knob {
    ($name:literal, $variant:ident { $field:ident }, $range:expr, $neutral:literal) => {
        Knob {
            name: $name,
            range: $range,
            neutral: $neutral,
            get: |effect| match effect {
                Effect::$variant { $field } => Some(*$field),
                _ => None,
            },
            make: |amount| Effect::$variant { $field: amount },
        }
    };
}

const KNOBS: [Knob; 8] = [
    knob!("Blur", Blur { radius }, 0.0..=60.0, 0.0),
    knob!("Dim", Dim { amount }, 0.0..=1.0, 0.0),
    knob!("Brightness", Brightness { amount }, 0.0..=2.0, 1.0),
    knob!("Contrast", Contrast { amount }, 0.0..=2.0, 1.0),
    knob!("Saturation", Saturation { amount }, 0.0..=2.0, 1.0),
    knob!("Sepia", Sepia { amount }, 0.0..=1.0, 0.0),
    knob!("Vignette", Vignette { amount }, 0.0..=1.0, 0.0),
    knob!("Grain", Grain { amount }, 0.0..=1.0, 0.0),
];

pub fn effect_controls(ui: &mut Ui, effects: &mut Vec<Effect>) {
    for knob in &KNOBS {
        let position = effects.iter().position(|effect| (knob.get)(effect).is_some());
        let mut amount = position.and_then(|i| (knob.get)(&effects[i])).unwrap_or(knob.neutral);
        row(ui, knob.name, |ui| {
            let decimals = usize::from(*knob.range.end() <= 2.0) * 2;
            let slider = Slider::new(&mut amount, knob.range.clone()).decimals(decimals);
            if !ui.add(slider).changed() {
                return;
            }
            let unused = (amount - knob.neutral).abs() < 0.005;
            match position {
                Some(i) if unused => drop(effects.remove(i)),
                Some(i) => effects[i] = (knob.make)(amount),
                None if !unused => effects.push((knob.make)(amount)),
                None => {}
            }
        });
    }
    let position = effects.iter().position(|effect| matches!(effect, Effect::Tint { .. }));
    let (mut color, mut amount) = match position.map(|i| &effects[i]) {
        Some(Effect::Tint { color, amount }) => (color.clone(), *amount),
        _ => ("#4060a0".into(), 0.0),
    };
    let before = (color.clone(), amount);
    row(ui, "Tint", |ui| {
        ui.add(Slider::new(&mut amount, 0.0..=1.0).decimals(2));
    });
    if amount > 0.0 {
        row(ui, "Tint color", |ui| color_field(ui, "tint", &mut color));
    }
    if (&color, amount) != (&before.0, before.1) {
        effects.retain(|effect| !matches!(effect, Effect::Tint { .. }));
        if amount > 0.0 {
            effects.push(Effect::Tint { color, amount });
        }
    }
    ui.add_space(4.0);
    if style::button(ui, !effects.is_empty(), icons::ROTATE_CCW, "Remove all effects", None)
        .clicked()
    {
        effects.clear();
    }
}

pub fn engine_controls(ui: &mut Ui, options: &mut crate::engine::Options) {
    let mut on = !options.silent;
    style::switch(ui, &mut on, "Play the sound of the scene");
    options.silent = !on;
    if !options.silent {
        row(ui, "Volume", |ui| ui.add(Slider::new(&mut options.volume, 0..=100).suffix(" %")));
    }
    row(ui, "Frame rate", |ui| ui.add(Slider::new(&mut options.fps, 5..=144)));
    egui::CollapsingHeader::new("More").id_salt("engine").show(ui, |ui| {
        row(ui, "Edges", |ui| {
            choice(ui, "clamping", &mut options.clamping, &Clamping::ALL, |c| {
                style::title(c.name())
            });
        });
        for (value, text) in [
            (&mut options.no_automute, "Keep the sound on when other programs play some"),
            (&mut options.no_audio_processing, "Do not react to music"),
            (&mut options.disable_mouse, "Ignore the mouse"),
            (&mut options.disable_parallax, "No parallax"),
            (&mut options.no_fullscreen_pause, "Keep running behind fullscreen windows"),
        ] {
            style::switch(ui, value, text);
        }
    });
}

/// A colour as text and as a picker.
pub fn color_field(ui: &mut Ui, id: &str, hex: &mut String) {
    let color = Color::parse(hex).unwrap_or(Color::new(0, 0, 0));
    let mut bytes = color.to_bytes();
    if ui.color_edit_button_srgb(&mut bytes).changed() {
        *hex = Color::new(bytes[0], bytes[1], bytes[2]).hex();
    }
    // Half-typed text is not a colour yet, so it is kept to the side.
    let id = ui.id().with(id);
    let mut text = ui.data(|data| data.get_temp::<String>(id)).unwrap_or_else(|| hex.clone());
    let edit = egui::TextEdit::singleline(&mut text)
        .desired_width(80.0)
        .margin(vec2(8.0, 8.0))
        .id(id.with("edit"));
    let response = ui.add(edit.font(egui::TextStyle::Monospace));
    if response.changed() {
        if let Some(color) = Color::parse(&text).filter(|_| text.starts_with('#')) {
            *hex = color.hex();
        }
    }
    ui.data_mut(|data| {
        if response.has_focus() {
            data.insert_temp(id, text);
        } else {
            data.remove::<String>(id);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picking_screens() {
        let all = ["A", "B", "C"];
        let mut chosen = Vec::new();
        let mut click = |id: &str| {
            toggle_screen(all.into_iter(), &mut chosen, id);
            chosen.join("")
        };
        assert_eq!(click("B"), "B");
        assert_eq!(click("A"), "BA");
        assert_eq!(click("B"), "A");
        assert_eq!(click("A"), "");
        assert_eq!(click("C"), "C");
        assert_eq!(click("A"), "CA");
        assert_eq!(click("B"), "");
    }

    #[test]
    fn every_knob_reads_what_it_makes() {
        for knob in &KNOBS {
            assert_eq!((knob.get)(&(knob.make)(0.5)), Some(0.5), "{}", knob.name);
            assert!(knob.range.contains(&knob.neutral));
        }
    }
}

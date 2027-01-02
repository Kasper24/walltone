//! One wallpaper in all its glory, with everything that can be done with it.

use super::backdrop::Strength;
use super::details::{self, ThemeState, Then};
use super::discover::thousands;
use super::grid::{self, Look as Paint};
use super::pictures::{self, Origin};
use super::slider::Slider;
use super::style::{self, palette, row};
use super::transitions::{self, Frame};
use super::{icons, App, Page, Selection};
use crate::api::{self, Http};
use crate::events::Event;
use crate::library::{Kind, Wallpaper};
use crate::theme::color::Color;
use crate::theme::{Family, Scheme};
use egui::{
    pos2, vec2, Align2, Color32, ColorImage, Context, CornerRadius, Id, Key, Modifiers, Order,
    Rect, RichText, Sense, Shadow, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
    WidgetInfo, WidgetType,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use walltone_protocol::{
    Client, Effect, Preview, Properties, Request, Scaling, Source, Transition, TransitionKind,
};

/// Nobody has to see more than this in a window.
const SHARP_WIDTH: u32 = 1600;
const LARGEST_DOWNLOAD: u64 = 60 << 20;
const CORNER: u8 = 18;
/// How long a button says that it has worked.
const CONFIRMATION: Duration = Duration::from_millis(2200);
const MARGIN: f32 = 26.0;
/// Sizes of the pictures that transitions are played with. The large one has the
/// shape of the screen.
const STAGE_WIDTH: u32 = 448;
const TILE: (u32, u32) = (128, 72);
/// How much small previews are enlarged at most.
const LARGEST_SCALE: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    /// Only for what comes from the workshop.
    About,
    #[default]
    Colors,
    Screen,
    Motion,
    Effects,
    /// What only this wallpaper has.
    Options,
}

#[derive(Default)]
pub struct Viewer {
    pub open: bool,
    /// Where on the screen the wallpaper came from.
    from: Option<Rect>,
    /// Which one of the page it is.
    index: Option<usize>,
    tab: Tab,
    sharp: Sharp,
    /// More about the wallpaper with this key.
    facts: Option<(String, String)>,
    mixer: Option<Mixer>,
    /// What the mixer is for, or is going to be.
    mixing: String,
    /// When a transition started to play.
    played: Option<f64>,
    stage: Option<TextureHandle>,
}

impl Viewer {
    /// The one that is missing from the page while it is shown here.
    pub fn away(&self) -> Option<usize> {
        self.index
    }

    /// Closes without flying anywhere, because there is nothing to go back to.
    pub fn leave(&mut self) {
        self.open = false;
        self.from = None;
        self.index = None;
    }

    /// Where it goes when it is closed.
    pub fn set_home(&mut self, home: Option<Rect>) {
        if self.index.is_some() {
            self.from = home;
        }
    }
}

/// Everything that a sharp picture depends on.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    key: String,
    /// The wallpaper as it is, or the way it would look on a screen.
    exact: Option<Exact>,
}

#[derive(Debug, Clone, PartialEq)]
struct Exact {
    scaling: Scaling,
    effects: Vec<Effect>,
    background: String,
    /// What was changed about a scene.
    own: Properties,
    size: (u32, u32),
}

pub struct Rendered {
    picture: ColorImage,
    /// How large the file is, if it is one.
    facts: Option<String>,
}

#[derive(Default)]
struct Sharp {
    /// What was asked for last, and since when nothing about it has changed.
    wanted: Option<(Ask, f64)>,
    running: bool,
    failed: Option<Ask>,
    shown: Option<(Ask, TextureHandle, f64)>,
}

/// The wallpaper that is on the screen and the one that is looked at, small
/// enough to mix them by hand.
pub struct Mixer {
    stage: [Frame; 2],
    tile: [Frame; 2],
    tiles: Vec<Option<TextureHandle>>,
}

impl App {
    /// Opens a wallpaper, which flies there from where it was.
    pub fn select(&mut self, selection: Selection, from: Option<Rect>, index: Option<usize>) {
        let is_new = !self.viewer.open;
        if is_new && matches!(&selection, Selection::Online(item) if item.facts.is_some()) {
            self.viewer.tab = Tab::About;
        }
        self.selection = Some(selection);
        self.shown = None;
        self.viewer.from = from;
        self.viewer.index = index;
        self.viewer.open = true;
        self.viewer.played = None;
        // The arrow keys are for this now.
        self.jobs.context.memory_mut(|memory| {
            if let Some(focused) = memory.focused() {
                memory.surrender_focus(focused);
            }
        });
    }

    fn sibling_count(&self) -> usize {
        match self.page {
            Page::Library(kind) => self.shelves.get(&kind).map_or(0, |shelf| shelf.shown().len()),
            Page::Discover(provider) => {
                self.searches.get(&provider).map_or(0, |search| search.items().len())
            }
            _ => 0,
        }
    }

    fn sibling(&self, index: usize) -> Option<Selection> {
        match self.page {
            Page::Library(kind) => {
                self.shelves.get(&kind)?.shown().get(index).cloned().map(Selection::Local)
            }
            Page::Discover(provider) => {
                let item = self.searches.get(&provider)?.items().get(index)?;
                Some(Selection::Online(item.clone()))
            }
            _ => None,
        }
    }

    fn step(&mut self, forwards: bool) {
        let Some(index) = self.viewer.index else { return };
        let next = if forwards { index.checked_add(1) } else { index.checked_sub(1) };
        if let Some((next, selection)) = next.and_then(|next| Some((next, self.sibling(next)?))) {
            self.select(selection, None, Some(next));
        }
        if let Page::Discover(provider) = self.page {
            if index + 8 > self.sibling_count() {
                self.search_more(provider);
            }
        }
    }

    pub fn show_viewer(&mut self, context: &Context) {
        let id = Id::new("viewer");
        let ease = egui::emath::easing::cubic_out;
        let open = self.viewer.open && self.selection.is_some();
        let t = context.animate_bool_with_time_and_easing(id, open, 0.32, ease);
        if t <= 0.0 && !open {
            if self.selection.take().is_some() {
                self.viewer = Viewer { tab: self.viewer.tab, ..Viewer::default() };
                self.recall_look();
            }
            return;
        }
        if open {
            self.viewer_keys(context);
        }
        let Some(selection) = self.selection.clone() else { return };
        self.recall_look();
        self.need_theme(&selection);
        self.need_options(&selection);

        let screen = context.content_rect();
        let area = egui::Area::new(id)
            .order(Order::Middle)
            .fixed_pos(screen.min)
            .constrain(false)
            .fade_in(false)
            .show(context, |ui| {
                ui.set_clip_rect(screen);
                // Nothing below may be clicked or scrolled.
                ui.allocate_rect(screen, Sense::click_and_drag());
                if !open {
                    ui.disable();
                }
                self.viewer_contents(ui, screen, &selection, t);
            });
        if open {
            context.memory_mut(|memory| memory.set_modal_layer(area.response.layer_id));
        }
    }

    fn viewer_keys(&mut self, context: &Context) {
        let busy =
            egui::Popup::is_any_open(context) || self.scan.is_some() || self.naming.is_some();
        if busy {
            return;
        }
        let pressed = |key| context.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        if pressed(Key::Escape) {
            self.viewer.open = false;
        }
        if super::is_typing(context) {
            return;
        }
        if pressed(Key::F) {
            if let Some(Selection::Local(wallpaper)) = &self.selection {
                let key = wallpaper.key();
                self.toggle_favorites(&[key]);
            }
        }
        if context.memory(|memory| memory.focused().is_none()) {
            if pressed(Key::ArrowRight) {
                self.step(true);
            }
            if pressed(Key::ArrowLeft) {
                self.step(false);
            }
            if pressed(Key::Enter) && !self.showing {
                if let Some(selection) = self.selection.clone() {
                    self.show_wallpaper(&selection);
                }
            }
        }
    }

    fn viewer_contents(&mut self, ui: &mut Ui, screen: Rect, selection: &Selection, t: f32) {
        let palette = palette(ui);
        ui.painter().rect_filled(screen, 0, palette.background.gamma_multiply(t));
        let glow = if ui.visuals().dark_mode { (0.46, 0.22) } else { (0.95, 0.60) };
        self.backdrop.paint(ui, ui.painter(), screen, Strength(glow.0 * t, glow.1 * t));

        let panel_width = (screen.width() * 0.42).clamp(300.0, 384.0);
        let panel = Rect::from_min_max(
            pos2(screen.right() - panel_width - MARGIN, screen.top() + MARGIN),
            screen.max - vec2(MARGIN, MARGIN),
        );
        let count = self.sibling_count();
        let strip = if self.viewer.index.is_some() && count > 1 { 84.0 } else { 0.0 };
        let stage = Rect::from_min_max(
            pos2(screen.left() + MARGIN, screen.top() + MARGIN + 66.0),
            pos2(panel.left() - MARGIN, screen.bottom() - MARGIN - strip),
        );

        let shape = self.screen_shape();
        let target = style::contain(vec2(shape.0 as f32, shape.1 as f32), stage);
        let from = self.viewer.from.unwrap_or_else(|| target.scale_from_center(0.9));
        let rect = Rect::from_min_max(from.min.lerp(target.min, t), from.max.lerp(target.max, t));
        // Without a place to come from it just appears.
        let opacity = if self.viewer.from.is_some() { 1.0 } else { t };
        let darkness = if ui.visuals().dark_mode { 130.0 } else { 70.0 };
        let shadow = Shadow {
            offset: [0, 18],
            blur: 60,
            spread: 0,
            color: Color32::from_black_alpha((darkness * t) as u8),
        };
        ui.painter().add(shadow.as_shape(rect, CORNER));
        self.paint_wallpaper(ui, rect, selection, shape, opacity);
        ui.painter().rect_stroke(
            rect,
            CORNER,
            Stroke::new(1.0_f32, palette.line.gamma_multiply(t)),
            StrokeKind::Inside,
        );

        ui.multiply_opacity(t);
        self.viewer_title(ui, stage, selection);
        if strip > 0.0 {
            let strip = Rect::from_min_max(
                pos2(stage.left(), screen.bottom() - MARGIN - strip + 20.0),
                pos2(stage.right(), screen.bottom() - MARGIN),
            );
            self.filmstrip(ui, strip, count);
            self.arrows(ui, target, count);
        }
        let panel = panel.translate(vec2((1.0 - t) * 48.0, 0.0));
        self.viewer_panel(ui, panel, selection);
    }

    /// The shape of the screen that the wallpaper is for.
    fn screen_shape(&self) -> (u32, u32) {
        let outputs = self.status.iter().flat_map(|status| &status.outputs);
        let chosen = |id: &String| self.look.outputs.is_empty() || self.look.outputs.contains(id);
        let mut sizes = outputs
            .filter(|status| chosen(&status.output.id))
            .map(|status| (status.output.pixel_width, status.output.pixel_height));
        sizes.find(|(width, height)| *width > 0 && *height > 0).unwrap_or((1920, 1080))
    }

    fn viewer_title(&mut self, ui: &mut Ui, stage: Rect, selection: &Selection) {
        let mut stage = stage;
        if let Selection::Local(wallpaper) = selection {
            let place = Rect::from_min_max(
                pos2(stage.right() - 78.0, stage.top() - 60.0),
                pos2(stage.right(), stage.top() - 20.0),
            );
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(layout));
            self.viewer_buttons(&mut ui, wallpaper);
            stage.set_right(place.left() - 8.0);
        }
        let place = Rect::from_min_max(
            pos2(stage.left() + 2.0, stage.top() - 64.0),
            pos2(stage.right(), stage.top() - 10.0),
        );
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(place));
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add(egui::Label::new(style::bold(selection.name(), 23.0)).truncate());
        let mut about = about(selection);
        if let Some((key, facts)) = &self.viewer.facts {
            if *key == selection.origin().key() {
                about = format!("{about}, {facts}");
            }
        }
        if !about.is_empty() {
            ui.add(egui::Label::new(RichText::new(about).weak()).truncate());
        }
    }

    fn viewer_buttons(&mut self, ui: &mut Ui, wallpaper: &Arc<Wallpaper>) {
        let all = std::slice::from_ref(wallpaper);
        let is_favorite = self.is_favorite(&wallpaper.key());
        let more = style::icon_button(ui, icons::ELLIPSIS, "More");
        let menu = self.menu();
        let chosen = egui::Popup::menu(&more).show(|ui| menu.show(ui, all, is_favorite, false));
        if let Some(action) = chosen.and_then(|shown| shown.inner) {
            return self.perform(action, all);
        }
        let (icon, about) = if is_favorite {
            (icons::HEART_FILLED, "Remove from favorites (F)")
        } else {
            (icons::HEART, "Add to favorites (F)")
        };
        if style::icon_button(ui, icon, about).clicked() {
            self.toggle_favorites(&[wallpaper.key()]);
        }
    }

    // ---- the picture ----------------------------------------------------

    fn paint_wallpaper(
        &mut self,
        ui: &Ui,
        rect: Rect,
        selection: &Selection,
        shape: (u32, u32),
        opacity: f32,
    ) {
        let time = ui.input(|input| input.time);
        if self.play(ui, rect, selection, time) {
            return;
        }
        let ask = self.wanted(selection, shape);
        self.need_sharp(ui.ctx(), ask.clone(), selection, time);

        let look = Paint { radius: CORNER, zoom: 1.0, opacity };
        let origin = selection.origin();
        let sharp = self.viewer.sharp.shown.as_ref().filter(|(shown, ..)| shown.key == ask.key);
        let sharp = sharp.map(|(_, texture, since)| (texture.clone(), *since));
        let fade = sharp.as_ref().map_or(0.0, |(_, since)| ((time - since) as f32 / 0.2).min(1.0));
        if fade < 1.0 {
            if fade > 0.0 {
                ui.ctx().request_repaint();
            }
            match self.pictures.best(&origin) {
                _ if is_square(selection) => self.paint_square(ui, rect, &origin, opacity),
                Some(layer) => {
                    let uv = style::cover(layer.size, rect.size());
                    grid::paint_texture(ui, layer.texture, uv, rect, look);
                }
                None => grid::paint_picture(ui, &mut self.pictures, &origin, rect, look),
            }
        }
        if let Some((texture, _)) = sharp {
            let look = Paint { opacity: opacity * fade, ..look };
            let uv = style::cover(texture.size_vec2(), rect.size());
            grid::paint_texture(ui, texture.id(), uv, rect, look);
        }
    }

    /// Previews from the workshop are small squares, and most of them move. Stretched
    /// over a whole screen there would be little left to recognize.
    fn paint_square(&mut self, ui: &Ui, rect: Rect, origin: &Origin, opacity: f32) {
        let around = Paint { radius: CORNER, zoom: 1.0, opacity };
        ui.painter().rect_filled(rect, CORNER, Color32::BLACK.gamma_multiply(opacity));
        if let Some(texture) = self.pictures.glow(origin) {
            // The half that is made for dark backgrounds.
            let uv = Rect::from_min_max(pos2(0.0, 0.01), pos2(1.0, 0.49));
            grid::paint_texture(ui, texture, uv, rect, around);
        }
        // Fills everything as long as it is on its way here from a square.
        let wide = ((rect.aspect_ratio() - 1.0) / 0.5).clamp(0.0, 1.0);
        let inner = rect.shrink(rect.height() * 0.05 * wide);
        let shown = match self.pictures.moving(ui.ctx(), origin) {
            Some(texture) => Some((texture.id(), texture.size_vec2())),
            None => self.pictures.best(origin).map(|layer| (layer.texture, layer.size)),
        };
        let Some((texture, size)) = shown else {
            let place = style::contain(vec2(1.0, 1.0), inner);
            return grid::paint_picture(ui, &mut self.pictures, origin, place, around);
        };
        let place = style::contain(size, inner);
        let most = egui::lerp(place.width()..=(size.x * LARGEST_SCALE).min(place.width()), wide);
        let place = place.scale_from_center(most / place.width());
        let radius = CORNER - (4.0 * wide) as u8;
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        grid::paint_texture(ui, texture, whole, place, Paint { radius, zoom: 1.0, opacity });
    }

    fn wanted(&self, selection: &Selection, size: (u32, u32)) -> Ask {
        let key = selection.origin().key();
        let look = &self.look;
        let source = match selection {
            Selection::Local(wallpaper) => wallpaper.source_with(&look.own),
            Selection::Online(item) => (item.kind == api::Kind::Image)
                .then(|| Source::Image { path: item.download.clone() }),
        };
        // Only the daemon can do that. It is not started for this, because
        // that would also bring back what it was showing the last time.
        let is_plain = look.scaling == Scaling::Fill && look.effects.is_empty();
        let is_drawn = matches!(source, Some(Source::Shader { .. } | Source::Scene { .. }));
        let exact = source.is_some() && self.status.is_some() && (!is_plain || is_drawn);
        let exact = exact.then(|| Exact {
            scaling: look.scaling,
            effects: look.effects.clone(),
            background: look.background.clone(),
            own: look.own.clone(),
            size,
        });
        Ask { key, exact }
    }

    fn need_sharp(&mut self, context: &Context, ask: Ask, selection: &Selection, time: f64) {
        let sharp = &mut self.viewer.sharp;
        if sharp.wanted.as_ref().is_none_or(|(wanted, _)| *wanted != ask) {
            sharp.wanted = Some((ask.clone(), time));
        }
        let known = sharp.shown.as_ref().is_some_and(|(shown, ..)| *shown == ask);
        if known || sharp.running || sharp.failed.as_ref() == Some(&ask) {
            return;
        }
        // Wait for sliders to rest for a moment, and for the flight to end.
        let first = sharp.shown.as_ref().is_none_or(|(shown, ..)| shown.key != ask.key);
        let pause = if first { 0.3 } else { 0.06 };
        let rested = sharp.wanted.as_ref().map_or(0.0, |(_, since)| time - since);
        if rested < pause {
            let rest = Duration::from_secs_f64(pause - rested);
            return context.request_repaint_after(rest);
        }
        sharp.running = true;
        let (selection, http) = (selection.clone(), self.http.clone());
        self.jobs.run(move |_| {
            let result = render(&ask, &selection, &http);
            let rendered = result.map(|picture| Rendered {
                picture: pictures::to_egui(&picture),
                facts: facts(&selection),
            });
            Event::Rendered(ask, rendered)
        });
    }

    pub fn rendered(&mut self, ask: Ask, result: Result<Rendered, String>) {
        let sharp = &mut self.viewer.sharp;
        sharp.running = false;
        if self.selection.as_ref().is_none_or(|selection| selection.origin().key() != ask.key) {
            return;
        }
        match result {
            Ok(Rendered { picture, facts }) => {
                self.viewer.facts = facts.map(|facts| (ask.key.clone(), facts));
                let context = &self.jobs.context;
                // Only fades in the first time, or sliders would make it flicker.
                let again = sharp.shown.as_ref().filter(|(shown, ..)| shown.key == ask.key);
                let time = context.input(|input| input.time);
                let since = again.map_or(time, |(.., since)| *since);
                let texture = context.load_texture("sharp", picture, TextureOptions::LINEAR);
                sharp.shown = Some((ask, texture, since));
            }
            // The thumbnail has to do.
            Err(_) => sharp.failed = Some(ask),
        }
    }

    // ---- transitions ----------------------------------------------------

    fn need_mixer(&mut self, selection: &Selection) {
        let now = self.current.clone().map(Origin::Local);
        let next = selection.origin();
        // Changing something into itself does not show much.
        let now = now.filter(|now| now.key() != next.key());
        let (width, height) = self.screen_shape();
        let stage = (STAGE_WIDTH, (STAGE_WIDTH * height / width).clamp(120, 900));
        let before = now.as_ref().map_or(String::new(), Origin::key);
        let key = format!("{before}\n{}\n{stage:?}", next.key());
        if self.viewer.mixing == key {
            return;
        }
        self.viewer.mixing.clone_from(&key);
        self.viewer.mixer = None;
        let http = self.http.clone();
        self.jobs.run(move |_| {
            let folder = crate::paths::thumbnails();
            let load = |origin: &Origin| origin.load(&http, &folder);
            let frame = |picture: Option<&image::RgbaImage>, (width, height): (u32, u32)| {
                picture.map_or_else(
                    || Frame::plain(Color32::from_gray(26), width, height),
                    |picture| Frame::new(picture, width, height),
                )
            };
            let before = now.and_then(|now| load(&now).ok());
            let mixer = load(&next).map(|after| {
                let both = |size| [frame(before.as_ref(), size), frame(Some(&after), size)];
                let (stage, tile) = (both(stage), both(TILE));
                Box::new(Mixer { stage, tile, tiles: vec![None; TransitionKind::ALL.len()] })
            });
            Event::Mixed(key, mixer)
        });
    }

    pub fn mixed(&mut self, key: &str, mixer: Result<Box<Mixer>, String>) {
        if self.viewer.mixing == key {
            self.viewer.mixer = mixer.ok().map(|mixer| *mixer);
        }
    }

    /// Plays the chosen transition instead of the picture.
    fn play(&mut self, ui: &Ui, rect: Rect, selection: &Selection, time: f64) -> bool {
        let Some(started) = self.viewer.played else { return false };
        self.need_mixer(selection);
        let Some(mixer) = &self.viewer.mixer else { return false };
        let how = concrete(&self.look.transition, started);
        let seconds = (time - started) as f32;
        let length = match how.kind {
            TransitionKind::Cut => 0.8,
            _ => how.duration_ms as f32 / 1000.0,
        };
        if seconds > length {
            self.viewer.played = None;
            return false;
        }
        let progress = how.easing.apply(seconds / length);
        let [before, after] = &mixer.stage;
        let picture = transitions::draw(before, after, &how, progress);
        let options = TextureOptions::LINEAR;
        let texture = match &mut self.viewer.stage {
            Some(texture) => {
                texture.set(picture, options);
                texture
            }
            none => none.insert(ui.ctx().load_texture("stage", picture, options)),
        };
        let uv = style::cover(texture.size_vec2(), rect.size());
        grid::paint_texture(ui, texture.id(), uv, rect, Paint::rounded(CORNER));
        ui.ctx().request_repaint();
        true
    }

    fn motion(&mut self, ui: &mut Ui, selection: &Selection) {
        self.need_mixer(selection);
        let time = ui.input(|input| input.time);
        let columns = 4;
        let gap = 8.0;
        let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
        let size = vec2(width, (width * 0.5625).round() + 20.0);
        let palette = palette(ui);
        let mut chosen = None;
        egui::Grid::new("transitions").spacing(vec2(gap, 6.0)).show(ui, |ui| {
            for (index, kind) in TransitionKind::ALL.into_iter().enumerate() {
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                let selected = self.look.transition.kind == kind;
                let name = style::title(kind.name());
                response.widget_info(|| {
                    WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, &name)
                });
                let picture = rect.with_max_y(rect.bottom() - 20.0);
                ui.painter().rect_filled(picture, 9, palette.button);
                if let Some(mixer) = &mut self.viewer.mixer {
                    let hovered = response.hovered();
                    if let Some(texture) = mixer.tile(ui, index, kind, hovered.then_some(time)) {
                        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                        grid::paint_texture(ui, texture, uv, picture, Paint::rounded(9));
                    }
                }
                if kind == TransitionKind::Random {
                    ui.painter().rect_filled(picture, 9, Color32::from_black_alpha(130));
                    let place = Align2::CENTER_CENTER;
                    let font = style::icon_font(20.0);
                    ui.painter().text(picture.center(), place, icons::DICES, font, Color32::WHITE);
                }
                if selected {
                    let ring = Stroke::new(2.0_f32, palette.accent);
                    ui.painter().rect_stroke(picture, 9, ring, StrokeKind::Outside);
                }
                style::focus_ring(ui, &response, picture, 9);
                let color = if selected { palette.text } else { palette.weak };
                let name = style::short_text(ui, &name, style::font(11.5), color, width);
                let place = Align2::CENTER_BOTTOM.align_size_within_rect(name.size(), rect);
                ui.painter().galley(place.min, name, color);
                if response.clicked() {
                    chosen = Some(kind);
                }
                if (index + 1) % columns == 0 {
                    ui.end_row();
                }
            }
        });
        if let Some(kind) = chosen {
            self.look.transition.kind = kind;
            self.viewer.played = Some(time);
        }
        ui.add_space(6.0);
        details::transition_controls(ui, &mut self.look.transition);
        ui.add_space(4.0);
        if style::button(ui, true, icons::PLAY, "Play", None).clicked() {
            self.viewer.played = Some(time);
        }
    }

    // ---- around the picture ---------------------------------------------

    fn arrows(&mut self, ui: &Ui, picture: Rect, count: usize) {
        let Some(index) = self.viewer.index else { return };
        let hovered = ui.rect_contains_pointer(picture.expand(12.0));
        if !hovered {
            return;
        }
        let button = |x: f32| Rect::from_center_size(pos2(x, picture.center().y), vec2(42.0, 42.0));
        let id = ui.id();
        if index > 0 {
            let rect = button(picture.left() + 34.0);
            let icon = icons::CHEVRON_LEFT;
            if style::icon_button_at(ui, rect, id.with("previous"), icon, "Previous (←)").clicked()
            {
                self.step(false);
            }
        }
        if index + 1 < count {
            let rect = button(picture.right() - 34.0);
            let icon = icons::CHEVRON_RIGHT;
            if style::icon_button_at(ui, rect, id.with("next"), icon, "Next (→)").clicked() {
                self.step(true);
            }
        }
    }

    fn filmstrip(&mut self, ui: &mut Ui, area: Rect, count: usize) {
        let Some(current) = self.viewer.index else { return };
        let size = vec2(area.height() * 1.6, area.height());
        let step = size.x + 8.0;
        let id = ui.id().with("strip");
        let position = ui.ctx().animate_value_with_time(id, current as f32, 0.22);
        let reach = (area.width() / step / 2.0).ceil() as usize + 1;
        let middle = position.round() as usize;
        let palette = palette(ui);
        let mut clicked = None;
        let strip = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let mut strip = strip;
        strip.set_clip_rect(area.expand(3.0));
        for index in middle.saturating_sub(reach)..(middle + reach + 1).min(count) {
            let Some(selection) = self.sibling(index) else { continue };
            let x = area.center().x + (index as f32 - position) * step;
            let rect = Rect::from_center_size(pos2(x, area.center().y), size);
            // Fades away towards both ends.
            let edge = (rect.left() - area.left()).min(area.right() - rect.right());
            let opacity = ((edge + size.x) / size.x).clamp(0.0, 1.0);
            let response = strip.interact(rect, id.with(index), Sense::click());
            response.widget_info(|| {
                WidgetInfo::labeled(WidgetType::Button, true, format!("Go to {}", selection.name()))
            });
            let near = style::ease(ui, response.id, response.hovered() || index == current, 0.15);
            let look = Paint { radius: 9, zoom: 1.0, opacity: opacity * (0.45 + 0.55 * near) };
            grid::paint_picture(&strip, &mut self.pictures, &selection.origin(), rect, look);
            if index == current {
                let ring = Stroke::new(2.0_f32, palette.accent);
                strip.painter().rect_stroke(rect, 9, ring, StrokeKind::Inside);
            }
            style::focus_ring(&strip, &response, rect, 9);
            if response.clicked() {
                clicked = Some((index, selection));
            }
        }
        if let Some((index, selection)) = clicked {
            self.select(selection, None, Some(index));
        }
        if let Page::Discover(provider) = self.page {
            if current + 8 > count {
                self.search_more(provider);
            }
        }
    }

    // ---- the panel ------------------------------------------------------

    fn viewer_panel(&mut self, ui: &mut Ui, panel: Rect, selection: &Selection) {
        let shape = style::glass(ui).paint(panel);
        ui.painter().add(shape);
        let inner = panel.shrink(18.0);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        ui.set_clip_rect(panel.intersect(ui.clip_rect()));

        let mut tabs = vec![(Tab::Colors, "", "Colors"), (Tab::Screen, "", "Screen")];
        if matches!(selection, Selection::Online(item) if item.facts.is_some()) {
            tabs.insert(0, (Tab::About, "", "About"));
        }
        tabs.extend([(Tab::Motion, "", "Motion"), (Tab::Effects, "", "Effects")]);
        if self.has_options(self.viewer.tab == Tab::Options) {
            tabs.push((Tab::Options, "", "Options"));
        }
        if !tabs.iter().any(|(tab, ..)| *tab == self.viewer.tab) {
            self.viewer.tab = tabs[0].0;
        }
        ui.horizontal(|ui| {
            let width = ui.available_width() - 42.0;
            style::segmented(ui, "tabs", &mut self.viewer.tab, &tabs, width);
            if style::icon_button(ui, icons::X, "Close").clicked() {
                self.viewer.open = false;
            }
        });
        ui.add_space(6.0);

        let footer = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 42.0), inner.max);
        let middle = Rect::from_min_max(ui.cursor().min, pos2(inner.right(), footer.top() - 14.0));
        let mut middle = ui.new_child(egui::UiBuilder::new().max_rect(middle));
        let tab = self.viewer.tab;
        egui::ScrollArea::vertical().id_salt(("panel", tab as u8)).auto_shrink(false).show(
            &mut middle,
            |ui| {
                // Keeps clear of the scroll bar.
                ui.set_max_width(inner.width() - 6.0);
                match tab {
                    Tab::About => self.facts(ui, selection),
                    Tab::Colors => self.colors(ui, selection),
                    Tab::Screen => self.screen(ui, selection),
                    Tab::Motion => self.motion(ui, selection),
                    Tab::Options => self.option_controls(ui),
                    Tab::Effects => {
                        details::effect_controls(ui, &mut self.look.effects);
                        if self.status.is_none() && !self.look.effects.is_empty() {
                            ui.weak("They show up here once a wallpaper has been set.");
                        }
                    }
                }
                ui.add_space(8.0);
            },
        );
        let mut footer = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(footer)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        self.actions(&mut footer, selection);
    }

    fn actions(&mut self, ui: &mut Ui, selection: &Selection) {
        let download = match selection {
            Selection::Online(item) => self.downloads.get(&item.id),
            Selection::Local(_) => None,
        };
        if let Some(download) = download {
            let stop = style::icon_button(ui, icons::X, "Stop the download");
            if stop.clicked() {
                download.stop.set();
            }
            let bar = match download.progress {
                Some(progress) => egui::ProgressBar::new(progress).show_percentage(),
                None => egui::ProgressBar::new(0.0).text("Downloading…").animate(true),
            };
            let accent = palette(ui).accent.gamma_multiply(0.6);
            ui.add(bar.desired_height(40.0).corner_radius(CornerRadius::same(12)).fill(accent));
            return;
        }
        match selection {
            Selection::Local(wallpaper) if wallpaper.kind != Kind::Shader => {
                if style::icon_button(ui, icons::FOLDER_OPEN, "Show in folder").clicked() {
                    let path = wallpaper.path.clone();
                    self.jobs.run(move |_| match super::reveal(&path) {
                        Ok(()) => Event::Done,
                        Err(error) => Event::Problem(error),
                    });
                }
            }
            Selection::Local(_) => {}
            Selection::Online(item) => {
                if item.page.starts_with("https://")
                    && style::icon_button(ui, icons::EXTERNAL_LINK, "Open page").clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(&item.page));
                }
                let owned = self.owned(item).is_some();
                if !owned && style::icon_button(ui, icons::DOWNLOAD, "Download").clicked() {
                    self.download(item, Then::Nothing);
                }
            }
        }
        // Often there is nothing else to see of it, with a window all over the screen.
        let just_shown = self.shown.filter(|since| since.elapsed() < CONFIRMATION);
        let (icon, text) = match just_shown {
            _ if self.showing => (icons::WALLPAPER, "Setting…"),
            Some(since) => {
                ui.ctx().request_repaint_after(CONFIRMATION.saturating_sub(since.elapsed()));
                (icons::CHECK, "On your screen")
            }
            None => (icons::WALLPAPER, "Set wallpaper"),
        };
        let width = Some(ui.available_width());
        if is_web(selection) {
            let text = "Web pages cannot be shown yet";
            style::primary_button_sized(ui, false, icons::GLOBE, text, width);
            return;
        }
        if style::primary_button_sized(ui, !self.showing, icon, text, width).clicked() {
            self.show_wallpaper(selection);
        }
    }

    fn facts(&mut self, ui: &mut Ui, selection: &Selection) {
        let Selection::Online(item) = selection else { return };
        if self.owned(item).is_some() {
            let text = format!("{} In your library", icons::CHECK);
            ui.colored_label(palette(ui).accent, text);
        }
        let Some(facts) = &item.facts else { return };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = now.map_or(0, |now| now.as_secs());
        let liked = facts.liked.map(|share| format!("{:.0} %", share * 100.0));
        let some = |value: u64, text: String| (value > 0).then_some(text);
        let rows = [
            ("Subscribers", some(facts.subscribers, thousands(facts.subscribers))),
            ("Liked by", liked),
            ("Size", some(facts.bytes, details::megabytes(facts.bytes))),
            ("Updated", some(facts.updated, details::ago(facts.updated, now))),
        ];
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (label, value) in rows {
                if let Some(value) = value {
                    row(ui, label, |ui| ui.label(value));
                }
            }
        });
        if !facts.about.is_empty() {
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(&facts.about).weak()).wrap());
        }
        let mut wanted = None;
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            // The others are only there for Steam.
            for tag in item.tags.iter().filter(|tag| api::filter_of(tag).is_some()) {
                if ui.button(tag).on_hover_text("Find more like this").clicked() {
                    wanted = Some(tag.clone());
                }
            }
        });
        if let Some(tag) = wanted {
            self.look_for(&tag);
        }
    }

    fn colors(&mut self, ui: &mut Ui, selection: &Selection) {
        let has_templates = !self.settings.theme_output.templates.is_empty();
        let ThemeState { theme, family, light, writing, .. } = &mut self.theme;
        let theme = match theme {
            None => {
                ui.vertical_centered(|ui| {
                    ui.add_space(60.0);
                    ui.spinner();
                });
                return;
            }
            Some(Err(error)) => {
                ui.colored_label(palette(ui).error, error.as_str());
                return;
            }
            Some(Ok(theme)) => theme,
        };
        let family = family.get_or_insert(Family::Base16);
        let mut write = None;
        sample(ui, theme.scheme(*family, !*light), *family);
        ui.horizontal(|ui| {
            let width = ui.available_width() - 8.0;
            let families = [(Family::Base16, "", "Base16"), (Family::Material, "", "Material")];
            style::segmented(ui, "family", family, &families, (width * 0.55).floor());
            let variants = [(false, "", "Dark"), (true, "", "Light")];
            style::segmented(ui, "variant", light, &variants, (width * 0.45).floor());
        });
        ui.add_space(2.0);
        swatches(ui, theme.scheme_mut(*family, !*light));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let text = if *writing { "Applying…" } else { "Apply theme" };
            let ready = has_templates && !*writing;
            let width = Some(ui.available_width() - 42.0);
            let button = style::button(ui, ready, icons::PALETTE, text, width)
                .on_hover_text("Fills in your templates with these colors")
                .on_disabled_hover_text(
                    "Add a template in the settings to use these colors elsewhere",
                );
            if button.clicked() {
                write = Some(theme.clone());
            }
            if style::icon_button(ui, icons::COPY, "Copy as JSON").clicked() {
                ui.ctx().copy_text(details::as_json(theme));
            }
        });
        if let Some(theme) = write {
            self.write_theme(selection, theme);
        }
    }

    fn screen(&mut self, ui: &mut Ui, selection: &Selection) {
        let origin = selection.origin();
        if let Some(status) = &self.status {
            let pictures = &mut self.pictures;
            details::screen_map(ui, &status.outputs, &mut self.look.outputs, |ui, rect| {
                let look = Paint::rounded(6);
                grid::paint_picture(ui, pictures, &origin, rect, look);
            });
            if status.outputs.len() > 1 {
                ui.weak(match self.look.outputs.as_slice() {
                    [] => "On all screens. Click one to only use that.".into(),
                    outputs => format!("Only on {}", outputs.join(", ")),
                });
            }
            ui.add_space(4.0);
        }
        let look = &mut self.look;
        let is_shader = matches!(selection, Selection::Local(w) if w.kind == Kind::Shader);
        if !is_shader {
            row(ui, "Scaling", |ui| {
                style::choice(ui, "scaling", &mut look.scaling, &Scaling::ALL, scaling_name);
            });
            if matches!(look.scaling, Scaling::Fit | Scaling::Center) {
                row(ui, "Background", |ui| {
                    details::color_field(ui, "background", &mut look.background);
                });
            }
        }
        let is_video = is_video(selection);
        if is_video || is_shader || is_scene(selection) {
            row(ui, "Speed", |ui| {
                ui.add(Slider::new(&mut look.speed, 0.25..=2.0).step_by(0.05).suffix("×"));
            });
        }
        if is_video {
            let mut on = !look.mute;
            style::switch(ui, &mut on, "Play the sound of the video");
            look.mute = !on;
        }
    }
}

fn scaling_name(scaling: Scaling) -> String {
    match scaling {
        Scaling::Span => "Span all screens".into(),
        _ => style::title(scaling.name()),
    }
}

fn is_scene(selection: &Selection) -> bool {
    match selection {
        Selection::Local(wallpaper) => wallpaper.is_scene(),
        Selection::Online(item) => {
            item.kind == api::Kind::Workshop && !is_video(selection) && !is_web(selection)
        }
    }
}

fn is_web(selection: &Selection) -> bool {
    match selection {
        Selection::Local(w) => w.project.as_ref().is_some_and(|project| project.kind == "web"),
        Selection::Online(item) => {
            item.kind == api::Kind::Workshop && item.tags.iter().any(|tag| tag == "Web")
        }
    }
}

fn is_video(selection: &Selection) -> bool {
    match selection {
        Selection::Local(w) => matches!(w.source(), Some(Source::Video { .. })),
        Selection::Online(item) => {
            item.kind == api::Kind::Video || item.tags.iter().any(|tag| tag == "Video")
        }
    }
}

/// Whether all there is to see of it is a small preview.
fn is_square(selection: &Selection) -> bool {
    match selection {
        Selection::Local(wallpaper) => wallpaper.kind == Kind::Project,
        Selection::Online(item) => item.kind == api::Kind::Workshop,
    }
}

/// The line below the name.
fn about(selection: &Selection) -> String {
    match selection {
        Selection::Local(wallpaper) => {
            let kind = match (&wallpaper.kind, &wallpaper.project) {
                (_, Some(project)) => return format!("Wallpaper Engine {}", project.kind),
                (Kind::Video, _) => "Video",
                (Kind::Shader, _) => return "Animated, drawn by the graphics card".into(),
                _ => "Image",
            };
            match wallpaper.path.extension() {
                Some(extension) => {
                    format!("{kind}, {}", extension.to_string_lossy().to_uppercase())
                }
                None => kind.into(),
            }
        }
        Selection::Online(item) if item.facts.is_some() => {
            let kinds = ["Scene", "Video", "Web"];
            let kind = kinds.into_iter().find(|kind| item.tags.iter().any(|tag| tag == kind));
            let facts = item.facts.as_ref().map(details::in_short).filter(|f| !f.is_empty());
            kind.map(Into::into).into_iter().chain(facts).collect::<Vec<_>>().join(", ")
        }
        Selection::Online(item) => {
            let size = item.size.map(|(width, height)| format!("{width} × {height}"));
            let author = item.author.as_ref().map(|author| format!("by {author}"));
            size.into_iter().chain(author).collect::<Vec<_>>().join(", ")
        }
    }
}

// ---- pictures -----------------------------------------------------------

/// What only the file itself can tell.
fn facts(selection: &Selection) -> Option<String> {
    let Selection::Local(wallpaper) = selection else { return None };
    if wallpaper.kind != Kind::Image {
        return None;
    }
    let (width, height) = image::image_dimensions(&wallpaper.path).ok()?;
    let bytes = std::fs::metadata(&wallpaper.path).ok()?.len();
    Some(format!("{width} × {height}, {:.1} MB", bytes as f64 / 1e6))
}

/// Works on another thread.
fn render(ask: &Ask, selection: &Selection, http: &Http) -> Result<image::RgbaImage, String> {
    let folder = crate::paths::thumbnails().join("viewer");
    let text = |e: std::io::Error| e.to_string();
    std::fs::create_dir_all(&folder).map_err(text)?;
    let file = match selection {
        Selection::Local(wallpaper) if wallpaper.kind == Kind::Project => {
            match wallpaper.source() {
                Some(Source::Video { path }) => path.into(),
                // Only as it is drawn.
                Some(Source::Scene { .. }) if ask.exact.is_some() => wallpaper.preview.clone(),
                _ => return Err("There is no larger version.".into()),
            }
        }
        Selection::Local(wallpaper) => wallpaper.preview.clone(),
        Selection::Online(item) if item.kind == api::Kind::Image => online(item, &folder, http)?,
        // Their previews are all there is.
        Selection::Online(_) => return Err("There is no larger version.".into()),
    };
    let result = folder.join(format!("{}.png", std::process::id()));
    let made = match &ask.exact {
        None => crate::thumbnails::create(&file, &result.with_extension("jpeg"), SHARP_WIDTH)
            .map(|()| result.with_extension("jpeg")),
        Some(exact) => exactly(exact, selection, file, &result).map(|()| result),
    }?;
    let bytes = std::fs::read(&made).map_err(text);
    let _ = std::fs::remove_file(&made);
    Ok(pictures::shrink(pictures::decode(&bytes?)?, SHARP_WIDTH))
}

/// Has the daemon draw it, which is the only one that knows all the effects.
fn exactly(exact: &Exact, selection: &Selection, file: PathBuf, to: &Path) -> Result<(), String> {
    let source = match selection {
        Selection::Local(wallpaper) => wallpaper.source_with(&exact.own),
        Selection::Online(_) => Some(Source::Image { path: file.to_string_lossy().into() }),
    };
    // As large as the screen, because blurs and centred pictures depend on it.
    let (width, height) = exact.size;
    Client::connect()
        .and_then(|mut client| {
            client.request(Request::Preview(Preview {
                source: source.unwrap_or(Source::Color { color: "#000000".into() }),
                scaling: exact.scaling,
                effects: exact.effects.clone(),
                background: Some(exact.background.clone()),
                width,
                height,
                path: to.to_string_lossy().into_owned(),
            }))
        })
        .map(drop)
        .map_err(|e| e.to_string())
}

/// Keeps the full version of one picture around, for changing effects.
fn online(item: &api::Item, folder: &Path, http: &Http) -> Result<PathBuf, String> {
    let id: String = item.id.chars().filter(char::is_ascii_alphanumeric).collect();
    let extension = item
        .download
        .rsplit('.')
        .next()
        .filter(|e| (2..=4).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()));
    let name = format!("full-{id}.{}", extension.unwrap_or("jpg"));
    let path = folder.join(&name);
    if path.is_file() {
        return Ok(path);
    }
    for old in std::fs::read_dir(folder).map_err(|e| e.to_string())?.flatten() {
        if old.file_name().to_string_lossy().starts_with("full-") {
            let _ = std::fs::remove_file(old.path());
        }
    }
    let bytes = http.bytes(&item.download, LARGEST_DOWNLOAD)?;
    let unfinished = folder.join(format!("{name}.part"));
    std::fs::write(&unfinished, bytes)
        .and_then(|()| std::fs::rename(&unfinished, &path))
        .map_err(|e| e.to_string())?;
    Ok(path)
}

/// Picks one for `random`, the same one until it has ended.
fn concrete(transition: &Transition, seed: f64) -> Transition {
    let mut transition = transition.clone();
    if transition.kind == TransitionKind::Random {
        let choices = &TransitionKind::ALL[1..TransitionKind::ALL.len() - 1];
        transition.kind = choices[(seed * 977.0) as usize % choices.len()];
    }
    transition
}

impl Mixer {
    /// Shows the middle of a transition, or all of it over and over.
    fn tile(
        &mut self,
        ui: &Ui,
        index: usize,
        kind: TransitionKind,
        playing: Option<f64>,
    ) -> Option<egui::TextureId> {
        let [before, after] = &self.tile;
        let slot = self.tiles.get_mut(index)?;
        let id = ui.id().with(("moving", index));
        let was_playing = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false);
        if playing.is_some() || was_playing || slot.is_none() {
            ui.data_mut(|data| data.insert_temp(id, playing.is_some()));
            let at = |time: f64| ((time % 1.7) / 1.3).min(1.0) as f32;
            // Most of them look their best shortly before the middle.
            let progress = playing.map_or(0.45, at);
            let how = Transition { kind, angle: 20.0, ..Transition::default() };
            let picture = transitions::draw(before, after, &how, progress);
            if let Some(texture) = slot {
                texture.set(picture, TextureOptions::LINEAR);
            } else {
                *slot = Some(ui.ctx().load_texture("tile", picture, TextureOptions::LINEAR));
            }
            if playing.is_some() {
                ui.ctx().request_repaint();
            }
        }
        slot.as_ref().map(TextureHandle::id)
    }
}

// ---- themes -------------------------------------------------------------

fn color32(color: Color) -> Color32 {
    let [r, g, b] = color.to_bytes();
    Color32::from_rgb(r, g, b)
}

/// A little terminal and a little window, dressed in the theme.
fn sample(ui: &mut Ui, scheme: &Scheme, family: Family) {
    let get = |name: &str| {
        let found = scheme.iter().find(|(key, _)| *key == name);
        found.map_or(Color32::GRAY, |(_, color)| color32(*color))
    };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 104.0), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let bar = |x: f32, y: f32, size: Vec2, color: Color32| {
        let rect = Rect::from_min_size(rect.min + vec2(x, y), size);
        painter.rect_filled(rect, (size.y / 2.0) as u8, color);
    };
    match family {
        Family::Base16 => {
            painter.rect_filled(rect, 12, get("base00"));
            let line = Stroke::new(1.0_f32, get("base02"));
            painter.rect_stroke(rect, 12, line, StrokeKind::Inside);
            for (index, name) in ["base08", "base0A", "base0B"].into_iter().enumerate() {
                let center = rect.min + vec2(16.0 + 14.0 * index as f32, 15.0);
                painter.circle_filled(center, 4.0, get(name));
            }
            // Looks like code from afar.
            let code: [&[(f32, &str)]; 4] = [
                &[(34.0, "base0E"), (58.0, "base0D"), (20.0, "base05")],
                &[(44.0, "base08"), (12.0, "base0C"), (76.0, "base0B")],
                &[(28.0, "base0E"), (50.0, "base05"), (36.0, "base09"), (24.0, "base0A")],
                &[(110.0, "base03")],
            ];
            for (row, words) in code.into_iter().enumerate() {
                let mut x = if row == 0 || row == 3 { 14.0 } else { 30.0 };
                for (width, name) in words {
                    bar(x, 34.0 + 17.0 * row as f32, vec2(*width, 6.0), get(name));
                    x += width + 8.0;
                }
            }
        }
        Family::Material => {
            painter.rect_filled(rect, 12, get("surface"));
            let line = Stroke::new(1.0_f32, get("outlineVariant"));
            painter.rect_stroke(rect, 12, line, StrokeKind::Inside);
            let card = Rect::from_min_size(rect.min + vec2(12.0, 12.0), vec2(116.0, 80.0));
            painter.rect_filled(card, 12, get("primaryContainer"));
            bar(24.0, 26.0, vec2(70.0, 7.0), get("onPrimaryContainer"));
            bar(24.0, 42.0, vec2(48.0, 5.0), get("onPrimaryContainer").gamma_multiply(0.6));
            bar(24.0, 66.0, vec2(52.0, 16.0), get("primary"));
            bar(142.0, 18.0, vec2(110.0, 7.0), get("onSurface"));
            bar(142.0, 34.0, vec2(78.0, 5.0), get("onSurfaceVariant"));
            for (index, name) in
                ["primary", "secondary", "tertiary", "error"].into_iter().enumerate()
            {
                let center = rect.min + vec2(154.0 + 32.0 * index as f32, 74.0);
                painter.circle_filled(center, 12.0, get(name));
            }
        }
    }
}

fn swatches(ui: &mut Ui, scheme: &mut Scheme) {
    const COLUMNS: usize = 4;
    let gap = 8.0;
    let width = (ui.available_width() - gap * (COLUMNS - 1) as f32) / COLUMNS as f32;
    let palette = palette(ui);
    egui::Grid::new("swatches").spacing(vec2(gap, 6.0)).show(ui, |ui| {
        for (index, (name, color)) in scheme.iter_mut().enumerate() {
            let (rect, response) = ui.allocate_exact_size(vec2(width, 62.0), Sense::click());
            response.widget_info(|| {
                let label = format!("{name} {}", color.hex());
                WidgetInfo::labeled(WidgetType::ColorButton, true, label)
            });
            let hover = style::ease(ui, response.id, response.hovered(), 0.12);
            let tile = rect.with_max_y(rect.bottom() - 18.0);
            ui.painter().rect_filled(tile, 10, color32(*color));
            let line = style::mix(palette.line, palette.text, hover);
            ui.painter().rect_stroke(tile, 10, Stroke::new(1.0_f32, line), StrokeKind::Inside);
            style::focus_ring(ui, &response, tile, 10);
            // The name, or what it is made of.
            let text = if hover > 0.5 { color.hex() } else { (*name).to_string() };
            let shade = style::mix(palette.weak, palette.text, hover);
            let text = style::short_text(ui, &text, style::font(11.5), shade, width);
            let place = Align2::CENTER_BOTTOM.align_size_within_rect(text.size(), rect);
            ui.painter().galley(place.min, text, shade);
            egui::Popup::menu(&response)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.label(style::bold(*name, 14.5));
                    ui.horizontal(|ui| {
                        let mut hex = color.hex();
                        details::color_field(ui, name, &mut hex);
                        if let Some(changed) = Color::parse(&hex) {
                            *color = changed;
                        }
                        if ui.button("Copy").clicked() {
                            ui.ctx().copy_text(hex);
                            ui.close();
                        }
                    });
                });
            response.on_hover_text(format!("{name}\n{}", color.hex()));
            if (index + 1) % COLUMNS == 0 {
                ui.end_row();
            }
        }
    });
}

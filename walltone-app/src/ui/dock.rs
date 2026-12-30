//! What is on the screen right now, floating at the bottom of the window.

use super::grid::{self, Look};
use super::pictures::Origin;
use super::slider::Slider;
use super::style::{self, palette};
use super::{icons, App, Page, Selection};
use egui::{vec2, Align2, Context, Frame, Id, Margin, Order, Sense, Ui};
use walltone_protocol::{ConfigPatch, Request, Source};

const HEIGHT: f32 = 44.0;

/// Something at the bottom of the window, which comes up from below.
pub fn floating(context: &Context, id: Id, shown: bool, contents: impl FnOnce(&mut Ui)) {
    let ease = egui::emath::easing::cubic_out;
    let up = context.animate_bool_with_time_and_easing(id, shown, 0.25, ease);
    if up <= 0.0 {
        return;
    }
    egui::Area::new(id)
        .order(Order::Middle)
        .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -20.0 + 90.0 * (1.0 - up)))
        .interactable(shown)
        .show(context, |ui| {
            let palette = palette(ui);
            let shadow = ui.visuals().popup_shadow;
            Frame::new()
                .fill(palette.surface)
                .stroke(egui::Stroke::new(1.0_f32, palette.line))
                .shadow(shadow)
                .corner_radius(20)
                .inner_margin(Margin::symmetric(10, 9))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_height(HEIGHT);
                        contents(ui);
                    });
                });
        });
}

impl App {
    pub fn show_dock(&mut self, context: &Context) {
        let has_dock =
            matches!(self.page, Page::Library(_) | Page::Discover(_) | Page::Playlists(_));
        let shown = has_dock && !self.viewer.open;
        self.show_marks(context, shown);
        let nothing = self.status.is_none() && self.scenes.is_empty();
        let shown = shown && !nothing && self.marks.is_empty();
        floating(context, Id::new("dock"), shown, |ui| self.dock(ui));
    }

    fn dock(&mut self, ui: &mut Ui) {
        let mut open = None;
        if let Some(current) = self.current.clone() {
            let size = vec2(HEIGHT * 1.7, HEIGHT);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let origin = Origin::Local(current.clone());
            let zoom = 1.0 + 0.1 * style::ease(ui, response.id, response.hovered(), 0.15);
            let look = Look { zoom, ..Look::rounded(12) };
            grid::paint_picture(ui, &mut self.pictures, &origin, 320, rect, look);
            style::focus_ring(ui, &response, rect, 12);
            if response.on_hover_text("Have a look").clicked() {
                open = Some((current, rect));
            }
        }
        self.dock_text(ui);
        self.dock_buttons(ui);
        if let Some((current, rect)) = open {
            self.select(Selection::Local(current), Some(rect), None);
        }
    }

    fn dock_text(&self, ui: &mut Ui) {
        let status = self.status.as_deref();
        let outputs = status.iter().flat_map(|status| &status.outputs);
        let scenes = outputs.filter_map(|output| output.scene.as_ref());
        let mut names: Vec<_> = match &self.current {
            Some(current) if self.active.len() <= 1 => vec![current.name.clone()],
            _ => scenes
                .map(|scene| super::file_name(scene.source.label()))
                .chain(self.scenes.iter().cloned())
                .collect(),
        };
        names.dedup();
        let title = if names.is_empty() { "No wallpaper".into() } else { names.join("  ·  ") };
        let playlist = status.and_then(|status| status.playlist.as_ref());
        let about = match (playlist, status) {
            (Some(playlist), _) => match self.settings.desktop.playing.as_str() {
                "" => format!("Playlist of {}", playlist.count),
                name => format!("{name}, one of {}", playlist.count),
            },
            (None, Some(status)) if status.paused => "Paused".into(),
            _ if names.is_empty() => "Pick one to get started".into(),
            _ => "On your screen".into(),
        };
        let palette = palette(ui);
        let title = style::short_text(ui, &title, style::bold_font(14.0), palette.text, 260.0);
        let about = style::short_text(ui, &about, style::font(12.0), palette.weak, 260.0);
        let width = title.size().x.max(about.size().x).max(120.0);
        let (rect, response) = ui.allocate_exact_size(vec2(width + 10.0, HEIGHT), Sense::hover());
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, title.text()));
        let left = rect.left_center() + vec2(4.0, 0.0);
        let above = left - vec2(0.0, title.size().y - 1.0);
        ui.painter().galley(above, title, palette.text);
        ui.painter().galley(left + vec2(0.0, 3.0), about, palette.weak);
    }

    fn dock_buttons(&mut self, ui: &mut Ui) {
        let mut requests = Vec::new();
        ui.spacing_mut().item_spacing.x = 2.0;
        if let Some(status) = &mut self.status {
            let has_playlist = status.playlist.is_some();
            let moving = status.outputs.iter().any(|output| {
                let source = output.scene.as_ref().map(|scene| &scene.source);
                output.decoder.is_some() || matches!(source, Some(Source::Shader { .. }))
            });
            if has_playlist
                && style::icon_button(ui, icons::SKIP_BACK, "Previous wallpaper").clicked()
            {
                requests.push(Request::Previous);
            }
            if moving || status.paused {
                let (icon, text) =
                    if status.paused { (icons::PLAY, "Resume") } else { (icons::PAUSE, "Pause") };
                if style::icon_button(ui, icon, text).clicked() {
                    status.paused = !status.paused;
                    requests.push(Request::Pause { paused: Some(status.paused) });
                }
            }
            if has_playlist
                && style::icon_button(ui, icons::SKIP_FORWARD, "Next wallpaper").clicked()
            {
                requests.push(Request::Next);
            }
            if status.outputs.iter().any(|output| output.decoder.is_some()) {
                let config = &mut status.config;
                let mut percent = config.volume * 100.0;
                let icon = if percent < 1.0 { icons::VOLUME_X } else { icons::VOLUME_2 };
                ui.add_space(6.0);
                ui.label(egui::RichText::new(icon).font(style::icon_font(16.0)));
                ui.add_space(4.0);
                ui.spacing_mut().slider_width = 84.0;
                let slider = Slider::new(&mut percent, 0.0..=100.0).without_value();
                let response = ui.add(slider).on_hover_text("Volume");
                config.volume = percent / 100.0;
                if super::settings::finished(&response) {
                    let volume = Some(config.volume);
                    let patch = ConfigPatch { volume, ..ConfigPatch::default() };
                    requests.push(Request::Configure(patch));
                }
                ui.add_space(4.0);
            }
        }
        let other = "Something else from the library";
        if self.random_wallpaper().is_some()
            && style::icon_button(ui, icons::DICES, other).clicked()
            && !self.showing
        {
            if let Some(wallpaper) = self.random_wallpaper() {
                self.show_wallpaper(&Selection::Local(wallpaper));
            }
        }
        requests.into_iter().for_each(|request| self.service.send(request));
    }
}

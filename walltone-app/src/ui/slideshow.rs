//! Changing the wallpaper every now and then.

use super::details::{screen_map, transition_controls};
use super::grid::{self, Look};
use super::pictures::Origin;
use super::slider::Slider;
use super::style::{self, card, choice, row};
use super::{icons, App};
use crate::events::Pick;
use crate::library::{Kind, Wallpaper};
use egui::{pos2, vec2, Color32, Rect, Sense, Shadow, Ui};
use std::sync::Arc;
use walltone_protocol::{Playlist, PlaylistStyle, Request, Scaling, Target, TransitionKind};

pub struct Slideshow {
    /// Filled from the settings at first.
    pub folders: Option<Vec<String>>,
    minutes: f64,
    shuffle: bool,
}

impl Default for Slideshow {
    fn default() -> Self {
        Self { folders: None, minutes: 30.0, shuffle: true }
    }
}

impl App {
    pub fn slideshow_page(&mut self, ui: &mut Ui) {
        // Continue with what is running already.
        let running = self.status.as_ref().and_then(|status| status.playlist.as_ref());
        if self.slideshow.folders.is_none() {
            if let Some(running) = running {
                let playlist = &running.playlist;
                self.slideshow.folders = Some(playlist.items.clone());
                self.slideshow.minutes = playlist.interval_secs as f64 / 60.0;
                self.slideshow.shuffle = playlist.shuffle;
                self.look.scaling = playlist.style.scaling;
                self.look.transition = playlist.style.transition.clone();
                self.look.effects.clone_from(&playlist.style.effects);
                self.look.outputs =
                    playlist.style.outputs.iter().map(|target| target.id.clone()).collect();
            }
        }
        let sources = &self.settings.wallpaper_sources;
        let mut folders = self.slideshow.folders.take().unwrap_or_else(|| {
            sources.image_folders.iter().chain(&sources.video_folders).cloned().collect()
        });
        let running = running.map(|running| (running.current.clone(), running.count));

        let pictures = self.slideshow_pictures();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            self.cover_flow(ui, &pictures);
            self.slideshow_buttons(ui, running.as_ref(), &folders);
            ui.add_space(18.0);
            style::columns(ui, 2, |ui, column| {
                if column == 0 {
                    self.slideshow_folders(ui, &mut folders);
                } else {
                    self.slideshow_options(ui);
                }
            });
            // Not below what floats there.
            ui.add_space(110.0);
        });
        self.slideshow.folders = Some(folders);
    }

    fn slideshow_buttons(
        &mut self,
        ui: &mut Ui,
        running: Option<&(Option<String>, usize)>,
        folders: &[String],
    ) {
        let (title, about) = match running {
            Some((current, count)) => {
                (current.as_deref().map(name_of).unwrap_or_default(), format!("One of {count}"))
            }
            None => (
                format!("A new wallpaper every {}", duration(self.slideshow.minutes)),
                "Goes on when this window is closed.".into(),
            ),
        };
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(style::bold(title, 19.0));
            ui.weak(about);
        });
        ui.add_space(6.0);
        style::centered_row(ui, "buttons", 40.0, |ui| {
            if running.is_some() {
                for (icon, about, request) in [
                    (icons::SKIP_BACK, "Previous", Request::Previous),
                    (icons::SQUARE, "Stop", Request::StopPlaylist),
                    (icons::SKIP_FORWARD, "Next", Request::Next),
                ] {
                    if style::icon_button(ui, icon, about).clicked() {
                        self.service.send(request);
                    }
                }
            }
            let text = if running.is_some() { "Start over with this" } else { "Start" };
            if style::primary_button(ui, !folders.is_empty(), icons::PLAY, text).clicked() {
                self.start_with(folders);
            }
        });
    }

    fn slideshow_folders(&mut self, ui: &mut Ui, folders: &mut Vec<String>) {
        card(ui, "Folders", |ui| {
            ui.weak("Images and videos are picked from these, including the folders inside.");
            super::settings::path_list(ui, folders, |ui| {
                if style::button(ui, true, icons::FOLDER_PLUS, "Add a folder…", None).clicked() {
                    self.jobs.pick_folder(Pick::SlideshowFolder);
                }
            });
        });
    }

    fn slideshow_options(&mut self, ui: &mut Ui) {
        card(ui, "How", |ui| {
            row(ui, "Change every", |ui| {
                let minutes = &mut self.slideshow.minutes;
                let slider = Slider::new(minutes, 0.25..=1440.0).logarithmic();
                ui.add(slider.text(duration, parse_duration));
            });
            row(ui, "Order", |ui| {
                let all =
                    [(true, icons::SHUFFLE, "Shuffle"), (false, icons::ARROW_UP_DOWN, "By name")];
                style::segmented(ui, "order", &mut self.slideshow.shuffle, &all, 240.0);
            });
            row(ui, "Scaling", |ui| {
                let all = &Scaling::ALL;
                choice(ui, "scaling", &mut self.look.scaling, all, |s| style::title(s.name()));
            });
            row(ui, "Transition", |ui| {
                let kind = &mut self.look.transition.kind;
                choice(ui, "transition", kind, &TransitionKind::ALL, |k| style::title(k.name()));
            });
            transition_controls(ui, &mut self.look.transition);
            if let Some(status) = self.status.as_ref().filter(|s| s.outputs.len() > 1) {
                ui.label("Screens");
                let current = self.current.clone().map(Origin::Local);
                screen_map(ui, &status.outputs, &mut self.look.outputs, |ui, rect| {
                    if let Some(origin) = &current {
                        let look = Look::rounded(6);
                        grid::paint_picture(ui, &mut self.pictures, origin, 480, rect, look);
                    }
                });
            }
        });
    }

    fn start_with(&mut self, folders: &[String]) {
        let target = |id: &String| Target { id: id.clone(), scaling: None };
        let items =
            folders.iter().map(|f| crate::library::expand_home(f).to_string_lossy().into_owned());
        let playlist = Playlist {
            items: items.collect(),
            interval_secs: (self.slideshow.minutes * 60.0).round().max(1.0) as u64,
            shuffle: self.slideshow.shuffle,
            style: PlaylistStyle {
                outputs: self.look.outputs.iter().map(target).collect(),
                scaling: self.look.scaling,
                transition: self.look.transition.clone(),
                effects: self.look.effects.clone(),
            },
        };
        self.settings.desktop.transition = self.look.transition.clone();
        self.start_slideshow(playlist);
    }

    /// A few to give an idea, with the one that is shown in the middle.
    fn slideshow_pictures(&mut self) -> Vec<Arc<Wallpaper>> {
        for kind in [Kind::Image, Kind::Video] {
            if !self.shelves.get(&kind).is_some_and(|shelf| shelf.scanned) {
                self.scan(kind);
            }
        }
        let shelves = [Kind::Image, Kind::Video].into_iter();
        let all = shelves.filter_map(|kind| self.shelves.get(&kind)).flat_map(|shelf| &shelf.all);
        let current = self.current.as_ref();
        let others = all.filter(|w| current.is_none_or(|current| current.path != w.path));
        current.into_iter().chain(others).take(7).cloned().collect()
    }

    fn cover_flow(&mut self, ui: &mut Ui, pictures: &[Arc<Wallpaper>]) {
        if pictures.is_empty() {
            return;
        }
        let height = 210.0;
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let size = vec2(300.0, 176.0);
        let darkness = if ui.visuals().dark_mode { 110 } else { 50 };
        // From the outside to the middle, so that it ends up on top.
        for (index, wallpaper) in pictures.iter().enumerate().rev() {
            let side = if index % 2 == 1 { 1.0 } else { -1.0 };
            let distance = index.div_ceil(2) as f32;
            let scale = 0.84_f32.powf(distance);
            let x = area.center().x + side * distance.powf(0.82) * 128.0;
            let rect = Rect::from_center_size(pos2(x, area.center().y - 6.0), size * scale);
            let shadow = Shadow {
                offset: [0, 10],
                blur: 30,
                spread: 0,
                color: Color32::from_black_alpha(darkness),
            };
            ui.painter().add(shadow.as_shape(rect, 14));
            let origin = Origin::Local(Arc::clone(wallpaper));
            grid::paint_picture(ui, &mut self.pictures, &origin, 480, rect, Look::rounded(14));
            let shade = Color32::BLACK.gamma_multiply(0.2 * distance);
            ui.painter().rect_filled(rect, 14, shade);
        }
    }
}

/// What a file is called in the library.
fn name_of(path: &str) -> String {
    let name = super::file_name(path);
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.into(),
        _ => name,
    }
}

fn duration(minutes: f64) -> String {
    let seconds = (minutes * 60.0).round();
    if seconds < 60.0 {
        format!("{seconds} s")
    } else if minutes < 60.0 {
        format!("{} min", (minutes * 10.0).round() / 10.0)
    } else {
        format!("{} h", (minutes / 6.0).round() / 10.0)
    }
}

/// Understands what [`duration`] prints. Plain numbers are minutes.
fn parse_duration(text: &str) -> Option<f64> {
    let text = text.trim();
    let split = text.find(|c: char| c.is_alphabetic()).unwrap_or(text.len());
    let number: f64 = text[..split].trim().parse().ok()?;
    match text[split..].chars().next() {
        Some('s') => Some(number / 60.0),
        Some('h') => Some(number * 60.0),
        Some('m') | None => Some(number),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        for (minutes, text) in [(0.25, "15 s"), (1.0, "1 min"), (30.0, "30 min"), (90.0, "1.5 h")] {
            assert_eq!(duration(minutes), text);
            assert_eq!(parse_duration(text), Some(minutes));
        }
        assert_eq!(parse_duration("5"), Some(5.0));
        assert_eq!(parse_duration("soon"), None);
    }
}

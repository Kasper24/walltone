//! The settings page.

use super::slider::Slider;
use super::style::{self, card, choice, row};
use super::{icons, App};
use crate::api::Provider;
use crate::events::{Event, Pick};
use crate::library::{self, Kind};
use crate::settings::{Arrangement, Base16, Quantizer, Template, ThumbnailSize, UiTheme};
use egui::{TextEdit, Ui};
use walltone_protocol::{ConfigPatch, Request};

/// One tab of the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    General,
    Playback,
    Folders,
    Keys,
    Templates,
    Colors,
}

impl Part {
    pub const ALL: [Self; 6] =
        [Self::General, Self::Playback, Self::Folders, Self::Keys, Self::Templates, Self::Colors];

    pub fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Playback => "Playback",
            Self::Folders => "Folders",
            Self::Keys => "Accounts",
            Self::Templates => "Theme templates",
            Self::Colors => "Theme colors",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::General => icons::SLIDERS_HORIZONTAL,
            Self::Playback => icons::MONITOR_PLAY,
            Self::Folders => icons::FOLDER_OPEN,
            Self::Keys => icons::KEY_ROUND,
            Self::Templates => icons::FILE_CODE,
            Self::Colors => icons::PALETTE,
        }
    }
}

impl App {
    pub fn settings_page(&mut self, ui: &mut Ui, part: Part) {
        egui::ScrollArea::vertical().id_salt(part.title()).auto_shrink(false).show(ui, |ui| {
            if part != Part::General {
                ui.set_max_width(780.0);
            }
            match part {
                Part::General => style::columns(ui, 2, |ui, column| {
                    if column == 0 {
                        self.general(ui);
                    } else {
                        self.about(ui);
                    }
                }),
                Part::Playback => self.playback(ui),
                Part::Folders => self.folders(ui),
                Part::Keys => {
                    self.account_card(ui);
                    ui.add_space(14.0);
                    self.api_keys(ui);
                }
                Part::Templates => self.theme_output(ui),
                Part::Colors => self.theme_generation(ui),
            }
            ui.add_space(28.0);
        });
    }

    fn about(&self, ui: &mut Ui) {
        card(ui, "About", |ui| {
            ui.label(concat!("Walltone ", env!("CARGO_PKG_VERSION")));
            // Long lines would be stretched otherwise.
            ui.vertical(|ui| {
                ui.weak(format!("Settings are kept in {}", self.store.path().display()));
                if let Some(status) = &self.status {
                    ui.weak(format!("Drawing with {} on {}", status.gpu, status.platform));
                }
            });
        });
    }

    fn general(&mut self, ui: &mut Ui) {
        card(ui, "General", |ui| {
            row(ui, "Appearance", |ui| {
                let theme = &mut self.settings.app.ui_theme;
                let all =
                    [(UiTheme::Dark, icons::MOON, "Dark"), (UiTheme::Light, icons::SUN, "Light")];
                if style::segmented(ui, "appearance", theme, &all, 220.0) {
                    style::apply(ui.ctx(), *theme);
                }
            });
            row(ui, "Thumbnails", |ui| {
                let all = [
                    (ThumbnailSize::Small, "", "Small"),
                    (ThumbnailSize::Medium, "", "Medium"),
                    (ThumbnailSize::Large, "", "Large"),
                ];
                let size = &mut self.settings.desktop.thumbnail_size;
                style::segmented(ui, "thumbnails", size, &all, 260.0);
            });
            row(ui, "Arrangement", |ui| {
                let all = [
                    (Arrangement::Mosaic, icons::LAYOUT_DASHBOARD, "Mosaic"),
                    (Arrangement::Grid, icons::LAYOUT_GRID, "Grid"),
                ];
                let arrangement = &mut self.settings.desktop.arrangement;
                style::segmented(ui, "arrangement", arrangement, &all, 220.0);
            });
            let mut enabled = self.autostart;
            if style::switch(ui, &mut enabled, "Bring the wallpaper back when I log in").changed() {
                match crate::autostart::set(enabled) {
                    Ok(()) => self.autostart = enabled,
                    Err(error) => self.toast(true, error),
                }
            }
            let restore = &mut self.settings.app.restore_wallpaper_on_start;
            style::switch(ui, restore, "Bring the wallpaper back when Walltone opens");
            ui.weak("The wallpaper stays when you close this window.");
        });
    }

    fn playback(&mut self, ui: &mut Ui) {
        card(ui, "Playback", |ui| {
            let Some(status) = &self.status else {
                ui.label("The wallpaper service is not running.");
                if style::button(ui, true, icons::POWER, "Start it", None).clicked() {
                    self.service.send(Request::Ping);
                }
                return;
            };
            let mut config = status.config.clone();
            let on_battery = &mut config.pause_on_battery;
            let mut done =
                style::switch(ui, on_battery, "Pause animations while on battery").changed();
            row(ui, "Drawn wallpapers", |ui| {
                let slider = Slider::new(&mut config.shader_fps, 5..=144).suffix(" fps");
                let response = ui.add(slider);
                done |= finished(&response);
            });
            if let Some(status) = &mut self.status {
                status.config = config.clone();
            }
            if done {
                self.service.send(Request::Configure(ConfigPatch {
                    pause_on_battery: Some(config.pause_on_battery),
                    shader_fps: Some(config.shader_fps),
                    ..ConfigPatch::default()
                }));
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let remove = "Remove the wallpaper";
                if style::button(ui, true, icons::IMAGE_OFF, remove, None).clicked() {
                    self.remove_wallpaper();
                }
                let stop = "Stop the wallpaper service";
                if style::button(ui, true, icons::POWER, stop, None)
                    .on_hover_text("Frees all memory. It starts again when you set a wallpaper")
                    .clicked()
                {
                    self.service.send(Request::Shutdown);
                }
            });
        });
    }

    /// What was found by itself, so that people know there is nothing to do.
    fn steam_card(&mut self, ui: &mut Ui) {
        // This also looks for Steam.
        if !self.shelves.get(&Kind::Project).is_some_and(|shelf| shelf.scanned) {
            self.scan(Kind::Project);
        }
        let palette = style::palette(ui);
        let line = |ui: &mut Ui, is_good: bool, text: &str, about: &str| {
            ui.horizontal_wrapped(|ui| {
                let (icon, color) = match is_good {
                    true => (icons::CIRCLE_CHECK, palette.accent),
                    false => (icons::TRIANGLE_ALERT, palette.weak),
                };
                ui.colored_label(color, icon);
                ui.label(text);
                ui.weak(about);
            });
        };
        card(ui, "Steam", |ui| {
            let Some(steam) = &self.steam else {
                ui.spinner();
                return;
            };
            let picked = !self.settings.desktop.steam_folder.is_empty();
            if let Some((first, others)) = steam.libraries.split_first() {
                let mut places = library::short_path(first);
                for other in others {
                    places = format!("{places}, {}", library::short_path(other));
                }
                line(ui, true, "Steam found", &places);
                let from_steam = self.shelves.get(&Kind::Project).map_or(0, |shelf| {
                    let is_from_there =
                        |path: &std::path::Path| steam.workshop.iter().any(|w| path.starts_with(w));
                    shelf.all.iter().filter(|w| is_from_there(&w.path)).count()
                });
                match from_steam {
                    0 => line(ui, false, "No subscribed wallpapers yet", ""),
                    1 => line(ui, true, "1 subscribed wallpaper", "in your library"),
                    count => {
                        let text = format!("{count} subscribed wallpapers");
                        line(ui, true, &text, "in your library");
                    }
                }
            } else {
                line(ui, false, "Steam was not found", "");
                ui.weak(
                    "Without it you can still download wallpapers from the Workshop. If it is on \
                     this computer, pick its folder to see what you have subscribed to.",
                );
            }
            if steam.engine.is_some() {
                line(ui, true, "Wallpaper Engine is installed", "");
            } else if cfg!(target_os = "linux") {
                line(ui, false, "Wallpaper Engine is not installed", "Scenes need files from it.");
            }
            let can_install = steam.is_here() && steam.engine.is_none();
            let mut forget = false;
            ui.horizontal(|ui| {
                if can_install
                    && style::button(ui, true, icons::EXTERNAL_LINK, "Open in Steam", None)
                        .clicked()
                {
                    self.visited_steam = true;
                    self.jobs.run(|_| match super::open("steam://store/431960".as_ref()) {
                        Ok(()) => Event::Done,
                        Err(error) => Event::Problem(format!("Could not open Steam: {error}")),
                    });
                }
                let text =
                    if steam.is_here() { "Use another folder…" } else { "Pick its folder…" };
                if style::button(ui, true, icons::FOLDER_OPEN, text, None).clicked() {
                    self.jobs.pick_folder(Pick::SteamFolder);
                }
                forget = picked
                    && style::button(ui, true, icons::ROTATE_CCW, "Find it by itself", None)
                        .clicked();
            });
            let own = &mut self.settings.wallpaper_sources.wallpaper_engine_assets_folder;
            let is_found = steam.assets().is_some_and(|found| found == library::expand_home(own));
            if cfg!(target_os = "linux") && (steam.engine.is_none() || !own.is_empty()) && !is_found
            {
                ui.add_space(6.0);
                ui.label(style::bold("Wallpaper Engine assets", 14.0));
                path_field(ui, own, "Only if they are in an unusual place", || {
                    self.jobs.pick_folder(Pick::AssetsFolder);
                });
            }
            if forget {
                self.settings.desktop.steam_folder.clear();
                self.scan(Kind::Project);
            }
        });
    }

    fn downloads_card(&mut self, ui: &mut Ui) {
        let save_to = &mut self.settings.desktop.save_to;
        card(ui, "Downloads", |ui| {
            ui.weak("What you download or drop here is saved to these and joins your library.");
            for (title, folder, kind, pick) in [
                ("Images", &mut save_to.images, Kind::Image, Pick::SaveImages),
                ("Videos", &mut save_to.videos, Kind::Video, Pick::SaveVideos),
            ] {
                row(ui, title, |ui| {
                    let usual = library::short_path(&crate::drops::usual_folder(kind));
                    path_field(ui, folder, &usual, || self.jobs.pick_folder(pick));
                });
            }
        });
    }

    fn folders(&mut self, ui: &mut Ui) {
        self.steam_card(ui);
        ui.add_space(14.0);
        self.downloads_card(ui);
        ui.add_space(14.0);
        let jobs = &self.jobs;
        let sources = &mut self.settings.wallpaper_sources;
        let before = sources.clone();
        card(ui, "Your folders", |ui| {
            for (title, folders, pick) in [
                ("Images", &mut sources.image_folders, Pick::ImageFolder),
                ("Videos", &mut sources.video_folders, Pick::VideoFolder),
                (
                    "More Wallpaper Engine wallpapers",
                    &mut sources.wallpaper_engine_folders,
                    Pick::ProjectFolder,
                ),
            ] {
                ui.push_id(title, |ui| {
                    ui.label(style::bold(title, 14.0));
                    path_list(ui, folders, |ui| {
                        if style::button(ui, true, icons::FOLDER_PLUS, "Add a folder…", None)
                            .clicked()
                        {
                            jobs.pick_folder(pick);
                        }
                    });
                    ui.add_space(6.0);
                });
            }
        });
        if *sources != before {
            self.rescan_later();
        }
    }

    fn api_keys(&mut self, ui: &mut Ui) {
        card(ui, "API keys", |ui| {
            ui.weak("Kept in the password store of your system.");
            for provider in [Provider::Unsplash, Provider::PexelsImages, Provider::PixabayImages] {
                let Some(name) = provider.key() else { continue };
                if !self.keys.contains_key(name) {
                    self.load_key(name);
                }
                row(ui, provider.title(), |ui| {
                    ui.push_id(name, |ui| self.key_field(ui, name));
                });
            }
            // Usually the same for all of them.
            let mut errors: Vec<_> =
                self.keys.values().filter_map(|key| key.as_ref().err()).collect();
            errors.sort_unstable();
            errors.dedup();
            for error in errors {
                ui.colored_label(style::palette(ui).error, error);
            }
        });
    }

    fn theme_output(&mut self, ui: &mut Ui) {
        let jobs = &self.jobs;
        let output = &mut self.settings.theme_output;
        card(ui, "Theme templates", |ui| {
            ui.weak(
                "Applying a theme fills in these files. ${theme.base16.dark.base00} becomes a \
                 color, and ${wallpaper.name} and ${wallpaper.id} work as well, also in the \
                 destination and the command.",
            );
            let mut removed = None;
            for (index, template) in output.templates.iter_mut().enumerate() {
                ui.push_id(index, |ui| {
                    ui.separator();
                    row(ui, "Template", |ui| {
                        path_field(ui, &mut template.src, "File to read", || {
                            jobs.pick_file(Pick::TemplateSource(index), false);
                        });
                    });
                    row(ui, "Destination", |ui| {
                        path_field(ui, &mut template.dest, "File to write", || {
                            jobs.pick_file(Pick::TemplateDestination(index), true);
                        });
                    });
                    row(ui, "Then run", |ui| {
                        let edit = TextEdit::multiline(&mut template.post_hook)
                            .hint_text("Command, optional")
                            .desired_rows(1)
                            .desired_width(ui.available_width() - 26.0)
                            .margin(egui::vec2(12.0, 8.0));
                        ui.add(edit);
                    });
                    if style::button(ui, true, icons::TRASH_2, "Remove", None).clicked() {
                        removed = Some(index);
                    }
                });
            }
            if let Some(index) = removed {
                output.templates.remove(index);
            }
            if style::button(ui, true, icons::PLUS, "Add a template", None).clicked() {
                output.templates.push(Template::default());
            }
            ui.separator();
            ui.label(style::bold("Copies of the wallpaper", 14.0));
            ui.weak("Every new wallpaper is also saved as a picture in these files.");
            path_list(ui, &mut output.wallpaper_copy_destinations, |_| ());
        });
    }

    fn theme_generation(&mut self, ui: &mut Ui) {
        let generation = &mut self.settings.theme_generation;
        let before = generation.clone();
        card(ui, "Theme colors", |ui| {
            row(ui, "Find colors with", |ui| {
                let all = [Quantizer::Material, Quantizer::Quantize];
                choice(ui, "quantizer", &mut generation.quantize_library, &all, |q| match q {
                    Quantizer::Material => "Material".into(),
                    Quantizer::Quantize => "Median cut".into(),
                });
            });
            ui.collapsing("Adjust Base16 colors", |ui| {
                let b = &mut generation.base16;
                for (label, value, range) in [
                    ("Least accent saturation", &mut b.accent_min_saturation, 0.0..=1.0),
                    ("Most accent saturation", &mut b.accent_max_saturation, 0.0..=1.0),
                    ("Least accent luminance", &mut b.accent_min_luminance, 0.0..=1.0),
                    ("Most accent luminance", &mut b.accent_max_luminance, 0.0..=1.0),
                    ("Saturate accents", &mut b.accent_saturation, -10.0..=10.0),
                    ("Darken accents", &mut b.accent_darken, -10.0..=10.0),
                    ("Lighten accents", &mut b.accent_lighten, -10.0..=10.0),
                    ("Saturate backgrounds", &mut b.background_saturation, -10.0..=10.0),
                    ("Darken backgrounds", &mut b.background_darken, -10.0..=10.0),
                    ("Lighten backgrounds", &mut b.background_lighten, -10.0..=10.0),
                ] {
                    row(ui, label, |ui| {
                        let step = if *range.end() > 1.0 { 0.1 } else { 0.01 };
                        ui.add(Slider::new(value, range).step_by(step));
                    });
                }
                if ui.button("Reset").clicked() {
                    *b = Base16::default();
                }
            });
        });
        if *generation != before {
            self.forget_theme();
        }
    }

    pub fn rescan_later(&mut self) {
        self.rescan = true;
    }

    pub fn picked(&mut self, pick: Pick, path: &std::path::Path) {
        if pick == Pick::SteamFolder {
            let Some(steam) = crate::steam_here::around(path) else {
                let text = format!("Steam is not in {}.", library::short_path(path));
                return self.toast(true, text);
            };
            self.settings.desktop.steam_folder = steam.to_string_lossy().into_owned();
            return self.scan(Kind::Project);
        }
        let path = path.to_string_lossy().into_owned();
        let sources = &mut self.settings.wallpaper_sources;
        let templates = &mut self.settings.theme_output.templates;
        if let Pick::PlaylistFolder(index) = pick {
            let playlist = self.settings.desktop.playlists.get_mut(index);
            if let Some(playlist) = playlist.filter(|playlist| !playlist.folders.contains(&path)) {
                playlist.folders.push(path);
            }
            return;
        }
        let list = match pick {
            Pick::ImageFolder => &mut sources.image_folders,
            Pick::VideoFolder => &mut sources.video_folders,
            Pick::ProjectFolder => &mut sources.wallpaper_engine_folders,
            Pick::PlaylistFolder(_) | Pick::SteamFolder => return,
            Pick::SaveImages => {
                self.settings.desktop.save_to.images = path;
                return;
            }
            Pick::SaveVideos => {
                self.settings.desktop.save_to.videos = path;
                return;
            }
            Pick::AssetsFolder => {
                // It is easy to stop one folder too early.
                let inside = std::path::Path::new(&path).join("assets");
                sources.wallpaper_engine_assets_folder =
                    if inside.is_dir() { inside.to_string_lossy().into_owned() } else { path };
                return;
            }
            Pick::TemplateSource(index) => {
                if let Some(template) = templates.get_mut(index) {
                    template.src = path;
                }
                return;
            }
            Pick::TemplateDestination(index) => {
                if let Some(template) = templates.get_mut(index) {
                    template.dest = path;
                }
                return;
            }
        };
        if !list.contains(&path) {
            list.push(path);
            self.rescan_later();
        }
    }

    pub fn remove_wallpaper(&mut self) {
        self.settings.internal.last_wallpaper.clear();
        self.update_active();
        self.service.send(Request::Clear { outputs: Vec::new(), after_ms: 0 });
        self.jobs.run(|_| {
            crate::engine::stop();
            Event::Done
        });
    }
}

/// Whether a slider was let go, or changed without dragging it.
pub fn finished(response: &egui::Response) -> bool {
    response.drag_stopped() || (response.changed() && !response.dragged())
}

fn path_field(ui: &mut Ui, path: &mut String, hint: &str, pick: impl FnOnce()) {
    if path_row(ui, path, hint, icons::FOLDER_OPEN, "Browse") {
        pick();
    }
}

/// A path with a button next to it.
fn path_row(ui: &mut Ui, path: &mut String, hint: &str, icon: &str, about: &str) -> bool {
    let size = egui::vec2(ui.available_width(), 36.0);
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        let clicked = style::icon_button(ui, icon, about).clicked();
        let edit = TextEdit::singleline(path)
            .hint_text(hint)
            .desired_width(ui.available_width() - 26.0)
            .margin(egui::vec2(12.0, 8.0));
        ui.add(edit);
        clicked
    })
    .inner
}

/// Paths that can be edited and removed, followed by ways to add one.
pub fn path_list(ui: &mut Ui, paths: &mut Vec<String>, add: impl FnOnce(&mut Ui)) {
    let mut removed = None;
    for (index, path) in paths.iter_mut().enumerate() {
        if path_row(ui, path, "Path", icons::X, "Remove from this list") {
            removed = Some(index);
        }
    }
    if let Some(index) = removed {
        paths.remove(index);
    }
    ui.horizontal(|ui| {
        add(ui);
        if style::button(ui, true, icons::PENCIL, "Type a path", None).clicked() {
            paths.push(String::new());
        }
    });
}

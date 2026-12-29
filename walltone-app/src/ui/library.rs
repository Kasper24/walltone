//! Wallpapers on this computer.

use super::grid::{self, Card, Options};
use super::pictures::Origin;
use super::settings::Part;
use super::style;
use super::{icons, App, Page, SearchBar, Selection};
use crate::events::{Event, Pick};
use crate::library::{self, Filter, Kind, Sorting, Wallpaper};
use egui::Ui;
use std::sync::Arc;

#[derive(Default)]
pub struct Shelf {
    pub all: Vec<Arc<Wallpaper>>,
    pub filter: Filter,
    /// What passes the filter it was made with.
    shown: Vec<Arc<Wallpaper>>,
    shown_for: Option<Filter>,
    tags: Vec<String>,
    pub scanning: bool,
    pub scanned: bool,
}

impl Shelf {
    pub fn fill(&mut self, wallpapers: Vec<Arc<Wallpaper>>) {
        self.tags = wallpapers.iter().flat_map(|w| w.tags.iter().cloned()).collect();
        self.tags.sort_unstable_by_key(|tag| tag.to_lowercase());
        self.tags.dedup();
        self.all = wallpapers;
        self.shown_for = None;
        self.scanning = false;
        self.scanned = true;
    }

    pub fn find(&self, id: &str) -> Option<&Arc<Wallpaper>> {
        self.all.iter().find(|wallpaper| wallpaper.id == id)
    }

    pub fn shown(&self) -> &[Arc<Wallpaper>] {
        &self.shown
    }

    /// Has to be called before looking at what is shown.
    fn update(&mut self) {
        if self.shown_for.as_ref() != Some(&self.filter) {
            self.shown = self.filter.apply(&self.all);
            self.shown_for = Some(self.filter.clone());
        }
    }
}

impl App {
    pub fn scan(&mut self, kind: Kind) {
        let shelf = self.shelves.entry(kind).or_default();
        if shelf.scanning {
            return;
        }
        shelf.scanning = true;
        let sources = self.settings.wallpaper_sources.clone();
        self.jobs.run(move |_| {
            Event::Scanned(kind, library::scan(kind, &sources, &library::workshop_folders()))
        });
    }

    /// Not if there is nothing to find.
    pub fn can_search_library(&self, kind: Kind) -> bool {
        let empty = |shelf: &Shelf| shelf.all.is_empty() && shelf.scanned && !shelf.scanning;
        kind != Kind::Shader && !self.shelves.get(&kind).is_some_and(empty)
    }

    /// Goes next to the search box.
    pub fn library_tools(&mut self, ui: &mut Ui, kind: Kind) {
        let shelf = self.shelves.entry(kind).or_default();
        if shelf.tags.len() > 1 {
            let count = shelf.filter.tags.len();
            let icon = icons::TAG;
            let title = match count {
                0 if style::is_narrow(ui) => icon.into(),
                0 => format!("{icon} Tags"),
                _ if style::is_narrow(ui) => format!("{icon} {count}"),
                _ => format!("{icon} Tags ({count})"),
            };
            ui.menu_button(title, |ui| {
                tag_menu(ui, &mut shelf.filter, &shelf.tags);
            })
            .response
            .on_hover_text("Only show wallpapers with certain tags");
        }
        let sorting = &mut shelf.filter.sorting;
        style::choice(ui, "sorting", sorting, &Sorting::ALL, |s| s.title().into());
    }

    /// Words to look for, and the tags that were chosen.
    pub fn library_search(&mut self, ui: &mut Ui, kind: Kind) {
        let shelf = self.shelves.entry(kind).or_default();
        let (shown, all) = (shelf.shown.len(), shelf.all.len());
        let count = if shown == all { all.to_string() } else { format!("{shown} of {all}") };
        let bar = SearchBar {
            hint: match kind {
                Kind::Image => "Search your images",
                Kind::Video => "Search your videos",
                Kind::Project | Kind::Shader => "Search your wallpapers",
            },
            chips: &shelf.filter.tags,
            busy: shelf.scanning,
            count: (all > 0).then_some(count),
            again: "Look for new files",
            shortcuts: !self.viewer.open,
        };
        let searched = bar.show(ui, &mut shelf.filter.text);
        if let Some(index) = searched.removed {
            shelf.filter.tags.remove(index);
        }
        if searched.again {
            self.pictures.retry();
            self.scan(kind);
        }
    }

    pub fn library_page(&mut self, ui: &mut Ui, kind: Kind) {
        if !self.shelves.get(&kind).is_some_and(|shelf| shelf.scanned) {
            self.scan(kind);
        }
        let sources = &self.settings.wallpaper_sources;
        let folders = match kind {
            Kind::Image => sources.image_folders.len(),
            Kind::Video => sources.video_folders.len(),
            Kind::Project => sources.wallpaper_engine_folders.len(),
            Kind::Shader => 1,
        };
        let Some(shelf) = self.shelves.get_mut(&kind) else { return };
        shelf.update();
        if shelf.all.is_empty() && !shelf.scanning {
            return self.empty_library(ui, kind, folders > 0);
        }
        if shelf.shown.is_empty() && !shelf.all.is_empty() {
            let text = "No wallpaper matches your search.";
            return style::empty(ui, icons::SEARCH, "Nothing found", text, |ui| {
                if style::button(ui, true, icons::X, "Clear the search", None).clicked() {
                    shelf.filter = Filter { sorting: shelf.filter.sorting, ..Filter::default() };
                }
            });
        }
        let shown = &shelf.shown;
        let active = &self.active;
        let desktop = &self.settings.desktop;
        let options = Options {
            size: desktop.thumbnail_size,
            arrangement: desktop.arrangement,
            away: self.viewer.away(),
            squares: kind == Kind::Project,
        };
        let clicked =
            grid::show(ui, kind.name(), &mut self.pictures, options, shown.len(), |index| {
                let wallpaper = &shown[index];
                let badge = wallpaper.project.as_ref().map(|project| match project.kind.as_str() {
                    "video" => (icons::FILM, "Video"),
                    "web" => (icons::GLOBE, "Web"),
                    "application" => (icons::GAMEPAD_2, "Application"),
                    _ => (icons::SPARKLES, "Scene"),
                });
                Card {
                    origin: Origin::Local(Arc::clone(wallpaper)),
                    name: &wallpaper.name,
                    badge,
                    note: String::new(),
                    active: active.contains(&wallpaper.path),
                    owned: false,
                    arriving: None,
                }
            });
        self.viewer.set_home(clicked.home);
        if let Some(wallpaper) = clicked.activated.and_then(|index| shown.get(index)).cloned() {
            return self.show_wallpaper(&Selection::Local(wallpaper));
        }
        if let Some((index, rect)) = clicked.selected {
            if let Some(wallpaper) = shown.get(index).cloned() {
                self.select(Selection::Local(wallpaper), Some(rect), Some(index));
            }
        }
    }

    /// Something to be surprised by.
    pub fn random_wallpaper(&self) -> Option<Arc<Wallpaper>> {
        let kinds = [Kind::Image, Kind::Video];
        let shelves = kinds.iter().filter_map(|kind| self.shelves.get(kind));
        let all: Vec<_> = shelves
            .flat_map(|shelf| &shelf.all)
            .filter(|wallpaper| !self.active.contains(&wallpaper.path))
            .collect();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let seed = now.map_or(0, |now| now.as_nanos() / 1000);
        all.get(seed as usize % all.len().max(1)).map(|wallpaper| Arc::clone(wallpaper))
    }

    fn empty_library(&mut self, ui: &mut Ui, kind: Kind, has_folders: bool) {
        let (icon, what, pick) = match kind {
            Kind::Image | Kind::Shader => (icons::IMAGES, "images", Pick::ImageFolder),
            Kind::Video => (icons::FILM, "videos", Pick::VideoFolder),
            Kind::Project => (icons::GAMEPAD_2, "Wallpaper Engine wallpapers", Pick::ProjectFolder),
        };
        let (title, text) = if has_folders {
            (format!("No {what} found"), "The folders from the settings have none in them.".into())
        } else if kind == Kind::Project {
            (
                "Where is Wallpaper Engine?".into(),
                "Pick the folder that Steam downloads its wallpapers to, which usually ends in \
                 steamapps/workshop/content/431960."
                    .into(),
            )
        } else {
            (format!("No {what} yet"), format!("Pick a folder with {what} to get started."))
        };
        style::empty(ui, icon, &title, &text, |ui| {
            if style::primary_button(ui, true, icons::FOLDER_PLUS, "Pick a folder…").clicked() {
                self.jobs.pick_folder(pick);
            }
            if has_folders
                && style::button(ui, true, icons::REFRESH_CW, "Look again", None).clicked()
            {
                self.scan(kind);
            }
            if style::button(ui, true, icons::SETTINGS, "Open the settings", None).clicked() {
                self.page = Page::Settings(Part::Folders);
            }
        });
    }
}

fn tag_menu(ui: &mut Ui, filter: &mut Filter, tags: &[String]) {
    style::switch(ui, &mut filter.match_all, "Must have all of them");
    if !filter.tags.is_empty() && ui.button("Clear").clicked() {
        filter.tags.clear();
    }
    ui.separator();
    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
        for tag in tags {
            let mut chosen = filter.tags.contains(tag);
            if ui.checkbox(&mut chosen, tag).changed() {
                if chosen {
                    filter.tags.push(tag.clone());
                } else {
                    filter.tags.retain(|t| t != tag);
                }
            }
        }
    });
}

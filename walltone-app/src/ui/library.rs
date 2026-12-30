//! Wallpapers on this computer.

use super::grid::{self, Card, Options};
use super::panel::{self, Extra};
use super::pictures::Origin;
use super::settings::Part;
use super::style;
use super::{icons, App, Page, SearchBar, Selection};
use crate::api::{self, Provider};
use crate::events::{Event, Pick};
use crate::library::{self, Filter, Kind, Sorting, Wallpaper};
use crate::steam_here::Steam;
use egui::Ui;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

/// Tags that are about the same thing, and how many wallpapers have them.
struct Group {
    title: &'static str,
    tags: Vec<(String, usize)>,
}

#[derive(Default)]
pub struct Shelf {
    pub all: Vec<Arc<Wallpaper>>,
    pub filter: Filter,
    /// What passes the filter it was made with.
    shown: Vec<Arc<Wallpaper>>,
    shown_for: Option<Filter>,
    /// Which of them there are, if only those are shown.
    pub favorites: Option<Vec<String>>,
    /// Where each one is in `all`, by its key.
    places: HashMap<String, usize>,
    /// The same for those that were downloaded, by what the site calls them.
    downloads: HashMap<String, usize>,
    tags: Vec<Group>,
    /// What to look for among the tags.
    tag_text: String,
    pub scanning: bool,
    /// Whether to do it once more after that.
    pub again: bool,
    pub scanned: bool,
}

impl Shelf {
    pub fn fill(&mut self, wallpapers: Vec<Arc<Wallpaper>>) {
        self.tags = groups(&wallpapers);
        self.places = wallpapers.iter().enumerate().map(|(i, w)| (w.key(), i)).collect();
        let downloads = wallpapers.iter().enumerate();
        let downloads = downloads.filter_map(|(i, w)| Some((library::download_tag(&w.id)?.1, i)));
        self.downloads = downloads.map(|(tag, i)| (tag.to_owned(), i)).collect();
        self.all = wallpapers;
        self.shown_for = None;
        self.scanning = false;
        self.scanned = true;
    }

    pub fn find(&self, id: &str) -> Option<&Arc<Wallpaper>> {
        self.all.iter().find(|wallpaper| wallpaper.id == id)
    }

    pub fn by_key(&self, key: &str) -> Option<&Arc<Wallpaper>> {
        self.places.get(key).and_then(|place| self.all.get(*place))
    }

    /// The same wallpaper, if it came from there.
    pub fn find_item(&self, item: &api::Item) -> Option<&Arc<Wallpaper>> {
        match item.kind {
            api::Kind::Workshop => self.find(&item.id),
            _ => self.downloads.get(&item.tag()).and_then(|place| self.all.get(*place)),
        }
    }

    pub fn remove(&mut self, paths: &[PathBuf]) {
        let mut left = std::mem::take(&mut self.all);
        left.retain(|wallpaper| !paths.contains(&wallpaper.path));
        let (scanning, scanned) = (self.scanning, self.scanned);
        self.fill(left);
        (self.scanning, self.scanned) = (scanning, scanned);
    }

    pub fn shown(&self) -> &[Arc<Wallpaper>] {
        &self.shown
    }

    /// How many are shown, for people to read.
    fn count(&self) -> String {
        match (self.shown.len(), self.all.len()) {
            (shown, all) if shown == all => all.to_string(),
            (shown, all) => format!("{shown} of {all}"),
        }
    }

    /// Has to be called before looking at what is shown.
    fn update(&mut self, favorites: &[String]) {
        if let Some(known) = self.favorites.as_mut().filter(|known| *known != favorites) {
            *known = favorites.into();
            self.shown_for = None;
        }
        if self.shown_for.as_ref() != Some(&self.filter) {
            self.shown = self.filter.apply(&self.all);
            if let Some(favorites) = &self.favorites {
                let favorites: HashSet<_> = favorites.iter().collect();
                self.shown.retain(|wallpaper| favorites.contains(&wallpaper.key()));
            }
            self.shown_for = Some(self.filter.clone());
        }
    }

    pub fn show_favorites(&mut self, only: bool) {
        self.favorites = only.then(Vec::new);
        self.shown_for = None;
    }
}

impl App {
    pub fn scan(&mut self, kind: Kind) {
        let shelf = self.shelves.entry(kind).or_default();
        if shelf.scanning {
            // It may have missed what is new.
            shelf.again = true;
            return;
        }
        shelf.scanning = true;
        let sources = self.settings.wallpaper_sources.clone();
        let picked = self.settings.desktop.steam_folder.clone();
        self.jobs.run(move |jobs| {
            let mut workshop = Vec::new();
            if kind == Kind::Project {
                let steam = Steam::find(&picked);
                workshop = library::workshop_folders(&steam);
                jobs.send(Event::Steam(steam));
            }
            Event::Scanned(kind, library::scan(kind, &sources, &workshop))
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
        if shelf.tags.iter().map(|group| group.tags.len()).sum::<usize>() > 1 {
            let button = panel::button(ui, icons::TAG, "Tags", shelf.filter.tags.len());
            let found = format!("{} wallpapers", shelf.count());
            let (filter, text) = (&mut shelf.filter, &mut shelf.tag_text);
            let any = !filter.tags.is_empty();
            let done = panel::show(&button, "Tags", Some(&found), any, |ui| {
                tag_menu(ui, filter, text, &shelf.tags);
            });
            match done {
                Some(true) => shelf.filter.tags.clear(),
                Some(false) => {}
                None => {
                    shelf.tag_text.clear();
                    button.on_hover_text("Only show wallpapers with certain tags");
                }
            }
        }
        let sorting = &mut shelf.filter.sorting;
        style::choice(ui, "sorting", sorting, &Sorting::ALL, |s| s.title().into());
        let only = shelf.favorites.is_some();
        let about = if only { "Show all wallpapers" } else { "Only show favorites" };
        let icon = if only { icons::HEART_FILLED } else { icons::HEART };
        if style::toggle_button(ui, only, icon, about).clicked() {
            shelf.show_favorites(!only);
            self.marks.clear();
        }
    }

    /// Words to look for, and the tags that were chosen.
    pub fn library_search(&mut self, ui: &mut Ui, kind: Kind) {
        let shelf = self.shelves.entry(kind).or_default();
        let count = shelf.count();
        let bar = SearchBar {
            hint: match kind {
                Kind::Image => "Search your images",
                Kind::Video => "Search your videos",
                Kind::Project | Kind::Shader => "Search your wallpapers",
            },
            chips: &shelf.filter.tags,
            busy: shelf.scanning,
            count: (!shelf.all.is_empty()).then_some(count),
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
        let menu = self.menu();
        let marking = self.is_marking();
        let Some(shelf) = self.shelves.get_mut(&kind) else { return };
        shelf.update(&self.settings.desktop.favorites);
        if shelf.all.is_empty() && !shelf.scanning {
            return self.empty_library(ui, kind, folders > 0);
        }
        if shelf.shown.is_empty() && !shelf.all.is_empty() {
            let is_searching =
                Filter { sorting: shelf.filter.sorting, ..Filter::default() } != shelf.filter;
            if shelf.favorites.is_some() && !is_searching {
                let text = "Click the heart on a wallpaper that you like, or press F.";
                return style::empty(ui, icons::HEART, "No favorites here yet", text, |ui| {
                    if style::button(ui, true, icons::X, "Show all wallpapers", None).clicked() {
                        shelf.show_favorites(false);
                    }
                });
            }
            let text = "No wallpaper matches your search.";
            return style::empty(ui, icons::SEARCH, "Nothing found", text, |ui| {
                if style::button(ui, true, icons::X, "Clear the search", None).clicked() {
                    shelf.filter = Filter { sorting: shelf.filter.sorting, ..Filter::default() };
                    shelf.show_favorites(false);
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
            marking,
        };
        let favorites: HashSet<_> = desktop.favorites.iter().map(String::as_str).collect();
        let marks = &self.marks;
        let mut chosen = None;
        let clicked = grid::show(
            ui,
            kind.name(),
            &mut self.pictures,
            options,
            shown.len(),
            |index| {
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
                    favorite: Some(favorites.contains(wallpaper.key().as_str())),
                    marked: marks.contains(&wallpaper.key()),
                }
            },
            |ui, index| {
                // It is for all that are marked, if it was opened on one of them.
                let one = vec![shown[index].clone()];
                let all = if marks.contains(&one[0].key()) {
                    shown.iter().filter(|w| marks.contains(&w.key())).cloned().collect()
                } else {
                    one
                };
                let liked = all.iter().all(|w| favorites.contains(w.key().as_str()));
                if let Some(action) = menu.show(ui, &all, liked, true) {
                    chosen = Some((action, all));
                }
            },
        );
        self.viewer.set_home(clicked.home);
        if let Some(wallpaper) = clicked.favorite.and_then(|index| shown.get(index)) {
            let key = wallpaper.key();
            return self.toggle_favorites(&[key]);
        }
        if let Some((action, wallpapers)) = chosen {
            return self.perform(action, &wallpapers);
        }
        let modifiers = ui.input(|input| input.modifiers);
        let marked = clicked.marked.or_else(|| {
            let marking = marking || modifiers.command || modifiers.shift;
            clicked.selected.filter(|_| marking).map(|(index, _)| index)
        });
        if let Some(index) = marked {
            if modifiers.shift {
                self.marks.extend_to(shown, index);
            } else {
                self.marks.toggle(shown, index);
            }
            return;
        }
        if let Some(wallpaper) = clicked.activated.and_then(|index| shown.get(index)).cloned() {
            return self.show_wallpaper(&Selection::Local(wallpaper));
        }
        if let Some((index, rect)) = clicked.selected {
            if let Some(wallpaper) = shown.get(index).cloned() {
                self.select(Selection::Local(wallpaper), Some(rect), Some(index));
            }
            return;
        }
        self.grid_keys(ui.ctx(), kind, clicked.at);
    }

    /// Finds what was remembered by its key, once everything has been looked for.
    pub fn wallpaper(&self, key: &str) -> Option<&Arc<Wallpaper>> {
        self.shelves.values().find_map(|shelf| shelf.by_key(key))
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
        let steam_is_here = self.steam.as_ref().is_some_and(Steam::is_here);
        let ask_for_steam = kind == Kind::Project && !steam_is_here && !has_folders;
        let (title, text) = if kind == Kind::Project && steam_is_here {
            (
                "No Wallpaper Engine wallpapers yet".into(),
                "Everything that you subscribe to in Steam or download from the Workshop shows \
                 up here by itself."
                    .into(),
            )
        } else if has_folders {
            (format!("No {what} found"), "The folders from the settings have none in them.".into())
        } else if kind == Kind::Project {
            (
                "Steam was not found".into(),
                "You can download wallpapers from the Workshop without it. If it is on this \
                 computer, pick its folder to also see what you have subscribed to."
                    .into(),
            )
        } else {
            (format!("No {what} yet"), format!("Pick a folder with {what} to get started."))
        };
        style::empty(ui, icon, &title, &text, |ui| {
            if kind == Kind::Project {
                if style::primary_button(ui, true, icons::GLOBE, "Browse the Workshop").clicked() {
                    self.page = Page::Discover(Provider::Workshop);
                }
                if ask_for_steam
                    && style::button(ui, true, icons::FOLDER_OPEN, "Pick the Steam folder…", None)
                        .clicked()
                {
                    self.jobs.pick_folder(Pick::SteamFolder);
                }
            } else {
                let text = "Pick a folder…";
                if style::primary_button(ui, true, icons::FOLDER_PLUS, text).clicked() {
                    self.jobs.pick_folder(pick);
                }
                let text = "Discover new ones";
                if style::button(ui, true, icons::GLOBE, text, None).clicked() {
                    self.page = Page::Discover(self.last_provider);
                }
            }
            if (has_folders || kind == Kind::Project)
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

/// Sorts all tags by what they are about, with the most common ones first.
fn groups(wallpapers: &[Arc<Wallpaper>]) -> Vec<Group> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for tag in wallpapers.iter().flat_map(|wallpaper| &wallpaper.tags) {
        *counts.entry(tag).or_default() += 1;
    }
    let groups = [("Type", &TYPES[..]), ("Rating", &RATINGS[..])].map(|(title, known)| {
        let known = known.iter().filter_map(|tag| counts.remove_entry(*tag));
        Group { title, tags: known.map(|(tag, count)| (tag.into(), count)).collect() }
    });
    let mut rest: Vec<_> = counts.into_iter().map(|(tag, count)| (tag.into(), count)).collect();
    rest.sort_unstable_by(|a: &(String, usize), b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let rest = Group { title: "Topics", tags: rest };
    // If there is only one, then every wallpaper has it.
    let is_useful = |group: &Group| match group.tags.as_slice() {
        [] => false,
        [(_, count)] => *count < wallpapers.len(),
        _ => true,
    };
    groups.into_iter().chain([rest]).filter(is_useful).collect()
}

const TYPES: [&str; 4] = ["Scene", "Video", "Web", "Application"];
const RATINGS: [&str; 3] = ["Everyone", "Questionable", "Mature"];
/// With more tags than this, it helps to search for them.
const MANY: usize = 16;

fn tag_menu(ui: &mut Ui, filter: &mut Filter, text: &mut String, groups: &[Group]) {
    let count: usize = groups.iter().map(|group| group.tags.len()).sum();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let options = [(false, "", "Has any of them"), (true, "", "Has all of them")];
        let width = 268.0;
        if count > MANY {
            let edit = egui::TextEdit::singleline(text)
                .hint_text("Find a tag")
                .desired_width(ui.available_width() - width - 10.0 - 24.0)
                .margin(egui::vec2(12.0, 8.0));
            ui.add(edit);
        }
        style::segmented(ui, "match", &mut filter.match_all, &options, width);
    });
    let wanted = text.trim().to_lowercase();
    let mut found = false;
    for Group { title, tags } in groups {
        let mut tags = tags.iter();
        let fits = |(tag, _): &&(String, usize)| tag.to_lowercase().contains(&wanted);
        let Some(first) = tags.find(fits) else { continue };
        found = true;
        panel::section(ui, title, |ui| {
            for (tag, count) in std::iter::once(first).chain(tags.filter(fits)) {
                let is_type = TYPES.contains(&tag.as_str());
                let icon = if is_type { super::discover::type_icon(tag) } else { "" };
                let on = filter.tags.contains(tag);
                let extra = Extra { icon, count: Some(*count), ..Extra::default() };
                if panel::option(ui, on, tag, extra).clicked() {
                    if on {
                        filter.tags.retain(|other| other != tag);
                    } else {
                        filter.tags.push(tag.clone());
                    }
                }
            }
        });
    }
    if !found {
        ui.add_space(12.0);
        ui.weak("There is no such tag.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_sorted_by_what_they_are_about() {
        let wallpaper = |tags: &[&str]| {
            let mut wallpaper = Wallpaper::from_shader("silk");
            wallpaper.tags = tags.iter().map(|tag| (*tag).into()).collect();
            Arc::new(wallpaper)
        };
        let all = [
            wallpaper(&["Scene", "Everyone", "Anime"]),
            wallpaper(&["Video", "Everyone", "Nature"]),
            wallpaper(&["Scene", "Everyone", "Nature"]),
        ];
        let groups = groups(&all);
        let read: Vec<_> = groups
            .iter()
            .map(|group| {
                let tags = group.tags.iter().map(|(tag, count)| format!("{tag} {count}"));
                (group.title, tags.collect::<Vec<_>>().join(", "))
            })
            .collect();
        // All of them are for everyone, so there is nothing to choose.
        assert_eq!(
            read,
            [("Type", "Scene 2, Video 1".into()), ("Topics", "Nature 2, Anime 1".into())]
        );
    }
}

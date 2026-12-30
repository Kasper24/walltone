//! What can be done with wallpapers without opening them, one or many at a time.

use super::dock::floating;
use super::playlists::List;
use super::{icons, style, App, Page, Selection};
use crate::events::Event;
use crate::library::{self, Kind, Wallpaper};
use egui::{Button, Context, Id, Key, KeyboardShortcut, Modifiers, Ui};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// On these outputs, or wherever it usually goes.
    Show(Option<String>),
    Favorite,
    /// To the playlist with this index.
    AddTo(usize),
    AddToNew,
    Mark,
    Reveal,
    OpenPage,
    Unsubscribe,
    Trash,
}

/// Wallpapers that were picked to do something with all of them.
#[derive(Default)]
pub struct Marks {
    keys: Vec<String>,
    /// Where a range starts.
    anchor: Option<usize>,
}

impl Marks {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn contains(&self, key: &str) -> bool {
        self.keys.iter().any(|marked| marked == key)
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Ranges cannot start on another page.
    pub fn start_anew(&mut self) {
        self.anchor = None;
    }

    pub fn toggle(&mut self, all: &[Arc<Wallpaper>], index: usize) {
        let Some(key) = all.get(index).map(|wallpaper| wallpaper.key()) else { return };
        self.anchor = Some(index);
        if self.contains(&key) {
            self.keys.retain(|marked| *marked != key);
        } else {
            self.keys.push(key);
        }
    }

    /// Everything from where the last one was marked up to this one.
    pub fn extend_to(&mut self, all: &[Arc<Wallpaper>], index: usize) {
        let anchor = self.anchor.unwrap_or(index);
        self.add(all, anchor.min(index)..=anchor.max(index));
        self.anchor = Some(anchor);
    }

    pub fn add(
        &mut self,
        all: &[Arc<Wallpaper>],
        range: impl std::slice::SliceIndex<[Arc<Wallpaper>], Output = [Arc<Wallpaper>]>,
    ) {
        for wallpaper in all.get(range).into_iter().flatten() {
            let key = wallpaper.key();
            if !self.contains(&key) {
                self.keys.push(key);
            }
        }
    }
}

/// What a menu has to know. The wallpapers themselves are shown elsewhere.
pub struct Menu {
    /// Ids and descriptions, if there is a choice.
    pub screens: Vec<(String, String)>,
    pub playlists: Vec<String>,
}

impl Menu {
    /// Returns what was chosen. All of it can be done in other ways too, which is
    /// what the shortcuts are there to tell.
    pub fn show(
        &self,
        ui: &mut Ui,
        wallpapers: &[Arc<Wallpaper>],
        all_favorites: bool,
        in_grid: bool,
    ) -> Option<Action> {
        ui.set_min_width(210.0);
        let mut chosen = None;
        let mut item = |ui: &mut Ui, icon: &str, text: &str, shortcut: &str, action: Action| {
            let mut button = Button::new(format!("{icon}   {text}"));
            if !shortcut.is_empty() {
                button = button.shortcut_text(shortcut);
            }
            if ui.add(button).clicked() {
                chosen = Some(action);
                ui.close();
            }
        };
        let one = match wallpapers {
            [one] => Some(one),
            _ => None,
        };
        if one.is_some() {
            item(ui, icons::WALLPAPER, "Set as wallpaper", "", Action::Show(None));
            if self.screens.len() > 1 {
                ui.menu_button(format!("{}   Set on", icons::MONITOR), |ui| {
                    for (id, about) in &self.screens {
                        let text = if about.is_empty() { id } else { about };
                        item(ui, icons::MONITOR, text, "", Action::Show(Some(id.clone())));
                    }
                });
            }
            ui.separator();
        }
        let (icon, text) = if all_favorites {
            (icons::HEART_FILLED, "Remove from favorites")
        } else {
            (icons::HEART, "Add to favorites")
        };
        item(ui, icon, text, "F", Action::Favorite);
        ui.menu_button(format!("{}   Add to playlist", icons::LIST_PLUS), |ui| {
            for (index, name) in self.playlists.iter().enumerate() {
                item(ui, icons::LIST_MUSIC, name, "", Action::AddTo(index));
            }
            item(ui, icons::PLUS, "New playlist…", "", Action::AddToNew);
        });
        if in_grid && one.is_some() {
            item(ui, icons::SQUARE_CHECK_BIG, "Select", "Ctrl+Click", Action::Mark);
        }
        if let Some(one) = one.filter(|one| one.kind != Kind::Shader) {
            ui.separator();
            item(ui, icons::FOLDER_OPEN, "Show in folder", "", Action::Reveal);
            if one.page().is_some() {
                item(ui, icons::EXTERNAL_LINK, "Open Workshop page", "", Action::OpenPage);
            }
            if one.is_from_steam() {
                // Steam would only download it again.
                item(ui, icons::TRASH_2, "Unsubscribe in Steam…", "", Action::Unsubscribe);
            }
        }
        if wallpapers.iter().any(|wallpaper| wallpaper.can_be_deleted()) {
            if one.is_none() {
                ui.separator();
            }
            let shortcut = if in_grid { "Del" } else { "" };
            item(ui, icons::TRASH_2, "Move to trash", shortcut, Action::Trash);
        }
        chosen
    }
}

impl App {
    pub fn menu(&self) -> Menu {
        let outputs = self.status.iter().flat_map(|status| &status.outputs);
        let screens = outputs.map(|status| {
            let output = &status.output;
            let about = match output.description.as_str() {
                "" => String::new(),
                about => format!("{about} ({})", output.id),
            };
            (output.id.clone(), about)
        });
        let playlists = &self.settings.desktop.playlists;
        Menu {
            screens: screens.collect(),
            playlists: playlists.iter().map(|playlist| playlist.name.clone()).collect(),
        }
    }

    pub fn is_favorite(&self, key: &str) -> bool {
        self.settings.desktop.favorites.iter().any(|favorite| favorite == key)
    }

    /// Adds those that are missing, or removes all if none is.
    pub fn toggle_favorites(&mut self, keys: &[String]) {
        let missing: Vec<_> = keys.iter().filter(|key| !self.is_favorite(key)).cloned().collect();
        let favorites = &mut self.settings.desktop.favorites;
        if missing.is_empty() {
            favorites.retain(|favorite| !keys.contains(favorite));
        } else {
            favorites.extend(missing);
        }
    }

    fn add_favorites(&mut self, keys: &[String]) {
        if !keys.iter().all(|key| self.is_favorite(key)) {
            self.toggle_favorites(keys);
        }
    }

    /// Whether a click picks a wallpaper instead of opening it.
    pub fn is_marking(&self) -> bool {
        self.adding.is_some() || !self.marks.is_empty()
    }

    fn stop_marking(&mut self) {
        self.marks.clear();
        if let Some(list) = self.adding.take() {
            self.page = Page::Playlists(list);
            self.page_changed();
        }
    }

    pub fn marked(&self) -> Vec<Arc<Wallpaper>> {
        self.marks.keys.iter().filter_map(|key| self.wallpaper(key)).cloned().collect()
    }

    pub fn perform(&mut self, action: Action, wallpapers: &[Arc<Wallpaper>]) {
        let Some(first) = wallpapers.first().cloned() else { return };
        let keys: Vec<_> = wallpapers.iter().map(|wallpaper| wallpaper.key()).collect();
        match action {
            Action::Show(None) => self.show_wallpaper(&Selection::Local(first)),
            Action::Show(Some(output)) => {
                // Only this once, and not whenever something is shown.
                let usual = std::mem::replace(&mut self.look.outputs, vec![output]);
                self.show_wallpaper(&Selection::Local(first));
                self.look.outputs = usual;
            }
            Action::Favorite => self.toggle_favorites(&keys),
            Action::AddTo(index) => self.add_to_playlist(index, &keys),
            Action::AddToNew => self.name_playlist(None, keys),
            Action::Mark => {
                let Page::Library(kind) = self.page else { return };
                let Some(shelf) = self.shelves.get(&kind) else { return };
                let index = shelf.shown().iter().position(|shown| shown.path == first.path);
                if let Some(index) = index {
                    self.marks.toggle(shelf.shown(), index);
                }
                // It is about more than that one.
                return;
            }
            Action::Reveal => {
                let path = first.path.clone();
                self.jobs.run(move |_| match super::reveal(&path) {
                    Ok(()) => Event::Done,
                    Err(error) => Event::Problem(error),
                });
            }
            Action::OpenPage => {
                if let Some(page) = first.page() {
                    self.jobs.context.open_url(egui::OpenUrl::new_tab(page));
                }
            }
            Action::Unsubscribe => {
                self.visited_steam = true;
                let address = format!("steam://url/CommunityFilePage/{}", first.id);
                self.jobs.run(move |_| match super::open(address.as_ref()) {
                    Ok(()) => Event::Done,
                    Err(error) => Event::Problem(format!("Could not open Steam: {error}")),
                });
            }
            Action::Trash => self.trash(wallpapers),
        }
        self.marks.clear();
    }

    fn trash(&mut self, wallpapers: &[Arc<Wallpaper>]) {
        let gone = wallpapers.iter().filter(|wallpaper| wallpaper.can_be_deleted());
        let paths: Vec<PathBuf> = gone.map(|wallpaper| wallpaper.path.clone()).collect();
        match wallpapers.len() - paths.len() {
            0 => {}
            1 => self.toast(true, "One of them stays, because Steam would download it again."),
            kept => {
                let text = format!("{kept} of them stay, because Steam would download them again.");
                self.toast(true, text);
            }
        }
        if paths.is_empty() {
            return;
        }
        self.jobs.run(move |_| Event::Trashed(library::delete(&paths).map(|()| paths)));
    }

    pub fn trashed(&mut self, result: Result<Vec<PathBuf>, String>) {
        match result {
            Ok(paths) => {
                self.shelves.values_mut().for_each(|shelf| shelf.remove(&paths));
                let is_gone = |selection: &Selection| matches!(selection, Selection::Local(w) if paths.contains(&w.path));
                if self.selection.as_ref().is_some_and(is_gone) {
                    // It has nowhere to fly back to.
                    self.viewer.leave();
                }
                self.toast(
                    false,
                    match paths.len() {
                        1 => "Moved to the trash.".into(),
                        count => format!("{count} wallpapers moved to the trash."),
                    },
                );
            }
            Err(error) => {
                self.toast(true, error);
                // Some of them may be gone all the same.
                self.rescan_later();
            }
        }
    }

    /// The keys that do something with the wallpaper that is focused or pointed at.
    pub fn grid_keys(&mut self, context: &Context, kind: Kind, at: Option<usize>) {
        if self.viewer.open || super::is_typing(context) || egui::Popup::is_any_open(context) {
            return;
        }
        let pressed = |key| context.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        if self.is_marking() && pressed(Key::Escape) {
            return self.stop_marking();
        }
        let Some(shelf) = self.shelves.get(&kind) else { return };
        let everything = KeyboardShortcut::new(Modifiers::COMMAND, Key::A);
        if context.input_mut(|input| input.consume_shortcut(&everything)) {
            return self.marks.add(shelf.shown(), ..);
        }
        let wallpapers = match at.and_then(|index| shelf.shown().get(index)) {
            _ if !self.marks.is_empty() => self.marked(),
            Some(wallpaper) => vec![wallpaper.clone()],
            None => return,
        };
        if pressed(Key::F) {
            let keys: Vec<_> = wallpapers.iter().map(|wallpaper| wallpaper.key()).collect();
            self.toggle_favorites(&keys);
        } else if pressed(Key::Delete) && wallpapers.iter().any(|w| w.can_be_deleted()) {
            self.perform(Action::Trash, &wallpapers);
        }
    }

    /// Takes the place of what is on the screen while something is marked.
    pub fn show_marks(&mut self, context: &Context, shown: bool) {
        if let Some(list) = self.adding {
            return self.show_adding(context, shown, list);
        }
        let shown = shown && !self.marks.is_empty();
        let mut chosen = None;
        floating(context, Id::new("marks"), shown, |ui| {
            let wallpapers = self.marked();
            let count = match wallpapers.len() {
                1 => "1 selected".into(),
                count => format!("{count} selected"),
            };
            ui.add_space(8.0);
            ui.label(style::bold(count, 14.0));
            ui.add_space(10.0);
            let all = wallpapers.iter().all(|wallpaper| self.is_favorite(&wallpaper.key()));
            let (icon, about) = if all {
                (icons::HEART_FILLED, "Remove from favorites")
            } else {
                (icons::HEART, "Add to favorites")
            };
            if style::icon_button(ui, icon, about).clicked() {
                chosen = Some((Action::Favorite, wallpapers.clone()));
            }
            let menu = self.menu();
            let button = style::icon_button(ui, icons::LIST_PLUS, "Add to playlist");
            egui::Popup::menu(&button).show(|ui| {
                ui.set_min_width(180.0);
                for (index, name) in menu.playlists.iter().enumerate() {
                    if ui.button(format!("{}   {name}", icons::LIST_MUSIC)).clicked() {
                        chosen = Some((Action::AddTo(index), wallpapers.clone()));
                    }
                }
                if ui.button(format!("{}   New playlist…", icons::PLUS)).clicked() {
                    chosen = Some((Action::AddToNew, wallpapers.clone()));
                }
            });
            if wallpapers.iter().any(|wallpaper| wallpaper.can_be_deleted())
                && style::icon_button(ui, icons::TRASH_2, "Move to trash").clicked()
            {
                chosen = Some((Action::Trash, wallpapers.clone()));
            }
            if style::icon_button(ui, icons::X, "Select nothing").clicked() {
                self.marks.clear();
            }
        });
        if let Some((action, wallpapers)) = chosen {
            self.perform(action, &wallpapers);
        }
    }

    /// The same place while wallpapers are picked for a playlist.
    fn show_adding(&mut self, context: &Context, shown: bool, list: List) {
        let (mut done, mut cancelled) = (false, false);
        let count = self.marks.keys.len();
        let mut name = self.playlist_name(list).to_string();
        if name.chars().count() > 24 {
            name = name.chars().take(23).chain(['…']).collect();
        }
        floating(context, Id::new("marks"), shown, |ui| {
            ui.add_space(8.0);
            let text = match count {
                0 => format!("Pick wallpapers for {name}"),
                count => format!("{count} for {name}"),
            };
            ui.label(style::bold(text, 14.0));
            ui.add_space(10.0);
            done = style::primary_button(ui, count > 0, icons::CHECK, "Add").clicked();
            cancelled = style::icon_button(ui, icons::X, "Cancel").clicked();
        });
        if done {
            let keys = self.marks.keys.clone();
            match list {
                List::Own(index) => self.add_to_playlist(index, &keys),
                _ => self.add_favorites(&keys),
            }
        }
        if done || cancelled {
            self.stop_marking();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn marking_ranges() {
        let all: Vec<_> = (0..6)
            .map(|n| Arc::new(Wallpaper::from_file(Path::new(&format!("/{n}.png")))))
            .collect();
        let mut marks = Marks::default();
        let text = |marks: &Marks| marks.keys.concat().replace(".png", "").replace('/', "");
        marks.toggle(&all, 3);
        marks.extend_to(&all, 1);
        assert_eq!(text(&marks), "312");
        // From where it started, not from where it ended.
        marks.extend_to(&all, 4);
        assert_eq!(text(&marks), "3124");
        marks.toggle(&all, 2);
        assert_eq!(text(&marks), "314");
        marks.toggle(&all, 99);
        marks.add(&all, ..);
        assert_eq!(marks.keys.len(), 6);
    }
}

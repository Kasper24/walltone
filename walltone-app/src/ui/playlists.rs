//! Wallpapers that belong together, and change every now and then.

use super::details::{screen_map, transition_controls};
use super::grid::{self, Look};
use super::pictures::Origin;
use super::slider::Slider;
use super::style::{self, card, choice, row};
use super::{icons, App, Page, Selection};
use crate::events::{Event, Pick};
use crate::library::{Kind, Wallpaper};
use crate::settings::{Playlist, Timing};
use egui::{
    pos2, vec2, Color32, Context, Key, Modifiers, Rect, Sense, Shadow, Ui, WidgetInfo, WidgetType,
};
use std::sync::Arc;
use walltone_protocol::{PlaylistStyle, Request, Scaling, Target, TransitionKind};

/// Which playlist it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Favorites,
    /// All images and videos there are.
    Everything,
    /// One from the settings.
    Own(usize),
}

const FAVORITES: &str = "Favorites";
const EVERYTHING: &str = "Images & videos";

/// What somebody did with one of the wallpapers in a playlist.
enum Change {
    Remove(usize),
    /// Before the one that has the second place now.
    Move(usize, usize),
    Open(usize, Rect),
}

/// While somebody thinks of a name.
pub struct Naming {
    text: String,
    /// The one that gets a new name. Otherwise it is for a new playlist.
    index: Option<usize>,
    /// What to put into the new one.
    keys: Vec<String>,
}

fn seconds(timing: Timing) -> u64 {
    (timing.minutes * 60.0).round().max(1.0) as u64
}

/// Others may be in between that cannot be found at the moment.
fn move_before(keys: &mut Vec<String>, key: &str, before: Option<&str>) {
    if before == Some(key) {
        return;
    }
    let Some(from) = keys.iter().position(|item| item == key) else { return };
    let key = keys.remove(from);
    let to = before.and_then(|before| keys.iter().position(|item| item == before));
    keys.insert(to.unwrap_or(keys.len()), key);
}

impl App {
    pub fn playlist_name(&self, list: List) -> &str {
        match list {
            List::Favorites => FAVORITES,
            List::Everything => EVERYTHING,
            List::Own(index) => {
                self.settings.desktop.playlists.get(index).map_or("", |own| own.name.as_str())
            }
        }
    }

    /// The one that decides what is on the screen.
    fn playing(&self) -> Option<List> {
        self.status.as_ref()?.playlist.as_ref()?;
        let own = (0..self.settings.desktop.playlists.len()).map(List::Own);
        let mut all = [List::Favorites, List::Everything].into_iter().chain(own);
        all.find(|list| self.playlist_name(*list) == self.settings.desktop.playing)
    }

    /// Where to go first.
    pub fn first_playlist(&self) -> List {
        self.playing().unwrap_or(if self.settings.desktop.favorites.is_empty() {
            List::Everything
        } else {
            List::Favorites
        })
    }

    pub fn playlist_tabs(&mut self, ui: &mut Ui) {
        let own: Vec<_> = self.settings.desktop.playlists.iter().map(|p| p.name.clone()).collect();
        let playing = self.playing();
        let icon = |list, icon| if playing == Some(list) { icons::PLAY } else { icon };
        let mut all = vec![
            (List::Favorites, icons::HEART, FAVORITES),
            (List::Everything, icons::IMAGES, EVERYTHING),
        ];
        let own = own.iter().enumerate();
        all.extend(own.map(|(index, name)| (List::Own(index), icons::LIST_MUSIC, name.as_str())));
        let all: Vec<_> = all
            .into_iter()
            .map(|(list, usual, name)| (Page::Playlists(list), icon(list, usual), name))
            .collect();
        style::pills(ui, "playlists", &mut self.page, &all);
    }

    /// Everything that is in it, as far as it is still there.
    fn playlist_items(&self, list: List) -> Vec<Arc<Wallpaper>> {
        let find = |keys: &[String]| {
            keys.iter().filter_map(|key| self.wallpaper(key)).cloned().collect::<Vec<_>>()
        };
        let desktop = &self.settings.desktop;
        match list {
            List::Favorites => find(&desktop.favorites),
            List::Everything => {
                let shelves = [Kind::Image, Kind::Video].into_iter();
                let shelves = shelves.filter_map(|kind| self.shelves.get(&kind));
                shelves.flat_map(|shelf| &shelf.all).cloned().collect()
            }
            List::Own(index) => {
                desktop.playlists.get(index).map_or_else(Vec::new, |own| find(&own.items))
            }
        }
    }

    pub fn playlists_page(&mut self, ui: &mut Ui, list: List) {
        self.scan_for_playlists();
        let items = self.playlist_items(list);
        let running = self.status.as_ref().and_then(|status| status.playlist.as_ref());
        let running = running.filter(|_| self.playing() == Some(list));
        let running = running.map(|running| (running.current.clone(), running.count));
        // Continue with what is running already.
        if let (None, Some(status)) = (&self.styled, &self.status) {
            if let Some(running) = &status.playlist {
                let style = &running.playlist.style;
                self.look.scaling = style.scaling;
                self.look.transition = style.transition.clone();
                self.look.effects.clone_from(&style.effects);
                self.look.outputs = style.outputs.iter().map(|target| target.id.clone()).collect();
            }
            self.styled = Some(());
        }

        let current = self.current.as_ref().filter(|_| running.is_some());
        let others = items.iter().filter(|w| current.is_none_or(|current| current.path != w.path));
        let covers: Vec<_> = current.into_iter().chain(others).take(7).cloned().collect();
        egui::ScrollArea::vertical().id_salt(self.playlist_name(list)).auto_shrink(false).show(
            ui,
            |ui| {
                self.cover_flow(ui, &covers);
                self.playlist_buttons(ui, list, running.as_ref(), &items);
                ui.add_space(18.0);
                style::columns(ui, 2, |ui, column| {
                    if column == 0 {
                        self.playlist_contents(ui, list, &items);
                    } else {
                        self.playlist_options(ui, list);
                    }
                });
                // Not below what floats there.
                ui.add_space(110.0);
            },
        );
    }

    fn timing(&mut self, list: List) -> &mut Timing {
        let desktop = &mut self.settings.desktop;
        match list {
            List::Own(index) if index < desktop.playlists.len() => {
                &mut desktop.playlists[index].timing
            }
            _ => &mut desktop.timing,
        }
    }

    fn playlist_buttons(
        &mut self,
        ui: &mut Ui,
        list: List,
        running: Option<&(Option<String>, usize)>,
        items: &[Arc<Wallpaper>],
    ) {
        let minutes = self.timing(list).minutes;
        let folders = match list {
            List::Own(index) => {
                self.settings.desktop.playlists.get(index).map_or(0, |own| own.folders.len())
            }
            _ => 0,
        };
        let (title, about) = match running {
            Some((current, count)) => {
                let name = current.as_deref().map(|path| self.name_of(path));
                (name.unwrap_or_default(), format!("One of {count}"))
            }
            None if items.is_empty() && self.shelves.values().any(|shelf| shelf.scanning) => {
                ("Looking for your wallpapers…".into(), String::new())
            }
            None if items.is_empty() && folders == 0 => {
                ("Nothing in here yet".into(), "Add some wallpapers to get started.".into())
            }
            None => (
                format!("A new wallpaper every {}", duration(minutes)),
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
                for (icon, about) in [
                    (icons::SKIP_BACK, "Previous"),
                    (icons::SQUARE, "Stop"),
                    (icons::SKIP_FORWARD, "Next"),
                ] {
                    if style::icon_button(ui, icon, about).clicked() {
                        match about {
                            "Previous" => self.service.send(Request::Previous),
                            "Next" => self.service.send(Request::Next),
                            _ => self.stop_playlist(),
                        }
                    }
                }
            }
            // Everything else is changed while it runs.
            let is_new = running.is_none();
            let text = if is_new { "Play" } else { "Apply and start over" };
            let enabled = !items.is_empty() || folders > 0;
            if (is_new || self.has_other_look())
                && style::primary_button(ui, enabled, icons::PLAY, text).clicked()
            {
                self.play_list(list, items);
            }
            if let List::Own(index) = list {
                if style::icon_button(ui, icons::PENCIL, "Rename").clicked() {
                    self.name_playlist(Some(index), Vec::new());
                }
                if style::icon_button(ui, icons::TRASH_2, "Delete this playlist").clicked() {
                    self.delete_playlist(index);
                }
            }
        });
    }

    fn playlist_contents(&mut self, ui: &mut Ui, list: List, items: &[Arc<Wallpaper>]) {
        let title = match items.len() {
            0 => "Wallpapers".into(),
            1 => "1 wallpaper".into(),
            count => format!("{count} wallpapers"),
        };
        let in_order = list != List::Everything && !self.timing(list).shuffle;
        let mut change = None;
        let mut adding = false;
        card(ui, &title, |ui| {
            match list {
                List::Everything => {
                    ui.weak("Everything from the image and video folders in the settings.");
                }
                _ if !items.is_empty() => {}
                List::Favorites => {
                    ui.weak("Click the heart on a wallpaper in your library, or press F.");
                }
                List::Own(_) => {
                    ui.weak("Pick some from your library, or drop files here.");
                }
            }
            change = self.small_tiles(ui, items, list != List::Everything, in_order);
            if in_order && items.len() > 1 {
                ui.weak("Drag them to change the order.");
            }
            let mut add = |ui: &mut Ui| {
                let text = "Add wallpapers…";
                adding = style::button(ui, true, icons::PLUS, text, None).clicked();
            };
            if list != List::Everything {
                ui.add_space(6.0);
            }
            if list == List::Favorites {
                add(ui);
            }
            if let List::Own(index) = list {
                let jobs = &self.jobs;
                let Some(own) = self.settings.desktop.playlists.get_mut(index) else { return };
                if !own.folders.is_empty() {
                    ui.weak("And everything in these folders:");
                }
                super::settings::path_list(ui, &mut own.folders, |ui| {
                    add(ui);
                    let (icon, text) = (icons::FOLDER_PLUS, "Add a folder…");
                    if style::button(ui, true, icon, text, None).clicked() {
                        jobs.pick_folder(Pick::PlaylistFolder(index));
                    }
                });
            }
        });
        if adding {
            self.adding = Some(list);
            self.page = Page::Library(self.last_library);
            return self.page_changed();
        }
        let keys = match list {
            List::Favorites => &mut self.settings.desktop.favorites,
            List::Own(index) if index < self.settings.desktop.playlists.len() => {
                &mut self.settings.desktop.playlists[index].items
            }
            _ => &mut Vec::new(),
        };
        match change {
            Some(Change::Remove(index)) => {
                let key = items[index].key();
                keys.retain(|item| *item != key);
            }
            Some(Change::Move(from, to)) => {
                let before = items.get(to).map(|wallpaper| wallpaper.key());
                move_before(keys, &items[from].key(), before.as_deref());
            }
            Some(Change::Open(index, rect)) => {
                self.select(Selection::Local(items[index].clone()), Some(rect), None);
            }
            None => {}
        }
    }

    fn small_tiles(
        &mut self,
        ui: &mut Ui,
        items: &[Arc<Wallpaper>],
        removable: bool,
        movable: bool,
    ) -> Option<Change> {
        const GAP: f32 = 8.0;
        let mut change = None;
        if items.is_empty() {
            return None;
        }
        let columns = ((ui.available_width() + GAP) / (104.0 + GAP)).floor().max(2.0);
        let width = (ui.available_width() - GAP * (columns - 1.0)) / columns;
        let size = vec2(width, (width * 0.625).round());
        let columns = columns as usize;
        let rows = items.len().div_ceil(columns) as f32;
        let height = rows * (size.y + GAP) - GAP;
        let all = vec2(ui.available_width(), height.min(4.6 * (size.y + GAP)));
        // Many of them would push everything else away.
        egui::ScrollArea::vertical().id_salt("tiles").max_height(all.y).show(ui, |ui| {
            let (area, _) = ui.allocate_exact_size(vec2(all.x, height), Sense::hover());
            let place_of = |index: usize| {
                let step = vec2((index % columns) as f32, (index / columns) as f32);
                Rect::from_min_size(area.min + step * (size + vec2(GAP, GAP)), size)
            };
            let sense = if movable { Sense::click_and_drag() } else { Sense::click() };
            let mut held = None;
            for (index, wallpaper) in items.iter().enumerate() {
                let rect = place_of(index);
                let id = ui.id().with(("tile", &wallpaper.path));
                // One that is held must not get lost when it is scrolled away.
                if !ui.is_rect_visible(rect) && !ui.ctx().is_being_dragged(id) {
                    continue;
                }
                let response = ui.interact(rect, id, sense);
                let name = &wallpaper.name;
                response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
                let is_held = response.dragged() || response.drag_stopped();
                let dragging = ui.input(|input| input.pointer.is_decidedly_dragging());
                let hovered = ui.rect_contains_pointer(rect) && !dragging;
                let zoom = 1.0 + 0.07 * style::ease(ui, id.with("hover"), hovered, 0.15);
                let opacity = if is_held { 0.3 } else { 1.0 };
                let look = Look { zoom, opacity, ..Look::rounded(9) };
                let origin = Origin::Local(wallpaper.clone());
                grid::paint_picture(ui, &mut self.pictures, &origin, 320, rect, look);
                style::focus_ring(ui, &response, rect, 9);
                if is_held {
                    held = response.interact_pointer_pos().map(|at| (index, at, origin));
                    if response.drag_stopped() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
                    }
                }
                if movable && response.has_focus() {
                    let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::ALT, key));
                    if pressed(Key::ArrowLeft) && index > 0 {
                        change = Some(Change::Move(index, index - 1));
                    } else if pressed(Key::ArrowRight) && index + 1 < items.len() {
                        change = Some(Change::Move(index, index + 2));
                    }
                }
                if removable {
                    // The same without dragging.
                    response.context_menu(|ui| {
                        let mut entry = |ui: &mut Ui, icon: &str, text: &str, what| {
                            if ui.button(format!("{icon}   {text}")).clicked() {
                                change = Some(what);
                            }
                        };
                        if movable && index > 0 {
                            let what = Change::Move(index, 0);
                            entry(ui, icons::SKIP_BACK, "Move to the start", what);
                        }
                        if movable && index + 1 < items.len() {
                            let what = Change::Move(index, items.len());
                            entry(ui, icons::SKIP_FORWARD, "Move to the end", what);
                        }
                        entry(ui, icons::X, "Remove", Change::Remove(index));
                    });
                }
                if removable && (hovered || response.has_focus()) && held.is_none() {
                    let place = Rect::from_center_size(
                        rect.right_top() + vec2(-16.0, 16.0),
                        vec2(24.0, 24.0),
                    );
                    let about = "Remove from this playlist";
                    let id = id.with("remove");
                    if style::icon_button_at(ui, place, id, icons::X, about).clicked() {
                        change = Some(Change::Remove(index));
                        continue;
                    }
                }
                let clicked = response.clicked();
                if !is_held {
                    response.on_hover_text(name);
                }
                if clicked {
                    change = Some(Change::Open(index, rect));
                }
            }
            let Some((from, at, origin)) = held else { return };
            // Between the two that are closest.
            let row = ((at.y - area.top()) / (size.y + GAP)).floor().clamp(0.0, rows - 1.0);
            let column = ((at.x - area.left()) / (size.x + GAP)).round().max(0.0) as usize;
            let column = column.min(columns);
            let to = (row as usize * columns + column).min(items.len());
            let next_to = place_of(to.saturating_sub(usize::from(column == columns)));
            let x = if column == columns {
                next_to.right() + GAP / 2.0
            } else {
                next_to.left() - GAP / 2.0
            };
            let x = x.clamp(ui.clip_rect().left() + 1.5, ui.clip_rect().right() - 1.5);
            if to != from && to != from + 1 {
                let line = egui::Stroke::new(3.0_f32, style::palette(ui).accent);
                ui.painter().vline(x, next_to.y_range(), line);
            }
            if ui.input(|input| input.pointer.any_released()) {
                if to != from && to != from + 1 {
                    change = Some(Change::Move(from, to));
                }
                return;
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            let seen = ui.clip_rect();
            let by = if at.y < seen.top() + 16.0 {
                6.0
            } else if at.y > seen.bottom() - 16.0 {
                -6.0
            } else {
                0.0
            };
            if by != 0.0 && seen.height() < height {
                ui.scroll_with_delta(vec2(0.0, by));
                ui.ctx().request_repaint();
            }
            let layer = egui::LayerId::new(egui::Order::Tooltip, ui.id().with("held"));
            let mut above = ui.new_child(egui::UiBuilder::new().layer_id(layer));
            above.set_clip_rect(ui.ctx().content_rect());
            let (rect, look) = (Rect::from_center_size(at, size), Look::rounded(9));
            grid::paint_picture(&above, &mut self.pictures, &origin, 320, rect, look);
        });
        change
    }

    fn playlist_options(&mut self, ui: &mut Ui, list: List) {
        card(ui, "How", |ui| {
            let timing = self.timing(list);
            row(ui, "Change every", |ui| {
                let slider = Slider::new(&mut timing.minutes, 0.25..=1440.0).logarithmic();
                ui.add(slider.text(duration, parse_duration));
            });
            row(ui, "Order", |ui| {
                let all =
                    [(true, icons::SHUFFLE, "Shuffle"), (false, icons::ARROW_UP_DOWN, "In order")];
                style::segmented(ui, "order", &mut timing.shuffle, &all, 240.0);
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

    // ---- changing them --------------------------------------------------

    pub fn add_to_playlist(&mut self, index: usize, keys: &[String]) {
        let Some(playlist) = self.settings.desktop.playlists.get_mut(index) else { return };
        let before = playlist.items.len();
        for key in keys {
            if !playlist.items.contains(key) {
                playlist.items.push(key.clone());
            }
        }
        let text = match playlist.items.len() - before {
            0 => format!("Already in {}.", playlist.name),
            1 => format!("Added to {}.", playlist.name),
            count => format!("{count} wallpapers added to {}.", playlist.name),
        };
        self.toast(false, text);
    }

    /// Asks for the name of a new playlist, or for another one.
    pub fn name_playlist(&mut self, index: Option<usize>, keys: Vec<String>) {
        let old = index.map(|index| self.playlist_name(List::Own(index)).to_string());
        self.naming = Some(Naming { text: old.unwrap_or_default(), index, keys });
    }

    fn delete_playlist(&mut self, index: usize) {
        if self.playing() == Some(List::Own(index)) {
            self.stop_playlist();
        }
        self.settings.desktop.playlists.remove(index);
        // The wallpapers are all still there.
        self.page = Page::Playlists(self.first_playlist());
        self.page_changed();
    }

    /// People tell them apart by their names, and so does the one that is playing.
    fn free_name(&self, wanted: &str, except: Option<usize>) -> String {
        let own = self.settings.desktop.playlists.iter().enumerate();
        let own = own.filter(|(index, _)| Some(*index) != except).map(|(_, own)| own.name.as_str());
        let taken: Vec<_> = own.chain([FAVORITES, EVERYTHING]).collect();
        let is_free = |name: &str| !taken.iter().any(|taken| taken.eq_ignore_ascii_case(name));
        let numbered = (2..).map(|number| format!("{wanted} {number}"));
        let mut names = std::iter::once(wanted.to_string()).chain(numbered);
        names.find(|name| is_free(name)).unwrap_or_default()
    }

    pub fn naming_dialog(&mut self, context: &Context) {
        let Some(naming) = &mut self.naming else { return };
        let (mut done, mut close) = (false, false);
        let frame = egui::Frame::popup(&context.style()).inner_margin(20);
        let modal = egui::Modal::new("naming".into()).frame(frame).show(context, |ui| {
            ui.set_width(320.0);
            ui.spacing_mut().item_spacing.y = 12.0;
            let is_new = naming.index.is_none();
            ui.heading(if is_new { "New playlist" } else { "Rename the playlist" });
            let edit = egui::TextEdit::singleline(&mut naming.text)
                .hint_text("Name")
                .char_limit(60)
                .desired_width(f32::INFINITY)
                .margin(vec2(12.0, 9.0));
            let response = ui.add(edit);
            if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                done = true;
            } else if !response.has_focus() && ui.memory(|memory| memory.focused().is_none()) {
                response.request_focus();
            }
            ui.columns(2, |columns| {
                let width = Some(columns[0].available_width());
                let text = if is_new { "Create" } else { "Rename" };
                let enabled = !naming.text.trim().is_empty();
                let button = |ui: &mut Ui| {
                    style::primary_button_sized(ui, enabled, icons::CHECK, text, width)
                };
                done |= button(&mut columns[0]).clicked();
                close = style::button(&mut columns[1], true, "", "Cancel", width).clicked();
            });
        });
        if done && !naming.text.trim().is_empty() {
            self.named();
        } else if close || modal.should_close() {
            self.naming = None;
        }
    }

    fn named(&mut self) {
        let Some(Naming { text, index, keys }) = self.naming.take() else { return };
        let name = self.free_name(text.trim(), index);
        let desktop = &mut self.settings.desktop;
        if let Some(own) = index.and_then(|index| desktop.playlists.get_mut(index)) {
            if desktop.playing == own.name {
                desktop.playing.clone_from(&name);
            }
            own.name = name;
            return;
        }
        let index = desktop.playlists.len();
        desktop.playlists.push(Playlist { name, timing: desktop.timing, ..Playlist::default() });
        if keys.is_empty() {
            self.page = Page::Playlists(List::Own(index));
            self.page_changed();
        } else {
            // There may be more to add from where they are.
            self.add_to_playlist(index, &keys);
        }
    }

    // ---- playing --------------------------------------------------------

    fn playlist_paths(&self, list: List, items: &[Arc<Wallpaper>]) -> Vec<String> {
        let sources = &self.settings.wallpaper_sources;
        let mut paths: Vec<_> = match list {
            // Files that are added later belong to it as well.
            List::Everything => {
                sources.image_folders.iter().chain(&sources.video_folders).cloned().collect()
            }
            _ => items.iter().map(|w| w.path.to_string_lossy().into_owned()).collect(),
        };
        if let List::Own(index) = list {
            let own = self.settings.desktop.playlists.get(index);
            paths.extend(own.into_iter().flat_map(|own| &own.folders).cloned());
        }
        paths.retain(|path| !path.trim().is_empty());
        let expand = |path: &String| crate::library::expand_home(path).to_string_lossy().into();
        paths.iter().map(expand).collect()
    }

    fn playlist_style(&self) -> PlaylistStyle {
        let target = |id: &String| Target { id: id.clone(), scaling: None };
        PlaylistStyle {
            outputs: self.look.outputs.iter().map(target).collect(),
            scaling: self.look.scaling,
            transition: self.look.transition.clone(),
            effects: self.look.effects.clone(),
        }
    }

    /// Whether what is running looks different from what was chosen here.
    fn has_other_look(&self) -> bool {
        let running = self.status.as_ref().and_then(|status| status.playlist.as_ref());
        running.is_some_and(|running| running.playlist.style != self.playlist_style())
    }

    fn play_list(&mut self, list: List, items: &[Arc<Wallpaper>]) {
        let timing = *self.timing(list);
        let playlist = walltone_protocol::Playlist {
            items: self.playlist_paths(list, items),
            interval_secs: seconds(timing),
            shuffle: timing.shuffle,
            style: self.playlist_style(),
        };
        self.followed = None;
        self.settings.desktop.transition = self.look.transition.clone();
        self.settings.desktop.playing = self.playlist_name(list).into();
        self.start_playlist(playlist);
    }

    /// Tells the daemon when what is running has been changed.
    pub fn follow_playlist(&mut self) {
        let Some(list) = self.playing() else {
            self.followed = None;
            return;
        };
        let timing = *self.timing(list);
        let desktop = &self.settings.desktop;
        let sources = &self.settings.wallpaper_sources;
        let (items, folders) = match list {
            List::Favorites => (desktop.favorites.clone(), Vec::new()),
            List::Everything => {
                let all = sources.image_folders.iter().chain(&sources.video_folders);
                (Vec::new(), all.cloned().collect())
            }
            List::Own(index) => {
                let own = &desktop.playlists[index];
                (own.items.clone(), own.folders.clone())
            }
        };
        let wanted = Playlist { name: String::new(), items, folders, timing };
        if self.followed.is_none() {
            self.followed = Some(wanted);
            return;
        }
        if self.followed.as_ref() == Some(&wanted) {
            return;
        }
        // One from before an update would not understand.
        let Some(status) = self.status.as_ref().filter(|status| status.protocol >= 3) else {
            return;
        };
        let Some(style) = status.playlist.as_ref().map(|running| running.playlist.style.clone())
        else {
            return;
        };
        if !self.scan_for_playlists() {
            // Once everything has been found.
            return;
        }
        self.followed = Some(wanted);
        let items = self.playlist_paths(list, &self.playlist_items(list));
        if items.is_empty() {
            return self.stop_playlist();
        }
        let (interval_secs, shuffle) = (seconds(timing), timing.shuffle);
        let playlist = walltone_protocol::Playlist { items, interval_secs, shuffle, style };
        self.service.send(Request::UpdatePlaylist(playlist));
    }

    /// Returns whether everything that can be in a playlist is known.
    fn scan_for_playlists(&mut self) -> bool {
        let mut done = true;
        for kind in [Kind::Image, Kind::Video, Kind::Project, Kind::Shader] {
            if !self.shelves.get(&kind).is_some_and(|shelf| shelf.scanned) {
                self.scan(kind);
                done = false;
            }
        }
        done
    }

    fn start_playlist(&mut self, playlist: walltone_protocol::Playlist) {
        // Scenes would cover it, or be covered by it.
        let outputs: Vec<String> = playlist.style.outputs.iter().map(|t| t.id.clone()).collect();
        let last = &mut self.settings.internal.last_wallpaper;
        last.retain(|output, _| !outputs.is_empty() && !outputs.contains(output));
        // It asks for scenes with what is in the settings.
        self.save();
        let screens = crate::engine::remembered(&self.settings.internal.last_wallpaper, &[]);
        let assets = self.settings.wallpaper_sources.wallpaper_engine_assets_folder.clone();
        let service = self.service.clone();
        self.jobs.run(move |_| {
            let ended = match crate::engine::is_running() {
                true => crate::engine::show(&screens, &assets),
                false => Ok(()),
            };
            // Not before that, or the first scene would be ended too.
            service.send(Request::Playlist(playlist));
            ended.map_or_else(Event::Problem, |()| Event::Done)
        });
        self.update_active();
    }

    /// What is on the screen stays there.
    fn stop_playlist(&mut self) {
        let running = self.status.as_ref().and_then(|status| status.playlist.as_ref());
        let shown = running.and_then(|running| {
            let folder = std::path::PathBuf::from(running.current.as_ref()?);
            let scene = Wallpaper::from_project(&folder).ok()?;
            let ids: Vec<_> =
                running.playlist.style.outputs.iter().map(|target| target.id.clone()).collect();
            Some((scene, ids))
        });
        if let Some((scene, mut outputs)) = shown {
            if outputs.is_empty() {
                let all = self.status.iter().flat_map(|status| &status.outputs);
                outputs = all.map(|status| status.output.id.clone()).collect();
            }
            // Only we can bring this back when the computer starts the next time.
            let look = self.settings.desktop.looks.get(&scene.key()).cloned().unwrap_or_default();
            let saved = crate::apply::saved_scene(&scene, &look, &outputs);
            let last = &mut self.settings.internal.last_wallpaper;
            last.extend(outputs.into_iter().map(|output| (output, saved.clone())));
        }
        self.service.send(Request::StopPlaylist);
    }

    /// What something from a playlist is called in the library.
    fn name_of(&self, path: &str) -> String {
        let place = std::path::Path::new(path);
        // The names of folders are ids.
        let id = place.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let known = self.wallpaper(path).or_else(|| self.wallpaper(id));
        let known = known.filter(|wallpaper| wallpaper.path == place);
        known.map_or_else(|| name_of(path), |wallpaper| wallpaper.name.clone())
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
    fn moving_past_what_is_missing() {
        let moved = |key, before| {
            let mut keys = ["a", "gone", "b", "c"].map(String::from).to_vec();
            move_before(&mut keys, key, before);
            keys.join(" ")
        };
        assert_eq!(moved("c", Some("a")), "c a gone b");
        assert_eq!(moved("a", Some("c")), "gone b a c");
        assert_eq!(moved("a", None), "gone b c a");
        assert_eq!(moved("b", Some("b")), "a gone b c");
        assert_eq!(moved("x", Some("b")), "a gone b c");
    }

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

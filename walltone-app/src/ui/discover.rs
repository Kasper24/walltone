//! Wallpapers from the internet.

use super::details;
use super::grid::{self, Card, Options};
use super::panel::{self, Extra};
use super::pictures::Origin;
use super::settings::Part;
use super::style;
use super::{icons, App, Page, SearchBar, Searched, Selection};
use crate::api::{Chosen, Filter, Input, Item, Kind, Provider, Query};
use crate::events::Event;
use crate::library;
use egui::{Color32, Ui};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What a right click offers.
enum Menu {
    Show,
    Download,
    OpenPage,
}

/// How long after the last change in the menu to search, while it stays open.
pub const PAUSE: Duration = Duration::from_millis(600);

#[derive(Default)]
pub struct Search {
    text: String,
    chosen: Chosen,
    /// What the results are for.
    query: Query,
    /// Counts searches, to recognize late answers.
    pub serial: u64,
    items: Vec<Arc<Item>>,
    total: u64,
    next: Option<u32>,
    loading: bool,
    /// When a filter was changed in the menu.
    edited: Option<Instant>,
    error: Option<String>,
    started: bool,
}

impl Search {
    #[cfg(test)]
    pub fn started(serial: u64) -> Self {
        Self { serial, started: true, loading: true, ..Self::default() }
    }

    #[cfg(all(test, unix))]
    pub fn chosen(&self) -> &Chosen {
        &self.chosen
    }

    #[cfg(test)]
    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// The filters of the last search.
    #[cfg(test)]
    pub fn searched(&self) -> &Chosen {
        &self.query.chosen
    }

    /// How much was found, for people to read.
    fn count(&self) -> Option<String> {
        let found = self.started && self.error.is_none() && !(self.loading && self.total == 0);
        found.then(|| match self.total {
            1 => "1 result".into(),
            total => format!("{} results", thousands(total)),
        })
    }

    pub fn items(&self) -> &[Arc<Item>] {
        &self.items
    }

    /// Forgets everything, and ignores answers that are still on the way.
    pub fn reset(&mut self) {
        *self = Self { serial: self.serial + 1, ..Self::default() };
    }

    /// Takes over the words and the filters of a search in the other half of a site.
    /// Tells whether what was found before is of no use any more.
    fn follow(&mut self, other: &Self, from: Provider, to: Provider) -> bool {
        self.text.clone_from(&other.text);
        let known = |filter: &&Filter| from.filters().iter().any(|f| f.key == filter.key);
        for Filter { key, .. } in to.filters().iter().filter(known) {
            match other.chosen.get(key) {
                Some(values) => self.chosen.insert(key, values.clone()),
                None => self.chosen.remove(key),
            };
        }
        self.started && (self.text != self.query.text || self.chosen != self.query.chosen)
    }

    pub fn receive(&mut self, result: Result<crate::api::Page, String>) {
        self.loading = false;
        match result {
            Ok(page) => {
                self.total = page.total;
                self.next = page.next;
                // Results move while people upload, so they can come up twice.
                for item in page.items {
                    if !self.items.iter().any(|known| known.id == item.id) {
                        self.items.push(Arc::new(item));
                    }
                }
            }
            Err(error) => self.error = Some(error),
        }
    }
}

impl App {
    /// Starts over with what is in the search box, or loads the next page.
    pub fn search(&mut self, provider: Provider, page: u32) {
        let key = match provider.key() {
            Some(name) => match self.keys.get(name) {
                Some(Ok(Some(key))) => key.clone(),
                _ => return,
            },
            None => String::new(),
        };
        let search = self.searches.entry(provider).or_default();
        search.started = true;
        search.loading = true;
        search.error = None;
        if page == 1 {
            search.serial += 1;
            search.items.clear();
            search.next = None;
            search.total = 0;
            search.query = Query { text: search.text.clone(), page, chosen: search.chosen.clone() };
            provider.adapt(&mut search.query);
            search.chosen.clone_from(&search.query.chosen);
        } else {
            search.query.page = page;
        }
        let (query, serial, http) = (search.query.clone(), search.serial, self.http.clone());
        self.jobs
            .run(move |_| Event::Searched(provider, serial, provider.search(&http, &query, &key)));
    }

    /// Loads the next page, if there is one.
    pub fn search_more(&mut self, provider: Provider) {
        let Some(search) = self.searches.get(&provider) else { return };
        if search.loading || search.error.is_some() {
            return;
        }
        if let Some(page) = search.next {
            self.search(provider, page);
        }
    }

    /// Goes next to the search box.
    pub fn discover_tools(&mut self, ui: &mut Ui, provider: Provider) {
        let search = self.searches.entry(provider).or_default();
        let mut again = false;
        let count: usize = provider
            .filters()
            .iter()
            .filter(|filter| is_in_menu(provider, filter))
            .filter_map(|filter| search.chosen.get(filter.key))
            .map(Vec::len)
            .sum();
        let button = panel::button(ui, icons::SLIDERS_HORIZONTAL, "Filters", count);
        let found = search.count();
        let before = search.chosen.clone();
        let chosen = &mut search.chosen;
        let open = panel::show(&button, "Filters", found.as_deref(), count > 0, |ui| {
            filters(ui, provider, chosen);
        });
        match open {
            Some(true) => {
                let filters = provider.filters().iter();
                for filter in filters.filter(|filter| is_in_menu(provider, filter)) {
                    search.chosen.remove(filter.key);
                }
            }
            Some(false) => {}
            None => drop(button.on_hover_text("Only find certain wallpapers")),
        }
        if search.chosen != before {
            search.edited = Some(Instant::now());
        }
        if search.started && search.chosen != search.query.chosen {
            // Not with every click, as people tend to change a few at once.
            let since = search.edited.map_or(PAUSE, |edited| edited.elapsed());
            if open.is_none() || since >= PAUSE {
                again = true;
            } else {
                ui.ctx().request_repaint_after(PAUSE - since);
            }
        }
        for filter in provider.filters() {
            if let Input::Order(options) = filter.input {
                again |= order(ui, filter, options, &mut search.chosen);
            }
        }
        if again {
            self.pictures.retry();
            self.search(provider, 1);
        }
    }

    /// Words to look for, and the filters that are on.
    pub fn discover_search(&mut self, ui: &mut Ui, provider: Provider) {
        let search = self.searches.entry(provider).or_default();
        let mut on = Vec::new();
        for filter in provider.filters().iter().filter(|filter| is_in_menu(provider, filter)) {
            for value in search.chosen.get(filter.key).into_iter().flatten() {
                on.push((filter, value.clone()));
            }
        }
        let chips: Vec<_> = on.iter().map(|(filter, value)| name(filter, value)).collect();
        let half = match (provider.has_both(), provider.is_videos()) {
            (false, _) => "",
            (true, false) => " images",
            (true, true) => " videos",
        };
        let bar = SearchBar {
            hint: &format!("Search {}{half}", provider.title()),
            chips: &chips,
            busy: search.loading,
            count: search.count(),
            again: "Search again",
            shortcuts: !self.viewer.open,
        };
        let Searched { text, removed, mut again } = bar.show(ui, &mut search.text);
        let entered = ui.input(|input| input.key_pressed(egui::Key::Enter));
        again |= text.lost_focus() && (entered || search.text != search.query.text);
        if let Some((filter, value)) = removed.map(|index| &on[index]) {
            if let Some(values) = search.chosen.get_mut(filter.key) {
                values.retain(|other| other != value);
            }
            search.chosen.retain(|_, values| !values.is_empty());
            again = true;
        }
        if again {
            self.pictures.retry();
            self.search(provider, 1);
        }
    }

    /// Whether a site can be asked for anything.
    pub fn has_key(&self, provider: Provider) -> bool {
        let ready = |name| matches!(self.keys.get(name), Some(Ok(Some(_))));
        provider.key().is_none_or(ready)
    }

    /// What kind of wallpaper to look for.
    pub fn discover_kinds(&mut self, ui: &mut Ui, provider: Provider) {
        if provider.has_both() {
            let mut videos = provider.is_videos();
            let options = [(false, icons::IMAGES, "Images"), (true, icons::FILM, "Videos")];
            if kinds(ui, "half", &mut videos, &options, 220.0) {
                self.other_half(provider, provider.with_videos(videos));
            }
            return;
        }
        let quick = provider.filters().iter().find(|filter| provider.quick() == Some(filter.key));
        let Some(Filter { key, input: Input::One(all), .. }) = quick else { return };
        let search = self.searches.entry(provider).or_default();
        let now = search.chosen.get(key).and_then(|values| values.first());
        let mut current = all.iter().copied().find(|value| now.is_some_and(|now| now == value));
        let mut options = vec![(None, icons::LAYOUT_GRID, "All")];
        options.extend(all.iter().map(|value| (Some(*value), type_icon(value), *value)));
        if kinds(ui, key, &mut current, &options, 348.0) {
            search.chosen.remove(key);
            search.chosen.extend(current.map(|value| (*key, vec![value.into()])));
            self.search(provider, 1);
        }
    }

    /// Goes from the pictures of a site to its videos, or back.
    fn other_half(&mut self, from: Provider, to: Provider) {
        let mut search = self.searches.remove(&to).unwrap_or_default();
        let again = self.searches.get(&from).is_some_and(|other| search.follow(other, from, to));
        self.searches.insert(to, search);
        if again {
            self.search(to, 1);
        }
        self.page = Page::Discover(to);
    }

    pub fn discover_page(&mut self, ui: &mut Ui, provider: Provider) {
        if let Some(name) = provider.key() {
            match self.keys.get(name) {
                None => {
                    self.load_key(name);
                    return drop(ui.centered_and_justified(|ui| ui.spinner()));
                }
                Some(Ok(Some(_))) => {}
                Some(Ok(None)) => return self.ask_for_key(ui, provider, name, None),
                Some(Err(error)) => {
                    let error = error.clone();
                    return self.ask_for_key(ui, provider, name, Some(error));
                }
            }
        }
        if !self.searches.get(&provider).is_some_and(|search| search.started) {
            self.search(provider, 1);
        }
        // To know what is here already.
        let kinds: &[library::Kind] = match provider {
            Provider::Workshop => &[library::Kind::Project],
            _ => &[library::Kind::Image, library::Kind::Video],
        };
        for kind in kinds {
            if !self.shelves.get(kind).is_some_and(|shelf| shelf.scanned) {
                self.scan(*kind);
            }
        }
        let Some(search) = self.searches.get(&provider) else { return };

        let mut more = None;
        if let Some(error) = &search.error {
            let palette = style::palette(ui);
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(palette.error, format!("{} {error}", icons::TRIANGLE_ALERT));
                if ui.button("Try again").clicked() {
                    more = Some(search.query.page.max(1));
                }
            });
        }
        let mut chosen = None;
        let mut activated = None;
        let mut from_menu = None;
        if search.items.is_empty() {
            if search.loading {
                ui.centered_and_justified(|ui| ui.spinner());
            } else if search.error.is_none() {
                let text = "Try other words, or fewer filters.";
                style::empty(ui, icons::SEARCH, "Nothing found", text, |_| ());
            }
        } else {
            let items = &search.items;
            let desktop = &self.settings.desktop;
            let options = Options {
                size: desktop.thumbnail_size,
                arrangement: desktop.arrangement,
                away: self.viewer.away(),
                squares: provider == Provider::Workshop,
                marking: false,
            };
            let mut wanted = None;
            let shelves = &self.shelves;
            let is_owned = |item: &crate::api::Item| {
                let shelf = shelves.get(&details::kind_of(item));
                shelf.is_some_and(|shelf| shelf.find_item(item).is_some())
            };
            let downloads = &self.downloads;
            let clicked = grid::show(
                ui,
                &format!("{provider:?}"),
                &mut self.pictures,
                options,
                items.len(),
                |index| {
                    let item = &items[index];
                    let owned = is_owned(item);
                    Card {
                        origin: Origin::Remote(Arc::clone(item)),
                        name: &item.name,
                        badge: match item.kind {
                            Kind::Video => Some((icons::FILM, "Video")),
                            Kind::Workshop => {
                                let types = ["Scene", "Video", "Web", "Application"];
                                let is_one = |name: &&str| item.tags.iter().any(|tag| tag == name);
                                types.into_iter().find(is_one).map(|name| (type_icon(name), name))
                            }
                            Kind::Image => None,
                        },
                        note: match (&item.facts, item.size) {
                            _ if owned => "In your library".into(),
                            (Some(facts), _) => details::in_short(facts),
                            (None, Some((width, height))) => format!("{width} × {height}"),
                            (None, None) => String::new(),
                        },
                        active: false,
                        owned,
                        arriving: downloads.get(&item.id).map(|download| download.progress),
                        favorite: None,
                        marked: false,
                    }
                },
                |ui, index| {
                    ui.set_min_width(190.0);
                    let item = &items[index];
                    let owned = is_owned(item);
                    let mut entry = |ui: &mut Ui, icon: &str, text: &str, what: Menu| {
                        if ui.button(format!("{icon}   {text}")).clicked() {
                            wanted = Some((Arc::clone(item), what));
                        }
                    };
                    entry(ui, icons::WALLPAPER, "Set as wallpaper", Menu::Show);
                    if !owned && !downloads.contains_key(&item.id) {
                        entry(ui, icons::DOWNLOAD, "Download", Menu::Download);
                    }
                    if item.page.starts_with("https://") {
                        entry(ui, icons::EXTERNAL_LINK, "Open page", Menu::OpenPage);
                    }
                },
            );
            from_menu = wanted;
            self.viewer.set_home(clicked.home);
            if clicked.at_end && !search.loading && search.error.is_none() {
                more = more.or(search.next);
            }
            let get = |index: usize| items.get(index).cloned();
            activated = clicked.activated.and_then(get);
            chosen = clicked.selected.and_then(|(index, rect)| Some((get(index)?, rect, index)));
        }
        if let Some((item, what)) = from_menu {
            match what {
                Menu::Show => self.show_wallpaper(&Selection::Online(item)),
                Menu::Download => self.download(&item, details::Then::Nothing),
                Menu::OpenPage => ui.ctx().open_url(egui::OpenUrl::new_tab(&item.page)),
            }
        } else if let Some(item) = activated {
            self.show_wallpaper(&Selection::Online(item));
        } else if let Some((item, rect, index)) = chosen {
            self.select(Selection::Online(item), Some(rect), Some(index));
        }
        if let Some(page) = more {
            self.search(provider, page);
        }
    }

    /// Everything in the workshop with a certain tag.
    pub fn look_for(&mut self, tag: &str) {
        let Some(filter) = crate::api::filter_of(tag) else { return };
        let search = self.searches.entry(Provider::Workshop).or_default();
        let mature = search.chosen.remove("mature");
        search.text.clear();
        search.chosen = Chosen::from([(filter.key, vec![tag.into()])]);
        search.chosen.extend(mature.map(|value| ("mature", value)));
        self.viewer.open = false;
        self.search(Provider::Workshop, 1);
    }

    pub fn load_key(&mut self, name: &'static str) {
        if self.loading_keys.insert(name) {
            self.jobs.run(move |_| Event::Key(name, crate::keys::get(name)));
        }
    }

    fn ask_for_key(
        &mut self,
        ui: &mut Ui,
        provider: Provider,
        name: &'static str,
        error: Option<String>,
    ) {
        let title = format!("{} needs an API key", provider.title());
        let text = error.unwrap_or_else(|| {
            "Keys are free. Create one on their site, then paste it here.".into()
        });
        style::empty(ui, icons::KEY_ROUND, &title, &text, |ui| {
            style::centered_row(ui, "key", 40.0, |ui| {
                ui.set_max_width(410.0);
                self.key_field(ui, name);
            });
            style::centered_row(ui, "more", 40.0, |ui| {
                if style::button(ui, true, icons::EXTERNAL_LINK, "Get a key", None).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(provider.key_page()));
                }
                if style::button(ui, true, icons::SETTINGS, "All settings", None).clicked() {
                    self.page = Page::Settings(Part::Keys);
                }
            });
        });
    }

    /// An input for an API key.
    pub fn key_field(&mut self, ui: &mut Ui, name: &'static str) {
        ui.horizontal(|ui| {
            let input = self.key_inputs.entry(name).or_default();
            let width = (ui.available_width() - 90.0).clamp(80.0, 320.0);
            let saved = matches!(self.keys.get(name), Some(Ok(Some(_))));
            let hint = if saved { "Saved. Type to replace it" } else { "API key" };
            let edit = egui::TextEdit::singleline(input)
                .password(true)
                .hint_text(hint)
                .desired_width(width)
                .margin(egui::vec2(8.0, 7.0));
            let entered =
                ui.add(edit).lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let ready = !input.trim().is_empty();
            let mut save = None;
            if (ui.add_enabled(ready, egui::Button::new("Save")).clicked() || entered) && ready {
                save = Some(std::mem::take(input));
            }
            if saved && ui.button("Remove").clicked() {
                input.clear();
                save = Some(String::new());
            }
            if let Some(key) = save {
                self.jobs.run(move |jobs| {
                    let result = crate::keys::set(name, &key);
                    if result.is_ok() {
                        let key = key.trim().to_string();
                        jobs.send(Event::Key(name, Ok((!key.is_empty()).then_some(key))));
                    }
                    Event::KeySaved(name, result)
                });
            }
        });
    }
}

/// Something to choose from, of which only icons are left if there is little room.
fn kinds<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: &str,
    current: &mut T,
    options: &[style::Choice<'_, T>],
    width: f32,
) -> bool {
    // The search box needs the rest.
    if ui.available_width() < width + 400.0 {
        style::segmented_icons(ui, id, current, options)
    } else {
        style::segmented(ui, id, current, options, width)
    }
}

/// The others have a place of their own.
fn is_in_menu(provider: Provider, filter: &Filter) -> bool {
    !matches!(filter.input, Input::Order(_)) && provider.quick() != Some(filter.key)
}

/// What a filter does, in a few words.
fn name(filter: &Filter, value: &str) -> String {
    match filter.input {
        Input::Switch => filter.title.into(),
        Input::Pixels(_) => format!("{} {value} px", filter.title),
        _ => option_name(value),
    }
}

/// Sites have their own ways to write some things.
fn option_name(value: &str) -> String {
    let sides = value.split_once('x').map(|(a, b)| (a.parse::<u32>(), b.parse::<u32>()));
    match (value, sides) {
        ("sfw", _) => "SFW".into(),
        (_, Some((Ok(width), Ok(height)))) if width < 100 => format!("{width}:{height}"),
        (_, Some((Ok(width), Ok(height)))) => format!("{width} × {height}"),
        _ => style::title(value).replace(" x ", " × "),
    }
}

/// What the name of a colour looks like.
fn color_of(name: &str) -> Option<Color32> {
    let [r, g, b] = match name {
        "black" => [0x10, 0x10, 0x12],
        "white" => [0xf6, 0xf6, 0xf6],
        "gray" | "grayscale" | "black_and_white" => [0x8c, 0x8c, 0x90],
        "red" => [0xe5, 0x39, 0x35],
        "orange" => [0xfb, 0x8c, 0x1a],
        "yellow" => [0xfd, 0xd8, 0x35],
        "green" => [0x43, 0xa0, 0x47],
        "teal" | "turquoise" => [0x1f, 0xb5, 0xa8],
        "blue" => [0x2f, 0x7d, 0xe8],
        "purple" | "violet" | "lilac" => [0x8e, 0x4e, 0xd6],
        "magenta" => [0xd8, 0x2f, 0x9b],
        "pink" => [0xf4, 0x8f, 0xb8],
        "brown" => [0x85, 0x5a, 0x43],
        _ => return None,
    };
    Some(Color32::from_rgb(r, g, b))
}

/// Stands for a type of wallpaper in the workshop.
pub fn type_icon(tag: &str) -> &'static str {
    match tag {
        "Video" => icons::FILM,
        "Web" => icons::GLOBE,
        "Application" => icons::GAMEPAD_2,
        _ => icons::SPARKLES,
    }
}

fn order(
    ui: &mut Ui,
    filter: &Filter,
    options: &'static [(&'static str, &'static str)],
    chosen: &mut Chosen,
) -> bool {
    let current = chosen.get(filter.key).and_then(|values| values.first());
    let current = options.iter().position(|(value, _)| Some(*value) == current.map(String::as_str));
    let mut index = current.unwrap_or(0);
    let all: Vec<usize> = (0..options.len()).collect();
    let changed = style::choice(ui, filter.key, &mut index, &all, |i| options[i].1.into());
    if changed {
        chosen.insert(filter.key, vec![options[index].0.into()]);
    }
    changed
}

fn filters(ui: &mut Ui, provider: Provider, chosen: &mut Chosen) {
    let in_menu = || provider.filters().iter().filter(|filter| is_in_menu(provider, filter));
    for filter in in_menu() {
        let (options, many) = match filter.input {
            Input::One(options) | Input::Pixels(options) => (options, false),
            Input::Many(options) => (options, true),
            Input::Order(_) | Input::Switch => continue,
        };
        let values = chosen.entry(filter.key).or_default();
        // Genres are what most people are after, so they are all in sight.
        let is_long = options.len() > 14 && filter.key != "genre";
        let is_color = filter.key.starts_with("color");
        panel::section(ui, filter.title, |ui| {
            for (index, option) in options.iter().enumerate() {
                let on = values.iter().any(|value| value == option);
                if is_long && !panel::is_shown(ui, filter.key, index, on) {
                    continue;
                }
                let name = match filter.input {
                    Input::Pixels(_) => format!("{option} px"),
                    _ => option_name(option),
                };
                let color = color_of(option).filter(|_| is_color);
                if panel::option(ui, on, &name, Extra { color, ..Extra::default() }).clicked() {
                    match (on, many) {
                        (true, _) => values.retain(|value| value != option),
                        (false, true) => values.push((*option).into()),
                        (false, false) => *values = vec![(*option).into()],
                    }
                }
            }
            if is_long {
                panel::more(ui, filter.key, options.len());
            }
        });
    }
    // Below everything else, as they take a line each.
    let mut switches = in_menu().filter(|filter| filter.input == Input::Switch).peekable();
    if switches.peek().is_some() {
        ui.add_space(8.0);
    }
    for filter in switches {
        let mut on = chosen.contains_key(filter.key);
        if style::switch(ui, &mut on, filter.title).changed() {
            chosen.remove(filter.key);
            chosen.extend(on.then(|| (filter.key, vec!["true".into()])));
        }
    }
    chosen.retain(|_, values| !values.is_empty());
}

/// `1234567` becomes `1 234 567`.
pub fn thousands(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{a0}');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_other_half_looks_for_the_same() {
        let (images, videos) = (Provider::PixabayImages, Provider::PixabayVideos);
        let one = |value: &str| vec![value.to_string()];
        let from = Search {
            text: "lake".into(),
            chosen: Chosen::from([("category", one("nature")), ("colors", one("blue"))]),
            ..Search::started(1)
        };
        let mut to =
            Search { chosen: Chosen::from([("order", one("latest"))]), ..Search::default() };
        // It is going to search anyway when it is shown for the first time.
        assert!(!to.follow(&from, images, videos));
        assert_eq!(to.text, "lake");
        // There are no videos of a certain colour.
        assert_eq!(to.chosen, Chosen::from([("category", one("nature"))]));

        to.query = Query { text: to.text.clone(), chosen: to.chosen.clone(), page: 1 };
        to.started = true;
        assert!(!to.follow(&from, images, videos), "nothing has changed");
        let other = Search { text: "sea".into(), ..Search::default() };
        assert!(to.follow(&other, images, videos));

        // What only pictures have is still chosen on the way back.
        let mut back = from;
        back.follow(&to, videos, images);
        assert_eq!(back.text, "sea");
        assert_eq!(back.chosen, Chosen::from([("colors", one("blue"))]));
    }

    #[test]
    fn names_of_options() {
        for (value, name) in [
            ("16x9", "16:9"),
            ("1920x1080", "1920 × 1080"),
            ("Ultrawide 3440 x 1440", "Ultrawide 3440 × 1440"),
            ("sfw", "SFW"),
            ("black_and_white", "Black and white"),
            ("Pixel art", "Pixel art"),
        ] {
            assert_eq!(option_name(value), name);
        }
    }

    #[test]
    fn every_color_can_be_seen() {
        let all = Provider::ALL.into_iter().flat_map(Provider::filters);
        for filter in all.filter(|filter| filter.key.starts_with("color")) {
            let (Input::One(options) | Input::Many(options)) = filter.input else { panic!() };
            for name in options.iter().filter(|name| **name != "transparent") {
                assert!(color_of(name).is_some(), "{name}");
            }
        }
    }

    #[test]
    fn thousands() {
        assert_eq!(super::thousands(999), "999");
        assert_eq!(super::thousands(1_234_567), "1\u{a0}234\u{a0}567");
    }
}

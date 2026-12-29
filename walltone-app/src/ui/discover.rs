//! Wallpapers from the internet.

use super::details;
use super::grid::{self, Card, Options};
use super::pictures::Origin;
use super::settings::Part;
use super::style;
use super::{icons, App, Page, Selection};
use crate::api::{Chosen, Filter, Input, Item, Kind, Provider, Query};
use crate::events::Event;
use crate::library;
use egui::Ui;
use std::sync::Arc;

#[derive(Default)]
pub struct Search {
    text: String,
    chosen: Chosen,
    /// What the results are for.
    query: Query,
    /// Counts searches, to recognize late answers.
    pub serial: u64,
    items: Vec<(Arc<Item>, Arc<str>)>,
    total: u64,
    next: Option<u32>,
    loading: bool,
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

    pub fn items(&self) -> &[(Arc<Item>, Arc<str>)] {
        &self.items
    }

    /// Forgets everything, and ignores answers that are still on the way.
    pub fn reset(&mut self) {
        *self = Self { serial: self.serial + 1, ..Self::default() };
    }

    pub fn receive(&mut self, result: Result<crate::api::Page, String>) {
        self.loading = false;
        match result {
            Ok(page) => {
                self.total = page.total;
                self.next = page.next;
                // Results move while people upload, so they can come up twice.
                for item in page.items {
                    if !self.items.iter().any(|(known, _)| known.id == item.id) {
                        let thumbnail = Arc::from(item.thumbnail.as_str());
                        self.items.push((Arc::new(item), thumbnail));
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

    /// Goes next to the navigation.
    pub fn discover_tools(&mut self, ui: &mut Ui, provider: Provider) {
        let Some(search) = self.searches.get_mut(&provider) else { return };
        let mut again = style::icon_button(ui, icons::REFRESH_CW, "Search again").clicked();
        let count: usize = provider
            .filters()
            .iter()
            .filter(|filter| !matches!(filter.input, Input::Order(_)))
            .filter(|filter| !provider.quick().contains(&filter.key))
            .filter_map(|filter| search.chosen.get(filter.key))
            .map(Vec::len)
            .sum();
        let icon = icons::SLIDERS_HORIZONTAL;
        let title = match count {
            0 if style::is_narrow(ui) => icon.into(),
            0 => format!("{icon} Filters"),
            _ if style::is_narrow(ui) => format!("{icon} {count}"),
            _ => format!("{icon} Filters ({count})"),
        };
        let menu = ui.button(title).on_hover_text("Only find certain wallpapers");
        let open = egui::Popup::menu(&menu)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(320.0)
            .show(|ui| filters(ui, provider, &mut search.chosen));
        // Not with every click, as people tend to change a few at once.
        again |= open.is_none() && search.started && search.chosen != search.query.chosen;
        for filter in provider.filters() {
            if let Input::Order(options) = filter.input {
                again |= order(ui, filter, options, &mut search.chosen);
            }
        }
        let response = super::search_box(ui, &mut search.text, "Search");
        let entered = ui.input(|input| input.key_pressed(egui::Key::Enter));
        again |= response.lost_focus() && (entered || search.text != search.query.text);
        if again {
            self.pictures.retry();
            self.search(provider, 1);
        }
    }

    pub fn discover_count(&self, ui: &mut Ui, provider: Provider) {
        let Some(search) = self.searches.get(&provider).filter(|search| search.started) else {
            return;
        };
        if search.loading {
            ui.spinner();
        } else if search.error.is_none() {
            ui.weak(match search.total {
                1 => "1 result".into(),
                total => format!("{} results", thousands(total)),
            });
        }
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
        if provider == Provider::Workshop
            && !self.shelves.get(&library::Kind::Project).is_some_and(|shelf| shelf.scanned)
        {
            self.scan(library::Kind::Project);
        }
        let Some(search) = self.searches.get_mut(&provider) else { return };
        if quick_filters(ui, provider, &mut search.chosen) {
            self.search(provider, 1);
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
            };
            let projects = self.shelves.get(&library::Kind::Project);
            let downloads = &self.downloads;
            let clicked = grid::show(
                ui,
                provider.title(),
                &mut self.pictures,
                options,
                items.len(),
                |index| {
                    let (item, thumbnail) = &items[index];
                    let owned = item.kind == Kind::Workshop
                        && projects.is_some_and(|shelf| shelf.find(&item.id).is_some());
                    Card {
                        origin: Origin::Remote(Arc::clone(thumbnail)),
                        name: &item.name,
                        badge: match item.kind {
                            Kind::Video => Some((icons::FILM, "Video")),
                            Kind::Workshop => {
                                let kinds = [
                                    ("Scene", icons::SPARKLES),
                                    ("Video", icons::FILM),
                                    ("Web", icons::GLOBE),
                                    ("Application", icons::GAMEPAD_2),
                                ];
                                let is_one = |name: &str| item.tags.iter().any(|tag| tag == name);
                                let found = kinds.into_iter().find(|(name, _)| is_one(name));
                                found.map(|(name, icon)| (icon, name))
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
                    }
                },
            );
            self.viewer.set_home(clicked.home);
            if clicked.at_end && !search.loading && search.error.is_none() {
                more = more.or(search.next);
            }
            let get = |index: usize| items.get(index).map(|(item, _)| Arc::clone(item));
            activated = clicked.activated.and_then(get);
            chosen = clicked.selected.and_then(|(index, rect)| Some((get(index)?, rect, index)));
        }
        if let Some(item) = activated {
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
            let more = match provider {
                Provider::Workshop => " It asks for a domain name, but \"localhost\" will do.",
                _ => "",
            };
            format!("Keys are free. Create one on their site, then paste it here.{more}")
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

/// What most people want to choose from, without having to open anything.
fn quick_filters(ui: &mut Ui, provider: Provider, chosen: &mut Chosen) -> bool {
    let keys = provider.quick();
    if keys.is_empty() {
        return false;
    }
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        for filter in provider.filters().iter().filter(|filter| keys.contains(&filter.key)) {
            let Input::One(all) = filter.input else { continue };
            let now = chosen.get(filter.key).and_then(|values| values.first());
            let mut current = all.iter().copied().find(|value| now.is_some_and(|now| now == value));
            let mut options = vec![(None, "", "All")];
            options.extend(all.iter().map(|value| (Some(*value), "", *value)));
            // A few fill a box, and many have to scroll.
            let done = if all.len() < 6 {
                style::segmented(
                    ui,
                    filter.key,
                    &mut current,
                    &options,
                    64.0 * options.len() as f32,
                )
            } else {
                style::scrolling(ui, filter.key, |ui| {
                    style::pills(ui, filter.key, &mut current, &options)
                })
            };
            if done {
                chosen.remove(filter.key);
                chosen.extend(current.map(|value| (filter.key, vec![value.into()])));
                changed = true;
            }
        }
    });
    ui.add_space(10.0);
    changed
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
    let clear = ui.add_enabled(!chosen.is_empty(), egui::Button::new("Clear all")).clicked();
    if clear {
        chosen.clear();
    }
    egui::ScrollArea::vertical().max_height(440.0).show(ui, |ui| {
        let quick = provider.quick();
        for filter in provider.filters().iter().filter(|filter| !quick.contains(&filter.key)) {
            let values = chosen.entry(filter.key).or_default();
            match filter.input {
                Input::Order(_) => {}
                Input::Switch => {
                    let mut on = !values.is_empty();
                    if style::switch(ui, &mut on, filter.title).changed() {
                        *values = if on { vec!["true".into()] } else { Vec::new() };
                    }
                }
                Input::Number(most, step) => {
                    let mut number: u32 = values.first().and_then(|n| n.parse().ok()).unwrap_or(0);
                    ui.horizontal(|ui| {
                        let drag = egui::DragValue::new(&mut number)
                            .range(0..=most)
                            .speed(step)
                            .custom_formatter(|n, _| {
                                if n == 0.0 {
                                    "any".into()
                                } else {
                                    format!("{n} px")
                                }
                            });
                        if ui.add(drag).changed() {
                            *values =
                                if number == 0 { Vec::new() } else { vec![number.to_string()] };
                        }
                        ui.label(filter.title);
                    });
                }
                Input::One(options) if options.len() > 9 => {
                    let now = values.first();
                    let mut current =
                        options.iter().copied().find(|option| now.is_some_and(|now| now == option));
                    let all: Vec<_> =
                        std::iter::once(None).chain(options.iter().copied().map(Some)).collect();
                    let name = |option: Option<&str>| option.map_or("Any".into(), style::title);
                    let changed = style::row(ui, filter.title, |ui| {
                        style::choice(ui, filter.key, &mut current, &all, name)
                    });
                    if changed {
                        *values = current.into_iter().map(Into::into).collect();
                    }
                }
                Input::One(options) => {
                    ui.label(style::bold(filter.title, 14.0));
                    ui.horizontal_wrapped(|ui| {
                        for option in options {
                            let on = values.iter().any(|value| value == option);
                            if ui.selectable_label(on, style::title(option)).clicked() {
                                *values = if on { Vec::new() } else { vec![(*option).into()] };
                            }
                        }
                    });
                }
                Input::Many(options) => {
                    ui.label(style::bold(filter.title, 14.0));
                    ui.horizontal_wrapped(|ui| {
                        for option in options {
                            let on = values.iter().any(|value| value == option);
                            if ui.selectable_label(on, style::title(option)).clicked() {
                                if on {
                                    values.retain(|value| value != option);
                                } else {
                                    values.push((*option).into());
                                }
                            }
                        }
                    });
                }
            }
        }
    });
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
    #[test]
    fn thousands() {
        assert_eq!(super::thousands(999), "999");
        assert_eq!(super::thousands(1_234_567), "1\u{a0}234\u{a0}567");
    }
}

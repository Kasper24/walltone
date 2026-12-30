//! The window.

mod actions;
mod backdrop;
mod details;
mod discover;
mod dock;
pub mod fonts;
mod grid;
#[rustfmt::skip]
mod icons;
mod library;
mod login;
mod movie;
mod options;
mod panel;
mod pictures;
mod playlists;
mod settings;
mod slider;
pub mod style;
mod transitions;
pub mod viewer;

use crate::api::{self, Http, Provider};
use crate::apply::Look;
use crate::events::{Event, Jobs};
use crate::library::{Kind, Wallpaper};
use crate::service::Service;
use crate::settings::{Settings, Store};
use crate::steam_here::Steam;
use actions::Marks;
use backdrop::{Backdrop, Strength};
use details::{Download, ThemeState};
use discover::Search;
use egui::{pos2, vec2, Align, Align2, Context, Frame, Key, Layout, Margin, Rect, Sense, Ui};
use library::Shelf;
use pictures::{Origin, Pictures};
use playlists::{List, Naming};
use settings::Part;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};
use viewer::Viewer;
use walltone_protocol::{Source, Status};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Library(Kind),
    Discover(Provider),
    Playlists(List),
    Settings(Part),
}

/// The wallpaper whose details are shown.
#[derive(Clone)]
pub enum Selection {
    Local(Arc<Wallpaper>),
    Online(Arc<api::Item>),
}

struct Toast {
    text: String,
    is_error: bool,
    since: Instant,
    until: Instant,
}

/// The space around everything.
const MARGIN: f32 = 28.0;
/// The height of the row with the search box.
const BAR: f32 = 36.0;

pub struct App {
    page: Page,
    /// Where to go back to.
    last_library: Kind,
    last_provider: Provider,
    last_playlist: Option<List>,
    /// Whether to go to the videos of sites that also have pictures.
    videos: bool,
    focused: bool,
    store: Store,
    settings: Settings,
    /// Do not try to save the same settings over and over.
    refused: Option<Settings>,
    jobs: Jobs,
    events: Receiver<Event>,
    service: Service,
    http: Http,
    pictures: Pictures,
    fonts: fonts::Fonts,
    backdrop: Backdrop,

    /// What the daemon said last.
    status: Option<Box<Status>>,
    /// Wallpapers that are on some screen.
    active: HashSet<PathBuf>,
    /// Names of those that the daemon does not draw.
    scenes: Vec<String>,
    /// One that is on the screen, which gives everything its colours.
    current: Option<Arc<Wallpaper>>,
    shelves: HashMap<Kind, Shelf>,
    /// Once it was looked for.
    steam: Option<Steam>,
    rescan: bool,
    searches: HashMap<Provider, Search>,
    keys: HashMap<&'static str, Result<Option<String>, String>>,
    loading_keys: HashSet<&'static str>,
    key_inputs: HashMap<&'static str, String>,

    selection: Option<Selection>,
    viewer: Viewer,
    look: Look,
    looks: options::Looks,
    options: options::Options,
    showing: bool,
    /// When that has worked the last time.
    shown: Option<Instant>,
    theme: ThemeState,
    downloads: HashMap<String, Download>,
    /// Somebody is scanning a code with their phone.
    scan: Option<login::Dialog>,
    /// Something may have been subscribed to in Steam, which is not here yet.
    visited_steam: bool,
    marks: Marks,
    /// The playlist that wallpapers are being picked for.
    adding: Option<List>,
    /// What the running playlist was last told.
    followed: Option<crate::settings::Playlist>,
    naming: Option<Naming>,
    /// Once the look of what is playing was taken over.
    styled: Option<()>,
    /// Whether files are being held above the window.
    dragging: bool,
    #[cfg(target_os = "linux")]
    drops: Option<crate::drops::wayland::Listener>,
    autostart: bool,
    toasts: Vec<Toast>,
}

/// Whether the keys are for some text.
fn is_typing(context: &Context) -> bool {
    let focused = context.memory(|memory| memory.focused());
    focused.is_some_and(|id| egui::TextEdit::load_state(context, id).is_some())
}

impl App {
    pub fn new(
        context: &Context,
        store: Store,
        settings: Settings,
        fonts: Option<fonts::Search>,
    ) -> Self {
        let fonts = fonts::Fonts::new(context, fonts);
        style::apply(context, settings.app.ui_theme);
        let (sender, events) = channel();
        let jobs = Jobs { events: sender, context: context.clone() };
        let http = Http::default();
        let look = Look { transition: settings.desktop.transition.clone(), ..Look::default() };
        if settings.app.restore_wallpaper_on_start {
            let settings = settings.clone();
            jobs.run(move |_| match crate::apply::restore(&settings) {
                Ok(()) => Event::Done,
                Err(error) => Event::Problem(error),
            });
        }
        let first = if settings.wallpaper_sources.image_folders.is_empty()
            && !settings.wallpaper_sources.video_folders.is_empty()
        {
            Kind::Video
        } else {
            Kind::Image
        };
        let mut app = Self {
            page: Page::Library(first),
            last_library: first,
            last_provider: Provider::Wallhaven,
            last_playlist: None,
            videos: false,
            focused: true,
            store,
            settings,
            refused: None,
            service: Service::new(jobs.clone()),
            pictures: Pictures::new(context, &http, crate::paths::thumbnails()),
            fonts,
            backdrop: Backdrop::default(),
            jobs,
            events,
            http,
            status: None,
            active: HashSet::new(),
            scenes: Vec::new(),
            current: None,
            shelves: HashMap::new(),
            steam: None,
            rescan: false,
            searches: HashMap::new(),
            keys: HashMap::new(),
            loading_keys: HashSet::new(),
            key_inputs: HashMap::new(),
            selection: None,
            viewer: Viewer::default(),
            look,
            looks: options::Looks::default(),
            options: options::Options::default(),
            showing: false,
            shown: None,
            theme: ThemeState::default(),
            downloads: HashMap::new(),
            scan: None,
            visited_steam: false,
            marks: Marks::default(),
            adding: None,
            followed: None,
            naming: None,
            styled: None,
            dragging: false,
            #[cfg(target_os = "linux")]
            drops: None,
            autostart: crate::autostart::is_enabled(),
            toasts: Vec::new(),
        };
        app.update_active();
        app
    }

    pub fn toast(&mut self, is_error: bool, text: impl Into<String>) {
        let text = text.into();
        let time = Duration::from_secs(if is_error { 12 } else { 4 });
        self.toasts.retain(|toast| toast.text != text);
        let since = Instant::now();
        self.toasts.push(Toast { text, is_error, since, until: since + time });
    }

    // ---- events ---------------------------------------------------------

    fn receive(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.handle(event);
        }
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Done => {}
            Event::Problem(error) => self.toast(true, error),
            Event::Status(status) => {
                self.status = status;
                self.update_active();
            }
            Event::Steam(steam) => self.steam = Some(steam),
            Event::Scanned(kind, found) => {
                let names = found.wallpapers.iter().map(|w| w.name.as_str());
                self.fonts.check(&self.jobs.context, names);
                let shelf = self.shelves.entry(kind).or_default();
                shelf.fill(found.wallpapers);
                if std::mem::take(&mut shelf.again) {
                    self.scan(kind);
                }
                if let Some(problem) = found.problems.first() {
                    let more = match found.problems.len() - 1 {
                        0 => String::new(),
                        count => format!(" (and {count} more problems)"),
                    };
                    self.toast(true, format!("Could not read {problem}{more}"));
                }
            }
            Event::Searched(provider, serial, result) => {
                if let Ok(page) = &result {
                    let names = page.items.iter().map(|item| item.name.as_str());
                    let facts = page.items.iter().filter_map(|item| item.facts.as_ref());
                    let texts = names.chain(facts.map(|facts| facts.about.as_str()));
                    self.fonts.check(&self.jobs.context, texts);
                }
                if let Some(search) = self.searches.get_mut(&provider) {
                    if search.serial == serial {
                        search.receive(result);
                    }
                }
            }
            Event::Themed(key, theme) => self.themed(&key, theme),
            Event::Options(folder, choices) => self.received_options(folder, choices),
            Event::Rendered(ask, picture) => self.rendered(ask, picture),
            Event::Mixed(key, mixer) => self.mixed(&key, mixer),
            Event::ThemeWritten(result) => {
                self.theme.writing = false;
                match result {
                    Ok(1) => self.toast(false, "Theme applied."),
                    Ok(count) => self.toast(false, format!("Theme applied to {count} files.")),
                    Err(problems) => {
                        problems.into_iter().for_each(|problem| self.toast(true, problem));
                    }
                }
            }
            Event::Shown(result) => {
                self.showing = false;
                match result {
                    Ok((saved, problems)) => {
                        self.shown = Some(Instant::now());
                        self.settings.internal.last_wallpaper.extend(saved);
                        self.update_active();
                        self.service.refresh();
                        problems.into_iter().for_each(|problem| self.toast(true, problem));
                    }
                    Err(error) => self.toast(true, error),
                }
            }
            Event::Progress(id, progress) => {
                if let Some(download) = self.downloads.get_mut(&id) {
                    download.progress = progress;
                }
            }
            Event::Downloaded(id, result) => {
                if let Some(download) = self.downloads.remove(&id) {
                    self.downloaded(download, result);
                }
            }
            Event::Key(name, key) => {
                self.loading_keys.remove(name);
                self.keys.insert(name, key);
                let searches = self.searches.iter_mut();
                searches.filter(|(p, _)| p.key() == Some(name)).for_each(|(_, s)| s.reset());
            }
            Event::LoginStep(stop, step) => self.login_step(&stop, step),
            Event::LoggedIn(stop, result) => self.logged_in(&stop, result),
            Event::KeySaved(_, Ok(())) => self.toast(false, "API key saved."),
            Event::KeySaved(name, Err(error)) => {
                self.keys.remove(name);
                self.toast(true, error);
            }
            Event::Picked(pick, path) => self.picked(pick, &path),
            #[cfg(target_os = "linux")]
            Event::Dragging(dragging) => self.dragging = dragging,
            #[cfg(target_os = "linux")]
            Event::Dropped(paths) => self.dropped(paths),
            Event::Imported(imported) => self.imported(imported),
            Event::Trashed(result) => self.trashed(result),
        }
    }

    /// Works out which wallpapers are on a screen right now.
    fn update_active(&mut self) {
        let mut active = HashSet::new();
        for scene in self.drawn() {
            if let Source::Auto { path }
            | Source::Image { path }
            | Source::Video { path }
            | Source::Shader { path } = &scene.source
            {
                active.insert(PathBuf::from(path));
            }
        }
        let playlist = self.status.iter().filter_map(|status| status.playlist.as_ref());
        // Scenes from a playlist are drawn by something else.
        let scene = playlist.filter_map(|playlist| playlist.current.as_ref()).map(PathBuf::from);
        active.extend(scene.filter(|path| path.is_dir()));
        // The daemon only knows about those it draws itself.
        self.scenes.clear();
        for (output, saved) in &self.settings.internal.last_wallpaper {
            if saved["type"] == Kind::Project.name() {
                active.extend(saved["applyPath"].as_str().map(PathBuf::from));
                let known = self.status.iter().flat_map(|status| &status.outputs);
                let drawn = known.filter(|o| o.output.id == *output).any(|o| o.scene.is_some());
                let name = saved["name"].as_str().unwrap_or_default().to_string();
                if !drawn && !self.scenes.contains(&name) {
                    self.scenes.push(name);
                }
            }
        }
        self.active = active;
        self.current = self.find_current();

        let paths = self.active.iter().filter_map(|path| path.to_str());
        let sources = &self.settings.wallpaper_sources;
        let folders =
            [&sources.image_folders, &sources.video_folders, &sources.wallpaper_engine_folders];
        let folders = folders.into_iter().flatten();
        let shown = paths.chain(self.scenes.iter().chain(folders).map(String::as_str));
        self.fonts.check(&self.jobs.context, shown);
    }

    /// What the daemon draws, except for what a scene is about to cover.
    fn drawn(&self) -> impl Iterator<Item = &walltone_protocol::Scene> {
        let playlist = self.status.iter().filter_map(|status| status.playlist.as_ref());
        let covering = playlist
            .filter(|playlist| {
                playlist.current.as_ref().is_some_and(|path| Path::new(path).is_dir())
            })
            .map(|playlist| &playlist.playlist.style.outputs)
            .next();
        let is_covered = move |id: &str| {
            covering.is_some_and(|all| all.is_empty() || all.iter().any(|output| output.id == id))
        };
        let outputs = self.status.iter().flat_map(|status| &status.outputs);
        outputs.filter(move |o| !is_covered(&o.output.id)).filter_map(|o| o.scene.as_ref())
    }

    /// Prefers what the daemon shows on the first screen.
    fn find_current(&self) -> Option<Arc<Wallpaper>> {
        let path = self
            .drawn()
            .find_map(|scene| match &scene.source {
                Source::Auto { path }
                | Source::Image { path }
                | Source::Video { path }
                | Source::Shader { path } => Some(PathBuf::from(path)),
                _ => None,
            })
            .or_else(|| self.active.iter().min().cloned())?;
        if let Some(current) = self.current.as_ref().filter(|current| current.path == path) {
            return Some(Arc::clone(current));
        }
        let known = self.shelves.values().flat_map(|shelf| &shelf.all);
        if let Some(known) = known.into_iter().find(|known| known.path == path) {
            return Some(Arc::clone(known));
        }
        if path.is_dir() {
            return Wallpaper::from_project(&path).ok().map(Arc::new);
        }
        let text = path.to_string_lossy();
        let is_shader = text.starts_with("builtin:") || text.ends_with(".wgsl");
        let wallpaper = match text.strip_prefix("builtin:") {
            Some(name) => Wallpaper::from_shader(name),
            None if is_shader => return None,
            None => Wallpaper::from_file(&path),
        };
        Some(Arc::new(wallpaper))
    }

    /// Picks up what other programs have changed in the settings.
    fn reload(&mut self) {
        if !self.store.is_saved(&self.settings) {
            return;
        }
        if let Ok(settings) = self.store.reload() {
            if settings.wallpaper_sources != self.settings.wallpaper_sources
                || settings.desktop.steam_folder != self.settings.desktop.steam_folder
            {
                self.rescan = true;
            }
            style::apply(&self.jobs.context, settings.app.ui_theme);
            self.settings = settings;
        }
    }

    fn save(&mut self) {
        if self.refused.as_ref() == Some(&self.settings) {
            return;
        }
        self.refused = None;
        if let Err(error) = self.store.save(&self.settings) {
            self.refused = Some(self.settings.clone());
            self.toast(true, error);
        }
    }

    // ---- drawing --------------------------------------------------------

    pub fn show(&mut self, context: &Context) {
        self.receive();
        self.pictures.begin(context);
        let focused = context.input(|input| input.focused);
        self.service.watch(focused);
        if focused && !std::mem::replace(&mut self.focused, focused) {
            self.reload();
            // Somebody may have just installed it, or subscribed to something there.
            let is_waiting = matches!(
                self.page,
                Page::Library(Kind::Project) | Page::Settings(settings::Part::Folders)
            );
            if std::mem::take(&mut self.visited_steam) || is_waiting {
                self.scan(Kind::Project);
            }
        }
        self.focused = focused;

        let glow = match &self.selection {
            Some(selection) if self.viewer.open => Some(selection.origin()),
            _ => self.current.clone().map(Origin::Local),
        };
        self.backdrop.update(context, &mut self.pictures, glow);

        egui::CentralPanel::default().frame(Frame::NONE).show(context, |ui| {
            let screen = ui.max_rect();
            let palette = style::palette(ui);
            ui.painter().rect_filled(screen, 0, palette.background);
            let glow =
                if ui.visuals().dark_mode { Strength(0.36, 0.05) } else { Strength(0.85, 0.15) };
            self.backdrop.paint(ui, ui.painter(), screen, glow);

            let inner = Rect::from_min_max(
                screen.min + vec2(MARGIN, 20.0),
                pos2(screen.right() - MARGIN, screen.bottom()),
            );
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(inner));
            let before = self.page;
            self.header(&mut ui);
            if self.page != before {
                self.page_changed();
            }
            self.page(&mut ui);
        });
        self.show_dock(context);
        self.show_viewer(context);
        self.login_dialog(context);
        self.naming_dialog(context);
        self.receive_files(context);
        self.show_toasts(context);
        self.remember_look();

        self.pictures.end();
        // Not in the middle of typing or dragging.
        if !is_typing(context) && !context.is_using_pointer() {
            if std::mem::take(&mut self.rescan) {
                self.shelves.values_mut().for_each(|shelf| shelf.scanned = false);
            }
            self.save();
            self.follow_playlist();
        }
    }

    fn page_changed(&mut self) {
        match self.page {
            Page::Library(kind) => self.last_library = kind,
            Page::Discover(provider) => {
                self.last_provider = provider;
                if provider.has_both() {
                    self.videos = provider.is_videos();
                }
            }
            Page::Playlists(list) => self.last_playlist = Some(list),
            Page::Settings(_) => {}
        }
        if self.adding.is_some() && matches!(self.page, Page::Library(_)) {
            // They may come from several pages.
            self.marks.start_anew();
        } else {
            self.adding = None;
            self.marks.clear();
        }
        self.viewer.open = false;
        // It has nowhere to fly back to.
        self.selection = None;
        self.viewer = Viewer::default();
        self.recall_look();
    }

    /// The chosen page, which comes up from below a little.
    fn page(&mut self, ui: &mut Ui) {
        let id = egui::Id::new("page");
        let context = ui.ctx().clone();
        let time = context.input(|input| input.time);
        let (page, since) = context
            .data(|data| data.get_temp::<(Page, f64)>(id))
            .filter(|(page, _)| *page == self.page)
            .unwrap_or_else(|| {
                context.data_mut(|data| data.insert_temp(id, (self.page, time)));
                (self.page, time)
            });
        let arrived = ((time - since) as f32 / 0.22).clamp(0.0, 1.0);
        let arrived = egui::emath::easing::cubic_out(arrived);
        if arrived < 1.0 {
            context.request_repaint();
        }
        let place = ui.available_rect_before_wrap();
        let place = place.with_min_y(place.top() + 14.0 * (1.0 - arrived));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(place).id_salt("page"));
        ui.multiply_opacity(arrived);
        match page {
            Page::Library(kind) => self.library_page(&mut ui, kind),
            Page::Discover(provider) => self.discover_page(&mut ui, provider),
            Page::Playlists(list) => self.playlists_page(&mut ui, list),
            Page::Settings(part) => self.settings_page(&mut ui, part),
        }
    }

    /// Where one is, what part of it, and what to look for there.
    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.set_min_height(42.0);
            ui.spacing_mut().item_spacing.x = if style::is_narrow(ui) { 20.0 } else { 26.0 };
            let library = matches!(self.page, Page::Library(_));
            if style::heading_link(ui, library, "Library").clicked() && !library {
                self.page = Page::Library(self.last_library);
            }
            let discover = matches!(self.page, Page::Discover(_));
            if style::heading_link(ui, discover, "Discover").clicked() && !discover {
                self.page = Page::Discover(self.last_provider);
            }
            let playlists = matches!(self.page, Page::Playlists(_));
            if style::heading_link(ui, playlists, "Playlists").clicked() && !playlists {
                let first = self.last_playlist.unwrap_or_else(|| self.first_playlist());
                self.page = Page::Playlists(first);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if style::icon_button(ui, icons::SETTINGS, "Settings").clicked()
                    && !matches!(self.page, Page::Settings(_))
                {
                    self.page = Page::Settings(Part::General);
                }
            });
        });
        ui.add_space(6.0);
        self.page_tabs(ui);
        if self.can_search() {
            ui.add_space(6.0);
            let size = vec2(ui.available_width(), BAR);
            // What is on the right comes first, and the search box gets the rest.
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                self.search_row(ui);
            });
        }
        ui.add_space(10.0);
    }

    fn can_search(&self) -> bool {
        match self.page {
            Page::Library(kind) => self.can_search_library(kind),
            Page::Discover(provider) => self.has_key(provider),
            Page::Playlists(_) | Page::Settings(_) => false,
        }
    }

    fn search_row(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.x = 8.0;
        if style::is_narrow(ui) {
            ui.spacing_mut().combo_width = 116.0;
        }
        match self.page {
            Page::Library(kind) => {
                self.library_tools(ui, kind);
                self.library_search(ui, kind);
            }
            Page::Discover(provider) => {
                self.discover_tools(ui, provider);
                self.discover_kinds(ui, provider);
                // The other half of a site may have been chosen just now.
                if self.page == Page::Discover(provider) {
                    self.discover_search(ui, provider);
                }
            }
            Page::Playlists(_) | Page::Settings(_) => {}
        }
    }

    fn page_tabs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if !matches!(self.page, Page::Playlists(_)) {
                return self.scrolling_tabs(ui);
            }
            let room = ui.available_width() - 42.0;
            ui.scope(|ui| {
                ui.set_max_width(room);
                self.scrolling_tabs(ui);
            });
            // Always in sight, however many there are.
            if style::icon_button(ui, icons::PLUS, "New playlist").clicked() {
                self.name_playlist(None, Vec::new());
            }
        });
    }

    fn scrolling_tabs(&mut self, ui: &mut Ui) {
        style::scrolling(ui, "tabs", |ui| match self.page {
            Page::Library(_) => {
                let all = [
                    (Page::Library(Kind::Image), icons::IMAGES, "Images"),
                    (Page::Library(Kind::Video), icons::FILM, "Videos"),
                    (Page::Library(Kind::Project), icons::GAMEPAD_2, "Wallpaper Engine"),
                    (Page::Library(Kind::Shader), icons::SPARKLES, "Animated"),
                ];
                style::pills(ui, "library", &mut self.page, &all);
            }
            Page::Discover(provider) => {
                let videos = if provider.has_both() { provider.is_videos() } else { self.videos };
                let sites = Provider::ALL.into_iter().filter(|site| !site.is_videos());
                let all = sites.map(|site| {
                    let icon = match site {
                        Provider::Workshop => icons::GAMEPAD_2,
                        Provider::Wallhaven => icons::MOUNTAIN,
                        _ => icons::CAMERA,
                    };
                    (Page::Discover(site.with_videos(videos)), icon, site.title())
                });
                style::pills(ui, "discover", &mut self.page, &all.collect::<Vec<_>>());
            }
            Page::Settings(_) => {
                let all = Part::ALL.map(|part| (Page::Settings(part), part.icon(), part.title()));
                style::pills(ui, "settings", &mut self.page, &all);
            }
            Page::Playlists(_) => self.playlist_tabs(ui),
        });
    }

    // ---- files from elsewhere -------------------------------------------

    /// Hears about files on Wayland. It ends before the window does.
    #[cfg(target_os = "linux")]
    pub fn listen_for_drops(&mut self, window: &eframe::CreationContext<'_>) {
        use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
        let Ok(handle) = window.display_handle() else { return };
        if let RawDisplayHandle::Wayland(wayland) = handle.as_raw() {
            let display = wayland.display.as_ptr();
            // SAFETY: the connection is closed after this program is done with the window.
            self.drops =
                unsafe { crate::drops::wayland::Listener::new(display, self.jobs.clone()) };
        }
    }

    fn receive_files(&mut self, context: &Context) {
        let (above, dropped) = context.input(|input| {
            let dropped = input.raw.dropped_files.iter().filter_map(|file| file.path.clone());
            (!input.raw.hovered_files.is_empty(), dropped.collect::<Vec<_>>())
        });
        if !dropped.is_empty() {
            self.dropped(dropped);
        }
        if !above && !self.dragging {
            return;
        }
        let playlist = match self.page {
            Page::Playlists(List::Own(index)) => self.settings.desktop.playlists.get(index),
            _ => None,
        };
        let text = match playlist {
            Some(playlist) => format!("Drop to add to {}", playlist.name),
            None => "Drop to add to your library".into(),
        };
        let layer = egui::LayerId::new(egui::Order::Foreground, "drop".into());
        let (painter, screen) = (context.layer_painter(layer), context.content_rect());
        let palette = style::on_picture(context);
        painter.rect_filled(screen, 0, egui::Color32::from_black_alpha(170));
        let ring = egui::Stroke::new(2.0_f32, palette.accent);
        painter.rect_stroke(screen.shrink(18.0), 18, ring, egui::StrokeKind::Inside);
        let middle = screen.center();
        let (place, white) = (Align2::CENTER_CENTER, egui::Color32::WHITE);
        let above = middle - vec2(0.0, 34.0);
        painter.text(above, place, icons::DOWNLOAD, style::icon_font(44.0), white);
        painter.text(middle + vec2(0.0, 22.0), place, text, style::bold_font(20.0), white);
        let about = "Images, videos and folders";
        painter.text(middle + vec2(0.0, 50.0), place, about, style::font(14.0), palette.weak);
    }

    fn dropped(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            let text = "Only files can be dropped here. Save the picture first.";
            return self.toast(true, text);
        }
        let sources = self.settings.wallpaper_sources.clone();
        let save_to = self.settings.desktop.save_to.clone();
        self.jobs.run(move |_| {
            let folder = |kind| crate::drops::folder(kind, &save_to);
            Event::Imported(crate::drops::import(&paths, &sources, folder))
        });
    }

    /// Looks for wallpapers there from now on.
    fn add_source(&mut self, kind: Kind, folder: &Path) {
        let sources = &mut self.settings.wallpaper_sources;
        let known = match kind {
            Kind::Video => &mut sources.video_folders,
            Kind::Project => &mut sources.wallpaper_engine_folders,
            Kind::Image | Kind::Shader => &mut sources.image_folders,
        };
        let has = |known: &String| {
            let known = crate::library::expand_home(known);
            // What is further inside is only found for files.
            folder == known || kind != Kind::Project && folder.starts_with(known)
        };
        if !known.iter().any(has) {
            known.push(folder.to_string_lossy().into_owned());
        }
    }

    fn imported(&mut self, imported: crate::drops::Imported) {
        for (kind, folder) in &imported.folders {
            self.add_source(*kind, folder);
        }
        for problem in imported.problems.iter().take(3) {
            self.toast(true, problem.as_str());
        }
        let kinds: Vec<_> =
            imported.folders.iter().chain(&imported.files).map(|(kind, _)| *kind).collect();
        let Some(first) = kinds.first() else { return };
        kinds.iter().for_each(|kind| self.scan(*kind));
        let folders = imported
            .folders
            .iter()
            .any(|(_, folder)| !imported.files.iter().any(|(_, file)| file.starts_with(folder)));
        if let Page::Playlists(List::Own(index)) = self.page {
            let files = imported.files.iter().map(|(_, file)| file.to_string_lossy().into_owned());
            let files: Vec<_> = files.collect();
            if !files.is_empty() {
                self.add_to_playlist(index, &files);
            }
            if let Some(own) = self.settings.desktop.playlists.get_mut(index).filter(|_| folders) {
                let folders = imported.folders.iter().map(|(_, folder)| folder);
                let folders = folders
                    .filter(|folder| !imported.files.iter().any(|(_, f)| f.starts_with(folder)))
                    .map(|folder| folder.to_string_lossy().into_owned());
                for folder in folders {
                    if !own.folders.contains(&folder) {
                        own.folders.push(folder);
                    }
                }
            }
            return;
        }
        let text = match imported.files.len() {
            0 => "The folder is part of your library now.".into(),
            1 => "1 wallpaper added to your library.".into(),
            count => format!("{count} wallpapers added to your library."),
        };
        self.toast(false, text);
        // To where they can be seen.
        if self.page != Page::Library(*first) {
            self.page = Page::Library(*first);
            self.page_changed();
        }
    }

    fn show_toasts(&mut self, context: &Context) {
        let now = Instant::now();
        self.toasts.retain(|toast| toast.until > now);
        let Some(next) = self.toasts.iter().map(|toast| toast.until).min() else { return };
        context.request_repaint_after(next - now + Duration::from_millis(20));
        let mut closed = None;
        // Where nothing else can be clicked.
        let (place, offset) = if self.viewer.open {
            (Align2::CENTER_TOP, vec2(0.0, 20.0))
        } else {
            (Align2::RIGHT_TOP, vec2(-MARGIN, 172.0))
        };
        let area = egui::Area::new("toasts".into()).order(egui::Order::Foreground);
        area.anchor(place, offset).show(context, |ui| {
            for (index, toast) in self.toasts.iter().enumerate() {
                let palette = style::palette(ui);
                let (icon, color) = if toast.is_error {
                    (icons::TRIANGLE_ALERT, palette.error)
                } else {
                    (icons::CIRCLE_CHECK, palette.success)
                };
                let arrived = ((now - toast.since).as_secs_f32() / 0.2).min(1.0);
                if arrived < 1.0 {
                    ui.ctx().request_repaint();
                }
                ui.scope(|ui| {
                    ui.multiply_opacity(arrived);
                    let frame = Frame::popup(ui.style()).inner_margin(Margin::symmetric(16, 12));
                    frame.show(ui, |ui| {
                        ui.set_max_width(380.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(icon).font(style::icon_font(18.0)).color(color),
                            );
                            ui.vertical(|ui| {
                                ui.set_max_width(300.0);
                                ui.add(egui::Label::new(&toast.text).wrap());
                            });
                            if style::icon_button(ui, icons::X, "Dismiss").clicked() {
                                closed = Some(index);
                            }
                        });
                    });
                });
            }
        });
        if let Some(index) = closed {
            self.toasts.remove(index);
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.save();
    }
}

/// What the search box has to say.
struct SearchBar<'a> {
    /// Names what is searched.
    hint: &'a str,
    /// The filters that are on.
    chips: &'a [String],
    busy: bool,
    count: Option<String>,
    /// What the button that starts over does.
    again: &'a str,
    /// Not while something else is in front of it.
    shortcuts: bool,
}

struct Searched {
    text: egui::Response,
    /// The filter that somebody has had enough of.
    removed: Option<usize>,
    again: bool,
}

impl SearchBar<'_> {
    /// Takes all the room there is.
    fn show(self, ui: &mut Ui, text: &mut String) -> Searched {
        let palette = style::palette(ui);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAR), Sense::hover());
        ui.painter().rect_filled(rect, 12, ui.visuals().text_edit_bg_color());
        let inside = egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(4.0, 0.0)))
            .layout(Layout::right_to_left(Align::Center));
        let ui = &mut ui.new_child(inside);
        ui.spacing_mut().item_spacing.x = 6.0;

        let mut again = style::small_icon_button(ui, icons::REFRESH_CW, self.again).clicked();
        again |= self.shortcuts && ui.input(|input| input.key_pressed(Key::F5));
        if self.busy {
            ui.spinner();
        } else if let Some(count) = self.count {
            ui.weak(count);
        }
        ui.add_space(4.0);

        let mut removed = None;
        for (index, chip) in self.chips.iter().enumerate() {
            let label = style::Label::new(ui, icons::X, chip, style::font(12.5));
            // There has to be room left to type.
            if ui.available_width() < label.width() + 232.0 {
                ui.weak(format!("+{}", self.chips.len() - index));
                break;
            }
            if style::chip(ui, label, &format!("Remove {chip}")).clicked() {
                removed = Some(index);
            }
        }

        let edit = egui::TextEdit::singleline(text)
            .hint_text(self.hint)
            .desired_width(ui.available_width() - 44.0)
            .frame(false)
            .vertical_align(Align::Center)
            .min_size(vec2(0.0, BAR))
            .margin(Margin { left: 34, right: 10, top: 8, bottom: 8 });
        let text = ui.add(edit);
        let place = rect.left_center() + vec2(22.0, 0.0);
        let color = if text.has_focus() { palette.text } else { palette.weak };
        let font = style::icon_font(15.0);
        ui.painter().text(place, Align2::CENTER_CENTER, icons::SEARCH, font, color);
        style::focus_ring(ui, &text, rect, 12);
        let find = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::F);
        if self.shortcuts && ui.input_mut(|input| input.consume_shortcut(&find)) {
            text.request_focus();
        }
        Searched { text, removed, again }
    }
}

fn file_name(path: &str) -> String {
    let path = path.trim_start_matches("builtin:");
    Path::new(path).file_name().map_or_else(|| path.into(), |name| name.to_string_lossy().into())
}

/// Opens the file manager.
fn reveal(path: &Path) -> Result<(), String> {
    let result = if cfg!(windows) {
        run("explorer", [format!("/select,{}", path.display())])
    } else if cfg!(target_os = "macos") {
        run("open", ["-R".as_ref(), path.as_os_str()])
    } else {
        open(if path.is_dir() { path } else { path.parent().unwrap_or(path) }.as_os_str())
    };
    result.map_err(|e| format!("Could not open the file manager: {e}"))
}

/// Opens a folder or an address with whatever is meant for it.
fn open(what: &OsStr) -> std::io::Result<()> {
    let program = match () {
        () if cfg!(windows) => "explorer",
        () if cfg!(target_os = "macos") => "open",
        () => "xdg-open",
    };
    run(program, [what])
}

fn run(
    program: &str,
    arguments: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> std::io::Result<()> {
    std::process::Command::new(program).args(arguments).spawn()?.wait().map(drop)
}

#[cfg(test)]
mod tests;

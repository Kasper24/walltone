//! The window.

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
mod pictures;
mod settings;
mod slider;
mod slideshow;
mod style;
mod transitions;
pub mod viewer;

use crate::api::{self, Http, Login, Provider};
use crate::apply::Look;
use crate::events::{Event, Jobs};
use crate::library::{Kind, Wallpaper};
use crate::service::Service;
use crate::settings::{Settings, Store};
use backdrop::{Backdrop, Strength};
use details::{Download, SteamRequest, ThemeState};
use discover::Search;
use egui::{pos2, vec2, Align, Align2, Context, Frame, Key, Layout, Margin, Rect, Sense, Ui};
use library::Shelf;
use pictures::{Origin, Pictures};
use settings::Part;
use slideshow::Slideshow;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};
use viewer::Viewer;
use walltone_protocol::{Playlist, Request, Source, Status};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Library(Kind),
    Discover(Provider),
    Slideshow,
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
    rescan: bool,
    searches: HashMap<Provider, Search>,
    keys: HashMap<&'static str, Result<Option<String>, String>>,
    loading_keys: HashSet<&'static str>,
    key_inputs: HashMap<&'static str, String>,

    selection: Option<Selection>,
    viewer: Viewer,
    look: Look,
    showing: bool,
    /// When that has worked the last time.
    shown: Option<Instant>,
    theme: ThemeState,
    downloads: HashMap<String, Download>,
    /// A workshop item that waits for the user to log in.
    steam: Option<SteamRequest>,
    login: Login,
    /// Somebody is scanning a code with their phone.
    scan: Option<login::Dialog>,
    /// Something may have been subscribed to in Steam, which is not here yet.
    visited_steam: bool,
    slideshow: Slideshow,
    autostart: bool,
    toasts: Vec<Toast>,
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
            rescan: false,
            searches: HashMap::new(),
            keys: HashMap::new(),
            loading_keys: HashSet::new(),
            key_inputs: HashMap::new(),
            selection: None,
            viewer: Viewer::default(),
            look,
            showing: false,
            shown: None,
            theme: ThemeState::default(),
            downloads: HashMap::new(),
            steam: None,
            login: Login::default(),
            scan: None,
            visited_steam: false,
            slideshow: Slideshow::default(),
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
            Event::Scanned(kind, found) => {
                let names = found.wallpapers.iter().map(|w| w.name.as_str());
                self.fonts.check(&self.jobs.context, names);
                self.shelves.entry(kind).or_default().fill(found.wallpapers);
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
        }
    }

    /// Works out which wallpapers are on a screen right now.
    fn update_active(&mut self) {
        let mut active = HashSet::new();
        let outputs = self.status.iter().flat_map(|status| &status.outputs);
        for scene in outputs.filter_map(|output| output.scene.as_ref()) {
            if let Source::Auto { path }
            | Source::Image { path }
            | Source::Video { path }
            | Source::Shader { path } = &scene.source
            {
                active.insert(PathBuf::from(path));
            }
        }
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

    /// Prefers what the daemon shows on the first screen.
    fn find_current(&self) -> Option<Arc<Wallpaper>> {
        let outputs = self.status.iter().flat_map(|status| &status.outputs);
        let path = outputs
            .filter_map(|output| output.scene.as_ref())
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

    fn start_slideshow(&mut self, playlist: Playlist) {
        // Scenes would cover it, or be covered by it.
        let outputs: Vec<String> = playlist.style.outputs.iter().map(|t| t.id.clone()).collect();
        let last = &mut self.settings.internal.last_wallpaper;
        last.retain(|output, _| !outputs.is_empty() && !outputs.contains(output));
        let screens = crate::engine::remembered(last, &[]);
        let assets = self.settings.wallpaper_sources.wallpaper_engine_assets_folder.clone();
        self.service.send(Request::Playlist(playlist));
        self.jobs.run(move |_| {
            if !crate::engine::is_running() {
                return Event::Done;
            }
            match crate::engine::show(&screens, &assets) {
                Ok(()) => Event::Done,
                Err(error) => Event::Problem(error),
            }
        });
        self.update_active();
    }

    /// Picks up what other programs have changed in the settings.
    fn reload(&mut self) {
        if !self.store.is_saved(&self.settings) {
            return;
        }
        if let Ok(settings) = self.store.reload() {
            if settings.wallpaper_sources != self.settings.wallpaper_sources {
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
            if std::mem::take(&mut self.visited_steam) {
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
        self.steam_dialog(context);
        self.login_dialog(context);
        self.show_toasts(context);

        self.pictures.end();
        // Not in the middle of typing or dragging.
        if !context.wants_keyboard_input() && !context.is_using_pointer() {
            if std::mem::take(&mut self.rescan) {
                self.shelves.values_mut().for_each(|shelf| shelf.scanned = false);
            }
            self.save();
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
            _ => {}
        }
        self.viewer.open = false;
        // It has nowhere to fly back to.
        self.selection = None;
        self.viewer = Viewer::default();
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
            Page::Slideshow => self.slideshow_page(&mut ui),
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
            let slideshow = self.page == Page::Slideshow;
            if style::heading_link(ui, slideshow, "Slideshow").clicked() {
                self.page = Page::Slideshow;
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
        if self.page == Page::Slideshow {
            return;
        }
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
            Page::Slideshow | Page::Settings(_) => false,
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
            Page::Slideshow | Page::Settings(_) => {}
        }
    }

    fn page_tabs(&mut self, ui: &mut Ui) {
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
            Page::Slideshow => {}
        });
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

    fn steam_dialog(&mut self, context: &Context) {
        let Some(request) = &self.steam else { return };
        let mut start = false;
        let mut close = false;
        let mut subscribe = false;
        let modal = egui::Modal::new("steam".into()).show(context, |ui| {
            ui.set_width(400.0);
            ui.spacing_mut().item_spacing.y = 12.0;
            ui.heading("Log in to Steam");
            let palette = style::palette(ui);
            match &request.problem {
                Some(problem) => {
                    ui.colored_label(palette.error, format!("{} {problem}", icons::TRIANGLE_ALERT))
                }
                None => ui.weak(
                    "Downloading needs an account that owns Wallpaper Engine. The password only \
                     goes to steamcmd, which remembers it, so this is needed just once.",
                ),
            };
            let login = &mut self.login;
            let mut entered = false;
            for (hint, value, secret) in [
                ("User name", &mut login.username, false),
                ("Password", &mut login.password, true),
                ("Steam Guard code, if you use one", &mut login.guard, false),
            ] {
                let edit = egui::TextEdit::singleline(value)
                    .hint_text(hint)
                    .password(secret)
                    .desired_width(f32::INFINITY)
                    .margin(vec2(12.0, 10.0));
                let left = ui.add(edit).lost_focus();
                entered |= left && ui.input(|input| input.key_pressed(Key::Enter));
            }
            ui.horizontal(|ui| {
                let ready = !login.username.trim().is_empty();
                start = style::primary_button(ui, ready, icons::DOWNLOAD, "Download").clicked();
                start |= entered && ready;
                close = style::button(ui, true, "", "Cancel", None).clicked();
            });
            ui.separator();
            ui.weak(
                "Or subscribe to it in Steam, without a password here. If Wallpaper Engine is \
                 installed there, it shows up in your library by itself.",
            );
            let icon = icons::EXTERNAL_LINK;
            subscribe = style::button(ui, true, icon, "Open in Steam", None).clicked();
        });
        if !(start || close || subscribe || modal.should_close()) {
            return;
        }
        let Some(SteamRequest { item, then, .. }) = self.steam.take() else { return };
        let login = self.login.clone();
        self.login.password.clear();
        self.login.guard.clear();
        if start {
            self.download_from_steam(&item, then, login);
        } else if subscribe {
            self.visited_steam = true;
            let page = format!("steam://url/CommunityFilePage/{}", item.id);
            self.jobs.run(move |_| match open(page.as_ref()) {
                Ok(()) => Event::Done,
                Err(error) => Event::Problem(format!("Could not open Steam: {error}")),
            });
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

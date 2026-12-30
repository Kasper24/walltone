//! Uses the window like a person would, without a screen.

#[cfg(unix)]
use super::details::Then;
use super::*;
#[cfg(unix)]
use crate::events::Pick;
use crate::settings::UiTheme;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use std::fs;
use std::sync::Once;
#[cfg(unix)]
use walltone_protocol::{Effect, Scaling};

/// Nothing here may touch the user's files, passwords or wallpaper.
fn root() -> PathBuf {
    static ONCE: Once = Once::new();
    let root = std::env::temp_dir().join(format!("walltone-ui-{}", std::process::id()));
    ONCE.call_once(|| {
        fs::create_dir_all(&root).unwrap();
        let runtime = root.join("walltone-runtime");
        // thumbnail FROM TO --width 640
        fs::write(&runtime, "#!/bin/sh\n[ \"$1\" = thumbnail ] && cp \"$2\" \"$3\"\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
        }
        for (name, value) in [
            ("WALLTONE_RUNTIME_BIN", runtime),
            ("WALLTONE_ENGINE_BIN", root.join("no-engine")),
            ("XDG_DATA_HOME", root.join("data")),
            ("HOME", root.join("home")),
            ("WALLTONE_SOCKET", root.join("no-daemon")),
            ("XDG_CACHE_HOME", root.join("cache")),
            ("XDG_CONFIG_HOME", root.join("config")),
            ("DBUS_SESSION_BUS_ADDRESS", root.join("no-bus")),
            // Nobody is asked for anything, even if a test starts a search.
            ("HTTPS_PROXY", "http://127.0.0.1:9".into()),
        ] {
            std::env::set_var(name, value);
        }
        fs::create_dir_all(root.join("cache/walltone/thumbnails")).unwrap();
    });
    root
}

struct Window {
    harness: Harness<'static, App>,
    config: PathBuf,
}

impl Window {
    fn open(name: &str, change: impl FnOnce(&mut Settings, &Path)) -> Self {
        let folder = root().join(name);
        fs::create_dir_all(&folder).unwrap();
        let config = folder.join("config.json");
        let (store, mut settings, problem) = Store::open(config.clone());
        assert_eq!(problem, None);
        settings.app.restore_wallpaper_on_start = false;
        change(&mut settings, &folder);
        let harness =
            Harness::builder().with_size(vec2(1240.0, 800.0)).build_eframe_like(store, settings);
        Self { harness, config }
    }

    /// Draws until something is there. Most of the work happens on other threads.
    fn wait(&mut self, what: &str, ready: impl Fn(&Harness<'static, App>) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready(&self.harness) {
            if Instant::now() > deadline {
                let nodes = self.harness.root().children_recursive();
                let labels: Vec<_> =
                    nodes.filter_map(|node| node.accesskit_node().label()).collect();
                panic!("waited in vain for {what}, saw only {labels:?}");
            }
            std::thread::sleep(Duration::from_millis(5));
            self.harness.step();
        }
    }

    fn wait_for(&mut self, label: &str) {
        self.wait(label, |harness| harness.query_all_by_label(label).next().is_some());
    }

    fn click(&mut self, label: &str) {
        self.wait_for(label);
        // Windows and menus find their place in the first frame, which nobody gets to see.
        self.harness.step();
        self.harness.query_all_by_label(label).next().unwrap().click();
        self.harness.step();
        self.harness.step();
    }

    fn has(&self, label: &str) -> bool {
        self.harness.query_all_by_label(label).next().is_some()
    }

    fn saved(&self) -> serde_json::Value {
        fs::read(&self.config)
            .map_or(serde_json::Value::Null, |text| serde_json::from_slice(&text).unwrap())
    }
}

trait Build {
    fn build_eframe_like(self, store: Store, settings: Settings) -> Harness<'static, App>;
}

impl Build for egui_kittest::HarnessBuilder<App> {
    fn build_eframe_like(self, store: Store, settings: Settings) -> Harness<'static, App> {
        let context = Context::default();
        let app = App::new(&context, store, settings, None);
        let mut ready = false;
        let show = move |context: &Context, app: &mut App| {
            if std::mem::replace(&mut ready, true) {
                app.show(context);
            } else {
                // The harness has a context of its own. Fonts arrive with the next frame.
                app.fonts = fonts::Fonts::new(context, None);
                style::apply(context, app.settings.app.ui_theme);
            }
        };
        let mut harness = self.build_state(show, app);
        harness.step();
        harness
    }
}

#[cfg(unix)]
fn pictures(folder: &Path) -> String {
    let folder = folder.join("pictures");
    fs::create_dir_all(&folder).unwrap();
    for (name, color) in
        [("Forest", [20, 90, 40]), ("Ocean", [20, 60, 150]), ("Desert", [200, 150, 90])]
    {
        let picture = image::RgbImage::from_fn(64, 36, |x, y| {
            image::Rgb([
                color[0],
                color[1].saturating_add(x as u8),
                color[2].saturating_add(y as u8),
            ])
        });
        picture.save(folder.join(format!("{name}.png"))).unwrap();
    }
    folder.to_str().unwrap().into()
}

#[test]
fn every_page_can_be_drawn() {
    for theme in [UiTheme::Dark, UiTheme::Light] {
        let mut window = Window::open("pages", |settings, _| settings.app.ui_theme = theme);
        for kind in [Kind::Image, Kind::Video, Kind::Project, Kind::Shader] {
            window.harness.state_mut().page = Page::Library(kind);
            window.harness.run_steps(3);
        }
        // Without the ones that would really ask a server.
        for provider in Provider::ALL.into_iter().filter(|p| p.key().is_some()) {
            window.harness.state_mut().page = Page::Discover(provider);
            window.wait_for("Get a key");
        }
        window.click("Playlists");
        window.wait_for("Change every");
        window.click("Settings");
        window.wait_for("Accounts");
    }
}

#[cfg(unix)]
#[test]
fn finding_and_selecting_a_wallpaper() {
    let mut window = Window::open("library", |settings, folder| {
        settings.wallpaper_sources.image_folders = vec![pictures(folder)];
    });
    window.wait_for("Forest");
    assert!(window.has("Ocean") && window.has("Desert"));
    window.wait("thumbnails", |harness| harness.state().pictures.is_idle());

    window.click("Ocean");
    window.wait_for("Set wallpaper");
    window.click("Colors");
    window.wait("the theme", |harness| matches!(harness.state().theme.theme, Some(Ok(_))));
    window.wait("swatches", |harness| harness.query_by_label_contains("base0F #").is_some());
    window.click("Material");
    window.wait("swatches", |harness| harness.query_by_label_contains("primary #").is_some());

    window.harness.key_press(Key::Escape);
    window.wait("the picture to fly back", |harness| !harness.state().viewer.open);
    window.harness.run_steps(3);
    assert!(!window.has("Set wallpaper"));

    let search = window.harness.get_by_role(egui::accesskit::Role::TextInput);
    search.focus();
    window.harness.step();
    window.harness.get_by_role(egui::accesskit::Role::TextInput).type_text("des");
    window.harness.step();
    window.harness.step();
    assert!(window.has("Desert") && !window.has("Forest"));
    window.wait_for("1 of 3");

    // Somebody has put another one there.
    let folder = root().join("library/pictures");
    fs::copy(folder.join("Desert.png"), folder.join("Desert at night.png")).unwrap();
    window.harness.key_press(Key::F5);
    window.wait_for("Desert at night");
    window.wait_for("2 of 4");
    fs::remove_file(folder.join("Desert at night.png")).unwrap();
    window.click("Look for new files");
    window.wait_for("1 of 3");
}

#[cfg(unix)]
#[test]
fn search_is_only_there_if_there_is_something_to_find() {
    let mut window = Window::open("rows", |settings, folder| {
        settings.wallpaper_sources.image_folders = vec![pictures(folder)];
    });
    window.wait_for("Look for new files");
    window.click("Videos");
    window.wait_for("No videos yet");
    window.harness.run_steps(2);
    assert!(!window.has("Look for new files"));
    window.click("Animated");
    assert!(!window.has("Look for new files"));
    window.harness.state_mut().page = Page::Discover(Provider::PexelsImages);
    window.wait_for("Get a key");
    assert!(!window.has("Search again"));
}

/// Nothing may be cut off or lie on top of something else, however small the window is.
#[test]
fn the_header_fits() {
    let mut window = Window::open("header", |_, _| ());
    let app = window.harness.state_mut();
    for provider in Provider::ALL {
        if let Some(key) = provider.key() {
            app.keys.insert(key, Ok(Some("key".into())));
        }
        app.searches.insert(provider, Search::started(1));
    }
    for width in [820.0, 999.0, 1000.0, 1100.0, 1240.0, 1900.0] {
        window.harness.set_size(vec2(width, 520.0));
        for provider in Provider::ALL {
            window.harness.state_mut().page = Page::Discover(provider);
            window.harness.run_steps(3);
            let harness = &window.harness;
            let rect = |label: &str| {
                let node = harness.query_all_by_label(label).next();
                node.unwrap_or_else(|| panic!("no {label} at {width}")).rect()
            };
            let text = harness.get_by_role(egui::accesskit::Role::TextInput).rect();
            assert!(text.width() >= 180.0, "{provider:?} at {width}: {text:?}");
            let mut row = vec![text, rect("Search again")];
            if provider.has_both() {
                row.extend([rect("Images"), rect("Videos")]);
            }
            let menu = harness.query_all_by_label_contains(icons::SLIDERS_HORIZONTAL).next();
            row.push(menu.expect("the filters").rect());
            for (left, right) in row.iter().zip(&row[1..]) {
                assert!(left.right() <= right.left(), "{provider:?} at {width}: {row:?}");
            }
            assert!(row.last().unwrap().right() <= width - MARGIN + 1.0);
            let tabs = ["Wallhaven", "Unsplash", "Pexels", "Pixabay", "Wallpaper Engine"];
            for (above, tab) in std::iter::repeat(rect("Library")).zip(tabs.map(rect)) {
                assert!(above.bottom() <= tab.top() && tab.bottom() <= text.top());
                assert!(tab.right() <= width - MARGIN, "{tab:?} at {width}");
            }
        }
    }
}

#[test]
fn settings_are_saved() {
    let mut window = Window::open("settings", |_, _| ());
    window.click("Settings");
    // Tests start with it off.
    for expected in [true, false] {
        window.click("Bring the wallpaper back when Walltone opens");
        window.harness.run_steps(3);
        assert_eq!(window.saved()["app"]["restoreWallpaperOnStart"], expected);
    }

    let path = window.config.with_file_name("walls").to_str().unwrap().to_string();
    let app = window.harness.state_mut();
    app.picked(crate::events::Pick::ImageFolder, Path::new(&path));
    window.harness.run_steps(3);
    assert_eq!(window.saved()["wallpaperSources"]["imageFolders"][0], path);
}

#[test]
fn problems_are_shown_and_can_be_closed() {
    let mut window = Window::open("problems", |_, _| ());
    window.harness.state_mut().handle(Event::Problem("Something broke.".into()));
    window.harness.run_steps(2);
    window.wait_for("Something broke.");
    window.click("Dismiss");
    assert!(!window.has("Something broke."));
}

#[test]
fn search_results() {
    let mut window = Window::open("search", |_, _| ());
    let item = |id: &str| api::Item {
        id: id.into(),
        name: format!("Photo {id}"),
        kind: api::Kind::Image,
        thumbnail: "https://127.0.0.1:9/thumbnail".into(),
        larger: None,
        download: "https://127.0.0.1:9/full".into(),
        page: "https://127.0.0.1:9/".into(),
        size: Some((3840, 2160)),
        author: Some("Someone".into()),
        tags: Vec::new(),
        facts: None,
    };
    let app = window.harness.state_mut();
    app.page = Page::Discover(Provider::Unsplash);
    app.keys.insert("apiKeys.unsplash", Ok(Some("key".into())));
    // As if it had been asked for.
    app.searches.insert(Provider::Unsplash, Search::started(7));
    let page = api::Page { items: vec![item("a"), item("b"), item("a")], total: 2, next: None };
    app.handle(Event::Searched(Provider::Unsplash, 6, Err("too late".into())));
    app.handle(Event::Searched(Provider::Unsplash, 7, Ok(page)));
    window.harness.run_steps(2);
    assert!(window.has("Photo a") && window.has("Photo b") && window.has("2 results"));
    window.click("Photo b");
    window.wait_for("3840 × 2160, by Someone");

    // Nothing listens there, which has to end in an explanation.
    window.click("Download");
    window.wait("an error", |harness| {
        harness.query_by_label_contains("Could not download Photo b").is_some()
    });
    assert!(window.harness.state().downloads.is_empty());
}

#[test]
fn images_and_videos_of_a_site() {
    let mut window = Window::open("halves", |_, _| ());
    let app = window.harness.state_mut();
    app.keys.insert("apiKeys.pexels", Ok(Some("key".into())));
    app.keys.insert("apiKeys.pixabay", Ok(Some("key".into())));
    app.page = Page::Discover(Provider::Unsplash);
    window.harness.run_steps(2);
    // This one has nothing but pictures.
    assert!(!window.has("Videos"));
    for (label, page) in [
        ("Pexels", Provider::PexelsImages),
        ("Videos", Provider::PexelsVideos),
        // Whoever looks for videos does so everywhere.
        ("Pixabay", Provider::PixabayVideos),
        ("Unsplash", Provider::Unsplash),
        ("Pexels", Provider::PexelsVideos),
        ("Images", Provider::PexelsImages),
        ("Pixabay", Provider::PixabayImages),
    ] {
        window.click(label);
        assert_eq!(window.harness.state().page, Page::Discover(page), "{label}");
    }
}

#[test]
fn kinds_of_workshop_wallpapers() {
    let mut window = Window::open("kinds", |_, _| ());
    let app = window.harness.state_mut();
    app.searches.insert(Provider::Workshop, Search::started(1));
    app.page = Page::Discover(Provider::Workshop);
    let one = |harness: &Harness<'static, App>, key: &str| {
        let searched = harness.state().searches[&Provider::Workshop].searched();
        searched.get(key).and_then(|values| values.first().cloned())
    };
    window.click("Scene");
    assert_eq!(one(&window.harness, "type").as_deref(), Some("Scene"));

    // Genres are in the menu, which does not have to be closed to see what they find.
    assert!(!window.has("Landscape"));
    window.click(&format!("{} Filters", icons::SLIDERS_HORIZONTAL));
    let since = Instant::now();
    window.click("Landscape");
    // Somebody may want to choose more, but not if this computer is slow.
    let soon = one(&window.harness, "genre").is_none();
    assert!(soon || since.elapsed() >= discover::PAUSE);
    window.wait("the search", |harness| one(harness, "genre").as_deref() == Some("Landscape"));
    assert!(window.has("Landscape"));
    assert_eq!(one(&window.harness, "type").as_deref(), Some("Scene"));
    window.wait_for(&format!("{} Filters (1)", icons::SLIDERS_HORIZONTAL));

    // The menu is in front of the types while it is open.
    window.harness.key_press(Key::Escape);
    window.harness.run_steps(3);
    assert!(!window.has("Landscape"));
    window.click("All");
    assert_eq!(one(&window.harness, "type"), None);
    assert_eq!(one(&window.harness, "genre").as_deref(), Some("Landscape"));

    // What is on can be taken off again without the menu.
    window.click("Scene");
    // It moves a bit when the number of results arrives.
    window.wait("the answer", |h| !h.state().searches[&Provider::Workshop].is_loading());
    window.click("Remove Landscape");
    assert_eq!(one(&window.harness, "genre"), None);
    assert_eq!(one(&window.harness, "type").as_deref(), Some("Scene"));
    window.harness.run_steps(2);
    assert!(!window.has("Remove Landscape") && !window.has("Remove Scene"));

    // Only icons are left in a small window, but they still have names.
    window.harness.set_size(vec2(820.0, 560.0));
    window.harness.run_steps(3);
    window.click("Web");
    assert_eq!(one(&window.harness, "type").as_deref(), Some("Web"));
}

#[cfg(unix)]
#[test]
fn workshop_downloads() {
    let mut window = Window::open("steam", |settings, folder| {
        let owned = folder.join("projects/42");
        fs::create_dir_all(&owned).unwrap();
        fs::write(owned.join("project.json"), r#"{"title":"Old","preview":"p.gif"}"#).unwrap();
        settings.wallpaper_sources.wallpaper_engine_folders =
            vec![folder.join("projects").to_str().unwrap().into()];
    });
    let item = |id: &str, name: &str| {
        Arc::new(api::Item {
            id: id.into(),
            name: name.into(),
            kind: api::Kind::Workshop,
            thumbnail: "https://127.0.0.1:1/a".into(),
            larger: None,
            download: String::new(),
            page: String::new(),
            size: None,
            author: None,
            tags: vec!["Scene".into(), "HDR".into(), "Everyone".into()],
            facts: Some(api::Facts { about: "It rains.".into(), ..api::Facts::default() }),
        })
    };
    let app = window.harness.state_mut();
    app.searches.insert(Provider::Workshop, Search::started(1));
    app.page = Page::Discover(Provider::Workshop);
    let items = vec![item("42", "Old").as_ref().clone(), item("43", "Rain").as_ref().clone()];
    let page = api::Page { items, total: 2, next: None };
    app.handle(Event::Searched(Provider::Workshop, 1, Ok(page)));
    window.wait("the library", |harness| harness.state().owned(&item("42", "")).is_some());

    // It is here already, so nobody has to log in for it.
    window.harness.state_mut().download(&item("42", "Old"), Then::Nothing);
    window.wait_for("It is in your library already.");
    assert!(window.harness.state().scan.is_none());

    window.click("Rain");
    window.wait_for("It rains.");
    window.click("Download");
    window.wait_for("Log in to Steam");
    window.click("Cancel");
    window.harness.run_steps(2);
    assert!(!window.has("Log in to Steam"));

    // It goes on by itself after logging in, but nobody can be reached from here.
    window.click("Download");
    window.wait_for("Open in Steam");
    let account = crate::steam::login::Account { name: "me".into(), token: "t0ken".into() };
    let logged_in = Event::LoggedIn(api::Stop::default(), Ok((account, None)));
    window.harness.state_mut().handle(logged_in);
    assert!(window.harness.state().downloads.contains_key("43"));
    window.wait("the end", |harness| harness.state().downloads.is_empty());
    window.wait("the reason", |h| h.query_by_label_contains("Could not reach Steam").is_some());
    let app = window.harness.state_mut();
    assert!(app.scan.is_none() && app.account().is_some());

    // Steam does not know the account any more.
    app.download(&item("43", "Rain"), Then::Nothing);
    let download = app.downloads.remove("43").unwrap();
    app.downloaded(download, Err(api::Problem::Login("Who?".into())));
    window.wait_for("Open in Steam");
    assert_eq!(window.harness.state().account(), None);
    window.click("Cancel");

    // Leads to everything of that kind. The others are of no use.
    assert!(!window.has("Everyone"));
    window.click("HDR");
    let search = &window.harness.state().searches[&Provider::Workshop];
    assert_eq!(search.chosen()["features"], ["HDR"]);
    assert!(!window.harness.state().viewer.open);
}

#[test]
fn logging_in_with_a_phone() {
    use crate::steam::login::{Account, Step};
    let mut window = Window::open("login", |_, _| ());
    window.harness.state_mut().page = Page::Settings(Part::Keys);
    window.wait_for("Log in to Steam");
    window.click("Log in to Steam");
    // Nobody can be reached from here.
    window.wait_for("Get a new code");
    window.wait("the reason", |h| h.query_by_label_contains("Could not reach Steam").is_some());

    // As if somebody could.
    let show = |window: &mut Window, step| {
        let app = window.harness.state_mut();
        app.handle(Event::LoginStep(api::Stop::default(), step));
        window.harness.run_steps(3);
    };
    show(&mut window, Step::Code("https://s.team/q/1/1234567890123456789".into()));
    assert!(window.has("Code to scan") && !window.has("Get a new code"));
    show(&mut window, Step::Scanned);
    assert!(window.has("Now confirm it on your phone.") && !window.has("Code to scan"));

    let account = Account { name: "somebody".into(), token: "t0ken".into() };
    let result = Ok((account, Some("It is full.".into())));
    window.harness.state_mut().handle(Event::LoggedIn(api::Stop::default(), result));
    window.wait_for("Log out");
    assert!(window.has("somebody") && window.harness.state().scan.is_none());
    window.wait("a warning", |h| h.query_by_label_contains("It is full.").is_some());

    window.click("Log out");
    window.wait_for("Log in to Steam");
    assert_eq!(window.harness.state().account(), None);

    // A code that comes after it was closed does not open it again.
    window.click("Log in to Steam");
    window.wait_for("Get a new code");
    window.click("Cancel");
    window.harness.run_steps(3);
    let stop = api::Stop::default();
    stop.set();
    let late = Event::LoginStep(stop, Step::Scanned);
    window.harness.state_mut().handle(late);
    window.harness.run_steps(3);
    assert!(!window.has("Cancel"));
}

#[cfg(unix)]
#[test]
fn options_of_a_scene() {
    let mut window = Window::open("options", |settings, folder| {
        let clock = r#""clock": { "type": "bool", "text": "Clock", "order": 1, "value": true }"#;
        let size = r#""size": { "type": "slider", "text": "Clock size", "order": 2, "value": 1,
                      "min": 0, "max": 3, "condition": "clock.value" },
                      "color": { "type": "color", "text": "Color", "order": 3, "value": "1 1 1" },
                      "name": { "type": "textinput", "text": "Name", "order": 4, "value": "Me" },
                      "day": { "type": "combo", "text": "Which of the days it should be",
                               "order": 5, "value": "2", "options": [
                          { "label": "Monday", "value": "1" }, { "label": "Friday", "value": 2 }
                      ] }"#;
        for (name, kind, properties) in [
            ("City", "scene", format!("{clock}, {size}")),
            ("Forest", "scene", r#""schemecolor": { "type": "color", "value": "0 0 0" }"#.into()),
            ("Page", "web", clock.into()),
        ] {
            let project = folder.join("projects").join(name);
            fs::create_dir_all(&project).unwrap();
            image::RgbImage::new(16, 9).save(project.join("preview.png")).unwrap();
            let text = format!(
                r#"{{ "title": "{name}", "type": "{kind}", "file": "x", "preview": "preview.png",
                      "general": {{ "properties": {{ {properties} }} }} }}"#
            );
            fs::write(project.join("project.json"), text).unwrap();
        }
        let projects = folder.join("projects").to_str().unwrap().to_string();
        settings.wallpaper_sources.wallpaper_engine_folders = vec![projects];
        // Set up before, and left alone here.
        let look = crate::apply::Look { speed: 2.0, ..Default::default() };
        settings.desktop.looks.insert("Page".into(), look);
    });
    window.harness.state_mut().page = Page::Library(Kind::Project);
    window.click("City");
    window.click("Options");
    window.wait_for("Clock size");
    for label in ["Color", "Name", "Which of the days it should be"] {
        assert!(window.has(label), "{label}");
    }
    window.click("Clock");
    assert!(!window.has("Clock size"));
    window.harness.state_mut().look.engine.volume = 30;
    window.harness.run_steps(3);
    let looks = window.saved()["desktop"]["looks"].clone();
    assert_eq!(looks["City"]["own"], serde_json::json!({ "clock": "false" }));
    assert_eq!(looks["City"]["engine"]["volume"], 30);

    // Others have their own options, or none that do something.
    for (name, volume, speed) in [("Forest", 30, 1.0), ("Page", 100, 2.0)] {
        window.harness.key_press(Key::ArrowRight);
        window.harness.run_steps(3);
        // The tab stays until it is known that there is nothing to change.
        window.wait("no options", |harness| !harness.state().has_options(true));
        window.harness.run_steps(2);
        let state = window.harness.state();
        assert_eq!(state.selection.as_ref().unwrap().name(), name);
        assert!(state.look.own.is_empty() && !state.has_options(false));
        assert_eq!((state.look.engine.volume, state.look.speed), (volume, speed), "{name}");
        assert!(!window.has("Options"));
    }
    assert!(window.saved()["desktop"]["looks"]["Forest"].is_null());

    // What is on its way to the screen is not the one that is open.
    let project = root().join("options/projects/City");
    let city = Wallpaper::from_project(&project).unwrap();
    let look = window.harness.state_mut().look_to_show(&city);
    assert_eq!((look.own.len(), look.engine.volume), (1, 30));

    window.harness.key_press(Key::ArrowLeft);
    window.harness.run_steps(3);
    window.harness.key_press(Key::ArrowLeft);
    window.harness.run_steps(3);
    window.click("Options");
    // The page is not left for the next one.
    window.harness.key_press(Key::Escape);
    window.wait("it to close", |harness| harness.state().selection.is_none());
    window.click("City");
    window.click("Reset these options");
    window.wait_for("Clock size");
    window.harness.run_steps(2);
    assert_eq!(window.saved()["desktop"]["looks"]["City"]["own"], serde_json::json!({}));
}

#[cfg(unix)]
#[test]
fn colors_can_be_typed() {
    let mut window = Window::open("colors", |settings, folder| {
        settings.wallpaper_sources.image_folders = vec![pictures(folder)];
    });
    window.click("Ocean");
    let tint = Effect::Tint { color: "#4060a0".into(), amount: 0.5 };
    window.harness.state_mut().look.effects = vec![tint];
    window.harness.state_mut().look.scaling = Scaling::Fit;
    window.click("Screen");
    window.wait_for("Background");
    window.click("Effects");
    window.wait_for("Tint color");
    let field = |harness: &Harness<'static, App>, text: &str| {
        harness.query_all_by_value(text).next().map(|node| node.focus()).is_some()
    };
    assert!(field(&window.harness, "#4060a0"));
    window.harness.run_steps(2);
    window.harness.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    window.harness.event(egui::Event::Text("#ff0".into()));
    window.harness.run_steps(2);
    window.harness.event(egui::Event::Text("011".into()));
    window.harness.run_steps(2);
    let expected = Effect::Tint { color: "#ff0011".into(), amount: 0.5 };
    assert_eq!(window.harness.state().look.effects, [expected]);
}

#[cfg(unix)]
fn favorites(window: &Window) -> Vec<String> {
    let all = &window.harness.state().settings.desktop.favorites;
    all.iter().map(|path| Path::new(path).file_stem().unwrap().to_str().unwrap().into()).collect()
}

#[cfg(unix)]
#[test]
fn favorites_with_the_mouse_and_the_keys() {
    let mut window = Window::open("favorites", |settings, folder| {
        settings.wallpaper_sources.image_folders = vec![pictures(folder)];
    });
    window.wait_for("Forest");
    window.harness.run_steps(3);
    // The heart is there as soon as the mouse is above the picture.
    window.harness.get_by_label("Forest").hover();
    window.harness.run_steps(3);
    window.click("Add to favorites (F)");
    assert_eq!(favorites(&window), ["Forest"]);

    window.harness.get_by_label("Ocean").hover();
    window.harness.run_steps(3);
    window.harness.key_press(Key::F);
    window.harness.run_steps(2);
    assert_eq!(favorites(&window), ["Forest", "Ocean"]);

    window.click("Only show favorites");
    window.harness.run_steps(2);
    assert!(window.has("Forest") && !window.has("Desert"));
    window.wait_for("2 of 3");
    window.click("Show all wallpapers");
    window.harness.run_steps(2);
    assert!(window.has("Desert"));

    // It is only a letter while somebody types.
    let search = window.harness.get_by_role(egui::accesskit::Role::TextInput);
    search.focus();
    window.harness.step();
    window.harness.get_by_label("Desert").hover();
    window.harness.key_press(Key::F);
    window.harness.run_steps(2);
    assert_eq!(favorites(&window), ["Forest", "Ocean"]);

    // Also when it is open.
    window.click("Ocean");
    window.wait_for("Set wallpaper");
    window.harness.key_press(Key::F);
    window.harness.run_steps(2);
    assert_eq!(favorites(&window), ["Forest"]);
    window.wait("saving", |harness| !harness.state().settings.desktop.favorites.is_empty());
    window.harness.run_steps(3);
    assert_eq!(window.saved()["desktop"]["favorites"].as_array().unwrap().len(), 1);
}

#[cfg(unix)]
#[test]
fn choosing_tags() {
    let mut window = Window::open("tags", |settings, folder| {
        let projects = folder.join("projects");
        // Enough of them to be searched.
        let many: Vec<_> = (0..40).map(|index| format!("\"Tag {index}\"")).collect();
        let many = many.join(",");
        for (id, name, tags) in [
            ("1", "Harbor", "\"Anime\", \"scene\""),
            ("2", "Meadow", "\"Nature\""),
            ("3", "Reef", &many),
        ] {
            let project = projects.join(id);
            fs::create_dir_all(&project).unwrap();
            let picture = image::RgbImage::from_pixel(40, 40, image::Rgb([90, 120, 160]));
            picture.save(project.join("preview.png")).unwrap();
            let text = format!(
                r#"{{"title": "{name}", "type": "scene", "preview": "preview.png",
                    "file": "scene.json", "tags": [{tags}]}}"#
            );
            fs::write(project.join("project.json"), text).unwrap();
        }
        settings.wallpaper_sources.wallpaper_engine_folders =
            vec![projects.to_str().unwrap().into()];
    });
    window.harness.state_mut().page = Page::Library(Kind::Project);
    window.wait_for("Harbor");
    window.click(&format!("{} Tags", icons::TAG));
    window.click("Anime");
    window.wait_for("1 of 3");
    // It stays open, because one tag often is not enough.
    window.click("Nature");
    window.wait_for("2 of 3");
    window.click("Has all of them");
    window.wait_for("0 of 3");
    window.click("Clear all");
    window.wait("everything", |harness| {
        ["Harbor", "Meadow", "Reef"].iter().all(|name| harness.query_by_label(name).is_some())
    });
    let widest = window.harness.get_by_label("Has all of them").rect().right();
    window.harness.run_steps(30);
    assert_eq!(window.harness.get_by_label("Has all of them").rect().right(), widest);
    let search = |harness: &Harness<'static, App>| {
        harness.query_all_by_role(egui::accesskit::Role::TextInput).last().unwrap().focus();
    };
    search(&window.harness);
    window.harness.step();
    let input = window.harness.query_all_by_role(egui::accesskit::Role::TextInput).last();
    input.unwrap().type_text("tag 3");
    window.wait("fewer tags", |harness| harness.query_by_label("Nature").is_none());
    assert!(window.has("Tag 3") && window.has("Tag 39") && !window.has("Tag 4"));
    assert!(window.has("Has any of them"));
    window.harness.key_press(Key::Escape);
    window.harness.run_steps(3);
    assert!(!window.has("Has any of them"));
}

#[cfg(unix)]
#[test]
fn walking_through_the_grid() {
    let mut window = Window::open("walking", |settings, folder| {
        settings.wallpaper_sources.image_folders = vec![pictures(folder)];
    });
    window.wait_for("Forest");
    window.harness.run_steps(2);
    let focused = |window: &Window| {
        let nodes = window.harness.root().children_recursive();
        let mut focused = nodes.filter(|node| node.accesskit_node().is_focused());
        focused.find_map(|node| node.accesskit_node().label())
    };
    let mut seen = Vec::new();
    for _ in 0..3 {
        window.harness.key_press(Key::ArrowRight);
        window.harness.run_steps(3);
        seen.push(focused(&window).expect("a wallpaper"));
    }
    let mut sorted = seen.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, ["Desert", "Forest", "Ocean"]);
    window.harness.key_press(Key::Home);
    window.harness.run_steps(3);
    assert_eq!(focused(&window).as_ref(), Some(&seen[0]));
    window.harness.key_press(Key::Space);
    window.wait_for("Set wallpaper");
    // From here on they go from one wallpaper to the next.
    window.harness.run_steps(3);
    window.harness.key_press(Key::ArrowRight);
    window.harness.run_steps(3);
    let shown = window.harness.state().selection.clone();
    assert!(matches!(shown, Some(Selection::Local(w)) if w.name == seen[1]));
}

#[cfg(unix)]
#[test]
fn a_playlist_of_several() {
    let mut window = Window::open("playlists", |settings, folder| {
        settings.wallpaper_sources.image_folders = vec![pictures(folder)];
    });
    window.wait_for("Forest");
    window.harness.run_steps(3);
    let command = egui::Modifiers::COMMAND;
    for name in ["Forest", "Desert"] {
        window.harness.get_by_label(name).click_modifiers(command);
        window.harness.run_steps(3);
    }
    window.wait_for("2 selected");
    window.click("Add to playlist");
    window.click(&format!("{}   New playlist…", icons::PLUS));
    window.wait_for("New playlist");
    window.harness.run_steps(3);
    let name = |window: &Window, text: &str| {
        let fields = window.harness.query_all_by_role(egui::accesskit::Role::TextInput);
        fields.last().unwrap().type_text(text);
    };
    name(&window, "Evening");
    window.harness.run_steps(2);
    window.harness.key_press(Key::Enter);
    window.harness.run_steps(3);
    let playlists = |window: &Window| window.harness.state().settings.desktop.playlists.clone();
    assert_eq!(playlists(&window).len(), 1);
    assert_eq!(
        (playlists(&window)[0].name.as_str(), playlists(&window)[0].items.len()),
        ("Evening", 2)
    );
    assert!(!window.has("2 selected"));

    // One more, with the other mouse button.
    window.harness.get_by_label("Ocean").click_secondary();
    window.harness.run_steps(3);
    let entry = format!("{}   Add to playlist", icons::LIST_PLUS);
    window.harness.get_by_label_contains(&entry).click();
    window.harness.run_steps(3);
    window.click(&format!("{}   Evening", icons::LIST_MUSIC));
    assert_eq!(playlists(&window)[0].items.len(), 3);

    window.click("Playlists");
    window.wait_for("3 wallpapers");
    window.click("Favorites");
    window.wait_for("Nothing in here yet");
    window.click("Evening");
    window.wait_for("Change every");
    window.wait_for("3 wallpapers");
    window.harness.get_all_by_label("Forest").last().unwrap().hover();
    window.harness.run_steps(3);
    window.click("Remove from this playlist");
    window.harness.run_steps(2);
    assert_eq!(playlists(&window)[0].items.len(), 2);

    // From the page of the playlist itself.
    window.click("Add wallpapers…");
    window.wait_for("Pick wallpapers for Evening");
    window.click("Forest");
    window.wait_for("1 for Evening");
    // It is still picking, wherever the wallpapers are.
    window.click("Videos");
    window.harness.run_steps(2);
    assert!(window.has("1 for Evening"));
    window.click("Add");
    window.wait_for("Change every");
    window.harness.run_steps(3);
    let names = |window: &Window| -> Vec<String> {
        let items = playlists(window)[0].items.clone();
        items.iter().map(|i| Path::new(i).file_stem().unwrap().to_str().unwrap().into()).collect()
    };
    let before = names(&window);
    assert_eq!((before.len(), before[2].as_str()), (3, "Forest"));

    // The last one becomes the first.
    window.click("In order");
    window.wait_for("Drag them to change the order.");
    let place = |window: &Window, name: &str| {
        window.harness.query_all_by_label(name).last().unwrap().rect().center()
    };
    let (from, to) = (place(&window, "Forest"), place(&window, &before[0]) - vec2(30.0, 0.0));
    window.harness.drag_at(from);
    window.harness.run_steps(2);
    window.harness.hover_at(from.lerp(to, 0.5));
    window.harness.run_steps(2);
    window.harness.hover_at(to);
    window.harness.run_steps(2);
    window.harness.drop_at(to);
    window.harness.run_steps(3);
    assert_eq!(names(&window), ["Forest", &before[0], &before[1]]);
    // Pressing the button is not the beginning of a drag.
    window.harness.hover_at(place(&window, "Forest"));
    window.harness.run_steps(3);
    window.click("Remove from this playlist");
    window.harness.run_steps(2);
    assert_eq!(names(&window), before[..2]);

    // Two with the same name could not be told apart.
    window.click("New playlist");
    window.harness.run_steps(3);
    name(&window, "evening");
    window.harness.run_steps(2);
    window.click("Create");
    window.harness.run_steps(3);
    assert_eq!(playlists(&window)[1].name, "evening 2");
    window.click("Delete this playlist");
    window.harness.run_steps(3);
    assert_eq!(playlists(&window).len(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn moving_to_the_trash() {
    let mut window = Window::open("trash", |settings, folder| {
        settings.wallpaper_sources.image_folders = vec![pictures(folder)];
    });
    window.wait_for("Forest");
    window.harness.run_steps(3);
    window.harness.get_by_label("Forest").click_secondary();
    window.harness.run_steps(3);
    let entry = format!("{}   Move to trash", icons::TRASH_2);
    window.harness.get_by_label_contains(&entry).click();
    window.wait_for("Moved to the trash.");
    window.harness.run_steps(2);
    assert!(!window.has("Forest") && window.has("Ocean"));
    let folder = root().join("trash/pictures");
    assert!(!folder.join("Forest.png").exists() && folder.join("Ocean.png").exists());
}

#[cfg(unix)]
#[test]
fn files_from_elsewhere() {
    let mut window = Window::open("dropped", |_, folder| {
        pictures(folder);
    });
    window.wait_for("No images yet");
    let folder = root().join("dropped/pictures");
    let input = window.harness.input_mut();
    input.hovered_files.push(egui::HoveredFile::default());
    window.harness.run_steps(2);
    let input = window.harness.input_mut();
    input.hovered_files.clear();
    let file = egui::DroppedFile { path: Some(folder.clone()), ..Default::default() };
    input.dropped_files.push(file);
    window.wait_for("The folder is part of your library now.");
    window.wait_for("Ocean");
    let sources = &window.harness.state().settings.wallpaper_sources;
    assert_eq!(sources.image_folders, [folder.to_str().unwrap()]);
}

#[cfg(unix)]
#[test]
fn downloads_join_the_library() {
    let mut window = Window::open("downloads", |settings, folder| {
        pictures(folder);
        settings.desktop.save_to.images = folder.join("saved").to_str().unwrap().into();
    });
    let saved = root().join("downloads/saved");
    let item = Arc::new(api::Item {
        id: "77".into(),
        name: "Misty forest".into(),
        kind: api::Kind::Image,
        thumbnail: "https://127.0.0.1:9/thumbnail".into(),
        larger: None,
        download: "https://127.0.0.1:9/full".into(),
        page: "https://www.pexels.com/photo/77/".into(),
        size: Some((64, 36)),
        author: None,
        tags: Vec::new(),
        facts: None,
    });
    let app = window.harness.state_mut();
    app.searches.insert(Provider::PexelsImages, Search::started(1));
    app.keys.insert("apiKeys.pexels", Ok(Some("key".into())));
    app.page = Page::Discover(Provider::PexelsImages);
    let page = api::Page { items: vec![item.as_ref().clone()], total: 1, next: None };
    app.handle(Event::Searched(Provider::PexelsImages, 1, Ok(page)));
    window.wait_for("Misty forest");
    assert!(window.harness.state().owned(&item).is_none());

    // As if it had just arrived.
    fs::create_dir_all(&saved).unwrap();
    let file = saved.join("Misty forest (pexels-77).png");
    fs::copy(root().join("downloads/pictures/Forest.png"), &file).unwrap();
    let app = window.harness.state_mut();
    app.download(&item, Then::Nothing);
    let download = app.downloads.remove("77").unwrap();
    app.downloaded(download, Ok(file.clone()));
    window.wait("the library", |harness| harness.state().owned(&item).is_some());
    window.wait("the message", |h| h.query_by_label_contains("and saved to").is_some());
    let app = window.harness.state_mut();
    assert_eq!(app.settings.wallpaper_sources.image_folders, [saved.to_str().unwrap()]);

    app.download(&item, Then::Nothing);
    assert!(app.downloads.is_empty());
    window.wait_for("It is in your library already.");
    window.harness.state_mut().page = Page::Library(Kind::Image);
    window.wait_for("Misty forest");

    // It can be downloaded again after somebody has deleted it.
    fs::remove_file(&file).unwrap();
    let app = window.harness.state_mut();
    app.download(&item, Then::Nothing);
    assert!(app.downloads.contains_key("77"));
}

#[cfg(unix)]
#[test]
fn steam_is_found_or_picked() {
    let mut window = Window::open("finding", |_, folder| {
        let steam = folder.join("Unusual/Steam/steamapps");
        fs::create_dir_all(steam.join("common/wallpaper_engine/assets")).unwrap();
        let project = steam.join("workshop/content/431960/42");
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join("project.json"),
            r#"{"title":"Rainy","type":"scene","preview":"p.gif"}"#,
        )
        .unwrap();
    });
    window.harness.state_mut().page = Page::Library(Kind::Project);
    window.wait_for("Steam was not found");
    assert!(window.has("Pick the Steam folder…") && window.has("Browse the Workshop"));

    let folder = root().join("finding");
    let app = window.harness.state_mut();
    app.handle(Event::Picked(Pick::SteamFolder, folder.clone()));
    window.wait("a problem", |h| h.query_by_label_contains("Steam is not in").is_some());
    // Somewhere inside of it is good enough.
    let app = window.harness.state_mut();
    app.handle(Event::Picked(Pick::SteamFolder, folder.join("Unusual/Steam/steamapps/workshop")));
    window.wait_for("Rainy");

    window.harness.state_mut().page = Page::Settings(Part::Folders);
    window.wait_for("Steam found");
    window.wait_for("1 subscribed wallpaper");
    window.wait_for("Wallpaper Engine is installed");
    assert!(!window.has("Wallpaper Engine assets"));
    window.click("Find it by itself");
    window.wait_for("Steam was not found");
    assert_eq!(window.harness.state().settings.desktop.steam_folder, "");
}

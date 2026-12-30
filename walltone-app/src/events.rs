//! Work in the background, and the results of it.

use crate::api::{self, Provider};
use crate::drops::Imported;
use crate::library::{Found, Kind};
use crate::options::Choice;
use crate::steam::login::{Account, Step};
use crate::steam_here::Steam;
use crate::theme::Theme;
use crate::ui::viewer::{Ask, Mixer, Rendered};
use serde_json::{Map, Value};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use walltone_protocol::Status;

pub enum Event {
    /// `None` while the wallpaper service is not running.
    Status(Option<Box<Status>>),
    Steam(Steam),
    Scanned(Kind, Found),
    /// Answers to anything but the latest search are out of date.
    Searched(Provider, u64, Result<api::Page, String>),
    Themed(String, Result<Theme, String>),
    /// What can be changed about the scene in a folder.
    Options(PathBuf, Vec<Choice>),
    /// A large version for the viewer.
    Rendered(Ask, Result<Rendered, String>),
    /// What transitions are shown with.
    Mixed(String, Result<Box<Mixer>, String>),
    /// What to remember for each output, and problems along the way.
    Shown(Result<(Map<String, Value>, Vec<String>), String>),
    ThemeWritten(Result<usize, Vec<String>>),
    /// A share from 0 to 1, if it is known.
    Progress(String, Option<f32>),
    Downloaded(String, Result<PathBuf, api::Problem>),
    Key(&'static str, Result<Option<String>, String>),
    LoginStep(api::Stop, Step),
    /// Also has the reason if it could not be saved.
    LoggedIn(api::Stop, Result<(Account, Option<String>), api::Problem>),
    KeySaved(&'static str, Result<(), String>),
    Picked(Pick, PathBuf),
    /// Whether files are being held above the window.
    #[cfg(target_os = "linux")]
    Dragging(bool),
    #[cfg(target_os = "linux")]
    Dropped(Vec<PathBuf>),
    Imported(Imported),
    /// What is in the trash now.
    Trashed(Result<Vec<PathBuf>, String>),
    Problem(String),
    /// Nothing to report, but something is not busy any more.
    Done,
}

/// What a file or folder is picked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    ImageFolder,
    VideoFolder,
    ProjectFolder,
    AssetsFolder,
    SteamFolder,
    /// For what comes from the internet.
    SaveImages,
    SaveVideos,
    TemplateSource(usize),
    TemplateDestination(usize),
    /// For the playlist with this index.
    PlaylistFolder(usize),
}

/// Starts work on other threads.
#[derive(Clone)]
pub struct Jobs {
    pub events: Sender<Event>,
    pub context: egui::Context,
}

impl Jobs {
    pub fn run(&self, work: impl FnOnce(&Self) -> Event + Send + 'static) {
        let jobs = self.clone();
        std::thread::spawn(move || {
            let event = work(&jobs);
            jobs.send(event);
        });
    }

    pub fn send(&self, event: Event) {
        // Nobody listens any more once the window is closed.
        if self.events.send(event).is_ok() {
            self.context.request_repaint();
        }
    }

    pub fn pick_folder(&self, pick: Pick) {
        self.run(move |_| {
            rfd::FileDialog::new()
                .pick_folder()
                .map_or(Event::Done, |path| Event::Picked(pick, path))
        });
    }

    pub fn pick_file(&self, pick: Pick, save: bool) {
        self.run(move |_| {
            let dialog = rfd::FileDialog::new();
            let path = if save { dialog.save_file() } else { dialog.pick_file() };
            path.map_or(Event::Done, |path| Event::Picked(pick, path))
        });
    }
}

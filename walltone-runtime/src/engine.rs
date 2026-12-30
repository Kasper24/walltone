//! Decides what is on screen and when it has to be redrawn.

use crate::gpu::{Canvas, Gpu, Image, Picture, Placement, Target};
use crate::layout::{self, Rect};
use crate::media::{self, Loaded, SizeLimit};
use crate::platform::{Event, Platform, Waker};
use crate::playlist::{Random, Rotation};
use crate::power;
use crate::state::Saved;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use walltone_protocol::{
    parse_color, Config, Output, OutputStatus, Playlist, PlaylistStatus, Preview, Request, Scaling,
    Scene, Source, Status, Transition, TransitionKind, PROTOCOL_VERSION,
};

pub type Reply = Sender<Result<Value, String>>;

const BATTERY_INTERVAL: Duration = Duration::from_secs(15);
/// How often to check whether a covered output can be seen again, on desktops
/// that do not say so.
const COVERED_INTERVAL: Duration = Duration::from_millis(500);
const RETRY_INTERVAL: Duration = Duration::from_millis(200);

pub struct Engine {
    platform: Box<dyn Platform>,
    gpu: Option<Gpu>,
    screens: Vec<Screen>,
    loading: Vec<Loading>,
    loaded: Receiver<(u64, Result<Loaded, String>)>,
    loaded_tx: Sender<(u64, Result<Loaded, String>)>,
    next_ticket: u64,
    waker: Waker,
    saved: Saved,
    state_file: PathBuf,
    rotation: Option<Rotation>,
    /// Outputs where the playlist has another program show something.
    elsewhere: Vec<String>,
    /// Screens that are drawn until something else covers them.
    behind: Vec<Behind>,
    random: Random,
    paused: bool,
    on_battery: bool,
    next_battery_check: Instant,
    /// Nothing is moving, so temporary buffers have been let go.
    settled: bool,
    pub finished: bool,
}

/// One connected output.
/// How long another program may need until it shows something.
const LOADING_ELSEWHERE: Duration = Duration::from_secs(4);

struct Behind {
    output: String,
    /// Nothing happens if it shows something newer by then.
    ticket: u64,
    until: Instant,
}

struct Screen {
    info: Output,
    surface: Option<Surface>,
    current: Option<Shown>,
    change: Option<Change>,
    /// Ticket of the newest request applied here.
    ticket: u64,
    /// A frame was presented and the desktop has not asked for another yet.
    waiting: bool,
    dirty: bool,
    retry_at: Option<Instant>,
    frames: u64,
}

struct Surface {
    // Declared first so it is dropped before anything it depends on.
    surface: wgpu::Surface<'static>,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
}

#[derive(Clone)]
struct Shown {
    scene: Rc<Scene>,
    scaling: Scaling,
    media: Rc<RefCell<Media>>,
    /// Which version of the media was last drawn.
    seen: u64,
}

/// A transition in progress.
struct Change {
    from: Before,
    kind: TransitionKind,
    style: Transition,
    seed: f32,
    /// Set when the first frame is drawn, so loading time is not cut from it.
    started: Option<Instant>,
}

enum Before {
    Nothing,
    Shown(Shown),
    /// Where an interrupted transition had got to.
    Snapshot(Canvas),
}

struct Media {
    kind: MediaKind,
    /// Goes up whenever the picture changes.
    version: u64,
    mute: Option<bool>,
}

enum MediaKind {
    Still(Picture),
    #[cfg(feature = "video")]
    Video(Box<crate::video::Player>),
    Shader {
        pipeline: wgpu::RenderPipeline,
        time: f32,
        speed: f32,
        last: Option<Instant>,
    },
}

struct Loading {
    ticket: u64,
    purpose: Purpose,
    result: Option<Loaded>,
    reply: Option<Reply>,
}

enum Purpose {
    Show { scene: Scene, targets: Vec<(String, Scaling)>, origin: Origin },
    Preview(Preview),
}

/// Why a scene is being shown.
#[derive(Clone, Copy, PartialEq)]
enum Origin {
    /// Someone asked for it, so it is remembered.
    Request,
    Playlist,
    /// It was remembered.
    Restored,
    /// It is already on screen, and only its picture has to be loaded again.
    Reloaded,
}

impl Engine {
    pub fn new(platform: Box<dyn Platform>, state_file: PathBuf) -> Self {
        let (loaded_tx, loaded) = channel();
        let now = Instant::now();
        let mut engine = Self {
            waker: platform.waker(),
            gpu: None,
            screens: platform.outputs().into_iter().map(Screen::new).collect(),
            platform,
            loading: Vec::new(),
            loaded,
            loaded_tx,
            next_ticket: 1,
            saved: Saved::load(&state_file),
            state_file,
            rotation: None,
            elsewhere: Vec::new(),
            behind: Vec::new(),
            random: Random::new(),
            paused: false,
            on_battery: power::on_battery(),
            next_battery_check: now + BATTERY_INTERVAL,
            settled: true,
            finished: false,
        };
        engine.restore(now);
        engine
    }

    fn restore(&mut self, now: Instant) {
        if let Some(playlist) = self.saved.playlist.clone() {
            match Rotation::new(playlist, self.saved.playlist_current.as_deref(), now) {
                Ok(rotation) => {
                    self.rotation = Some(rotation);
                    self.show_from_playlist(None);
                    return;
                }
                Err(error) => crate::log!("not resuming the playlist: {error}"),
            }
        }
        let ids: Vec<_> = self.screens.iter().map(|s| s.info.id.clone()).collect();
        self.show_remembered(&ids);
    }

    /// Puts the remembered wallpaper on outputs that have just appeared.
    fn show_remembered(&mut self, ids: &[String]) {
        let mut groups: Vec<(Scene, Vec<String>)> = Vec::new();
        for id in ids {
            let Some(scene) = self.saved.scene_for(id) else { continue };
            // Outputs with the same scene share one decoder, and stay in step.
            match groups.iter_mut().find(|(existing, _)| existing == scene) {
                Some((_, members)) => members.push(id.clone()),
                None => groups.push((scene.clone(), vec![id.clone()])),
            }
        }
        for (scene, members) in groups {
            self.start_loading(scene, &members, Origin::Restored, None);
        }
    }

    // ---- requests -------------------------------------------------------

    pub fn handle(&mut self, request: Request, reply: Reply) {
        let now = Instant::now();
        let result = match request {
            Request::Ping => Ok(json!({ "protocol": PROTOCOL_VERSION })),
            Request::Outputs => {
                let outputs: Vec<_> = self.screens.iter().map(|s| &s.info).collect();
                Ok(json!(outputs))
            }
            Request::Status => Ok(json!(self.status())),
            Request::Set(scene) => return self.set(scene, reply),
            Request::Clear { outputs, after_ms } => {
                self.clear(&outputs, now + Duration::from_millis(after_ms))
            }
            Request::Pause { paused } => {
                self.paused = paused.unwrap_or(!self.paused);
                Ok(json!({ "paused": self.paused }))
            }
            Request::Configure(patch) => {
                let config = &mut self.saved.config;
                if let Some(volume) = patch.volume {
                    config.volume = volume.clamp(0.0, 1.0);
                }
                config.mute = patch.mute.unwrap_or(config.mute);
                config.pause_on_battery = patch.pause_on_battery.unwrap_or(config.pause_on_battery);
                config.shader_fps = patch.shader_fps.unwrap_or(config.shader_fps).clamp(1, 240);
                self.save();
                self.apply_volume(now);
                Ok(json!(self.saved.config))
            }
            Request::Playlist(playlist) => self.start_playlist(playlist, now),
            Request::UpdatePlaylist(playlist) => self.update_playlist(playlist, now),
            Request::Next => self.step_playlist(true, now),
            Request::Previous => self.step_playlist(false, now),
            Request::StopPlaylist => {
                self.stop_playlist();
                Ok(Value::Null)
            }
            Request::Preview(preview) => return self.preview(preview, reply),
            Request::Shutdown => {
                self.finished = true;
                Ok(Value::Null)
            }
        };
        let _ = reply.send(result);
    }

    fn status(&self) -> Status {
        Status {
            version: env!("CARGO_PKG_VERSION").into(),
            protocol: PROTOCOL_VERSION,
            platform: self.platform.name().into(),
            gpu: self.gpu.as_ref().map_or_else(|| "nothing at the moment".into(), Gpu::name),
            paused: self.is_paused(),
            config: self.saved.config.clone(),
            outputs: self
                .screens
                .iter()
                .map(|screen| OutputStatus {
                    output: screen.info.clone(),
                    scene: screen
                        .current
                        .as_ref()
                        .filter(|_| !self.is_covered(screen))
                        .map(|shown| (*shown.scene).clone()),
                    transitioning: screen.change.is_some(),
                    frames: screen.frames,
                    decoder: screen
                        .current
                        .as_ref()
                        .and_then(|shown| shown.media.borrow().decoder())
                        .map(Into::into),
                })
                .collect(),
            playlist: self.rotation.as_ref().map(|rotation| PlaylistStatus {
                playlist: rotation.playlist.clone(),
                current: Some(rotation.current().to_string()),
                count: rotation.len(),
            }),
        }
    }

    fn set(&mut self, scene: Scene, reply: Reply) {
        match self.targets(&scene) {
            Ok(targets) => {
                let ids: Vec<_> = targets.into_iter().map(|(id, _)| id).collect();
                self.start_loading(scene, &ids, Origin::Request, Some(reply));
            }
            Err(error) => drop(reply.send(Err(error))),
        }
    }

    /// The outputs a scene asks for, with the scaling for each.
    fn targets(&self, scene: &Scene) -> Result<Vec<(String, Scaling)>, String> {
        if self.screens.is_empty() {
            return Err("No displays are connected.".into());
        }
        if scene.outputs.is_empty() {
            return Ok(self.screens.iter().map(|s| (s.info.id.clone(), scene.scaling)).collect());
        }
        scene
            .outputs
            .iter()
            .map(|target| {
                if self.screens.iter().any(|s| s.info.id == target.id) {
                    return Ok((target.id.clone(), target.scaling.unwrap_or(scene.scaling)));
                }
                let known: Vec<_> = self.screens.iter().map(|s| s.info.id.as_str()).collect();
                Err(format!("There is no output {}. Connected: {}.", target.id, known.join(", ")))
            })
            .collect()
    }

    fn start_loading(
        &mut self,
        scene: Scene,
        ids: &[String],
        origin: Origin,
        reply: Option<Reply>,
    ) {
        let targets: Vec<(String, Scaling)> = ids
            .iter()
            .map(|id| {
                let own = scene.outputs.iter().find(|t| t.id == *id).and_then(|t| t.scaling);
                (id.clone(), own.unwrap_or(scene.scaling))
            })
            .collect();
        for (id, _) in &targets {
            if let Err(error) = self.platform.open(id) {
                match reply {
                    Some(reply) => drop(reply.send(Err(error))),
                    None => crate::log!("{error}"),
                }
                self.close_unused();
                return;
            }
        }

        let group = self.group(&scene);
        let uses: Vec<_> = targets
            .iter()
            .filter_map(|(id, scaling)| Some((*scaling, self.screen(id)?.info.clone(), group)))
            .collect();
        let max = self.gpu.as_ref().map_or(8192, Gpu::max_size);
        let limit: SizeLimit = Box::new(move |size| {
            layout::largest_use(size, uses.iter().cloned())
                // Even at its original size, it has to fit into a texture.
                .or_else(|| (size.0.max(size.1) > max).then_some(size))
                .map(|(w, h)| fit_texture((w, h), max))
        });
        let source = scene.source.clone();
        let purpose = Purpose::Show { scene, targets, origin };
        self.spawn_load(purpose, reply, move || media::load(&source, &limit));
    }

    fn spawn_load(
        &mut self,
        purpose: Purpose,
        reply: Option<Reply>,
        load: impl FnOnce() -> Result<Loaded, String> + Send + 'static,
    ) {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.loading.push(Loading { ticket, purpose, result: None, reply });
        let (tx, waker) = (self.loaded_tx.clone(), self.waker.clone());
        std::thread::spawn(move || {
            // A decoder that panics on a malformed file must not leave the
            // caller waiting for an answer.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(load))
                .unwrap_or_else(|_| Err("The file could not be read.".into()));
            let _ = tx.send((ticket, result));
            waker();
        });
    }

    fn clear(&mut self, ids: &[String], until: Instant) -> Result<Value, String> {
        if let Some(unknown) = ids.iter().find(|id| self.screen(id).is_none()) {
            return Err(format!("There is no output {unknown}."));
        }
        self.stop_playlist();
        self.elsewhere.retain(|id| !ids.is_empty() && !ids.contains(id));
        for screen in &mut self.screens {
            if ids.is_empty() || ids.contains(&screen.info.id) {
                // Also outranks anything still loading.
                screen.ticket = self.next_ticket;
                let output = screen.info.id.clone();
                self.behind.push(Behind { output, ticket: screen.ticket, until });
            }
        }
        self.next_ticket += 1;
        self.saved.forget(ids);
        self.save();
        self.empty_covered(Instant::now());
        Ok(Value::Null)
    }

    fn preview(&mut self, preview: Preview, reply: Reply) {
        if !(1..=16384).contains(&preview.width) || !(1..=16384).contains(&preview.height) {
            let _ = reply.send(Err("The preview size has to be between 1 and 16384.".into()));
            return;
        }
        let output = preview_output(&preview);
        let scaling = preview.scaling;
        let limit: SizeLimit = Box::new(move |size| {
            layout::largest_use(size, [(scaling, output.clone(), None)])
                .map(|size| fit_texture(size, 8192))
        });
        let source = preview.source.clone();
        let load = move || media::load_still(&source, &limit);
        self.spawn_load(Purpose::Preview(preview), Some(reply), load);
    }

    // ---- playlists ------------------------------------------------------

    fn start_playlist(&mut self, playlist: Playlist, now: Instant) -> Result<Value, String> {
        let exists =
            |item: &str| item.starts_with("builtin:") || std::path::Path::new(item).exists();
        if let Some(gone) = playlist.items.iter().find(|item| !exists(item)) {
            return Err(format!("{gone} does not exist."));
        }
        let rotation = Rotation::new(playlist.clone(), None, now)?;
        self.targets(&rotation.scene())?;
        let count = rotation.len();
        self.rotation = Some(rotation);
        self.saved.playlist = Some(playlist);
        self.show_from_playlist(None);
        Ok(json!({ "count": count }))
    }

    fn update_playlist(&mut self, playlist: Playlist, now: Instant) -> Result<Value, String> {
        let rotation = self.rotation.as_mut().ok_or("No playlist is running.")?;
        rotation.update(playlist.clone(), now)?;
        let count = rotation.len();
        self.saved.playlist = Some(playlist);
        self.save();
        Ok(json!({ "count": count }))
    }

    fn step_playlist(&mut self, forwards: bool, now: Instant) -> Result<Value, String> {
        let rotation = self.rotation.as_mut().ok_or("No playlist is running.")?;
        rotation.step(forwards, now);
        let current = rotation.current().to_string();
        self.show_from_playlist(None);
        Ok(json!({ "current": current }))
    }

    /// `only` limits it to outputs that have just appeared.
    fn show_from_playlist(&mut self, only: Option<&[String]>) {
        let Some(rotation) = &self.rotation else { return };
        let scene = rotation.scene();
        self.saved.playlist_current = Some(rotation.current().to_string());
        self.save();
        // Some of its outputs may be unplugged at the moment.
        let ids: Vec<_> = self
            .screens
            .iter()
            .map(|s| s.info.id.clone())
            .filter(|id| scene.outputs.is_empty() || scene.outputs.iter().any(|t| t.id == *id))
            .filter(|id| only.is_none_or(|only| only.contains(id)))
            .collect();
        if ids.is_empty() {
            return;
        }
        let project = self.saved.playlist_current.clone().filter(|path| media::is_project(path));
        let Some(project) = project else {
            return self.start_loading(scene, &ids, Origin::Playlist, None);
        };
        let targets = ids.iter().map(|id| (id.clone(), scene.scaling)).collect();
        let purpose = Purpose::Show { scene, targets, origin: Origin::Playlist };
        self.spawn_load(purpose, None, move || media::show_project(Some(&project), &ids));
    }

    /// Whether a screen only still draws because nothing else does yet.
    fn is_covered(&self, screen: &Screen) -> bool {
        self.behind.iter().any(|b| b.output == screen.info.id && b.ticket == screen.ticket)
    }

    fn empty_covered(&mut self, now: Instant) {
        let (done, left) =
            std::mem::take(&mut self.behind).into_iter().partition(|behind| now >= behind.until);
        self.behind = left;
        let done: Vec<Behind> = done;
        if done.is_empty() {
            return;
        }
        for behind in done {
            let screen = self.screen_mut(&behind.output);
            if let Some(screen) = screen.filter(|screen| screen.ticket == behind.ticket) {
                screen.current = None;
                screen.change = None;
            }
        }
        self.close_unused();
    }

    /// The other program is drawing now, so there is nothing to do here.
    fn shown_elsewhere(&mut self, ticket: u64, targets: Vec<(String, Scaling)>) {
        if let Some(rotation) = &mut self.rotation {
            rotation.succeeded();
        }
        for (id, _) in targets {
            let Some(screen) = self.screen_mut(&id).filter(|s| s.ticket <= ticket) else {
                continue;
            };
            screen.ticket = ticket;
            let until = Instant::now() + LOADING_ELSEWHERE;
            self.behind.push(Behind { output: id.clone(), ticket, until });
            if !self.elsewhere.contains(&id) {
                self.elsewhere.push(id);
            }
        }
    }

    /// Ends what was in front of the pictures that are drawn here now.
    fn end_elsewhere(&mut self, targets: &[(String, Scaling)]) {
        let is_target = |id: &String| targets.iter().any(|(target, _)| target == id);
        let ended: Vec<_> = self.elsewhere.iter().filter(|id| is_target(id)).cloned().collect();
        if ended.is_empty() {
            return;
        }
        self.elsewhere.retain(|id| !is_target(id));
        std::thread::spawn(move || {
            // Until there is something behind it.
            std::thread::sleep(Duration::from_millis(300));
            if let Err(error) = media::show_project(None, &ended) {
                crate::log!("{error}");
            }
        });
    }

    /// Stops rotating, and keeps what is on screen.
    fn stop_playlist(&mut self) {
        if let Some(rotation) = self.rotation.take() {
            if media::is_project(rotation.current()) {
                // Whoever has it stopped knows how to bring it back.
                let ids: Vec<_> =
                    rotation.playlist.style.outputs.iter().map(|t| t.id.clone()).collect();
                self.saved.forget(&ids);
            } else {
                self.saved.remember(&rotation.scene());
            }
            self.saved.playlist = None;
            self.saved.playlist_current = None;
            self.save();
        }
    }

    // ---- desktop events -------------------------------------------------

    pub fn wait(&mut self, until: Option<Instant>) -> Result<(), String> {
        let timeout = until.map(|t| t.saturating_duration_since(Instant::now()));
        for event in self.platform.wait(timeout)? {
            match event {
                Event::OutputsChanged => self.outputs_changed(),
                Event::Ready(id) => self.surface_ready(&id),
                Event::Frame(id) => {
                    if let Some(screen) = self.screen_mut(&id) {
                        screen.waiting = false;
                    }
                }
                Event::Exposed(id) => {
                    if let Some(screen) = self.screen_mut(&id) {
                        screen.dirty = true;
                    }
                }
                Event::Lost(id) => {
                    if let Some(screen) = self.screen_mut(&id) {
                        screen.surface = None;
                        let wanted = screen.current.is_some();
                        self.platform.close(&id);
                        // Also happens as an output disappears, in which case
                        // there is nothing to reopen it on.
                        if wanted && self.platform.outputs().iter().any(|o| o.id == id) {
                            if let Err(error) = self.platform.open(&id) {
                                crate::log!("{error}");
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn outputs_changed(&mut self) {
        let outputs = self.platform.outputs();
        for screen in &mut self.screens {
            if !outputs.iter().any(|o| o.id == screen.info.id) {
                screen.surface = None;
                self.platform.close(&screen.info.id);
            }
        }
        self.screens.retain(|s| outputs.iter().any(|o| o.id == s.info.id));

        let mut added = Vec::new();
        let mut grown = Vec::new();
        for output in outputs {
            match self.screens.iter_mut().find(|s| s.info.id == output.id) {
                Some(screen) if screen.info != output => {
                    if output.pixel_width > screen.info.pixel_width
                        || output.pixel_height > screen.info.pixel_height
                    {
                        grown.push(output.id.clone());
                    }
                    screen.info = output;
                    screen.dirty = true;
                }
                Some(_) => {}
                None => {
                    added.push(output.id.clone());
                    self.screens.push(Screen::new(output));
                }
            }
        }
        self.screens.sort_by_key(|s| (s.info.x, s.info.y));

        if !added.is_empty() {
            crate::log!("connected: {}", added.join(", "));
            if self.rotation.is_some() {
                self.show_from_playlist(Some(&added));
            } else {
                self.show_remembered(&added);
            }
        }
        // Images are only kept as large as they were needed until now.
        for id in grown {
            let shown = self.screen(&id).and_then(|s| s.current.as_ref());
            let still = shown.filter(|s| matches!(s.media.borrow().kind, MediaKind::Still(_)));
            if let Some(scene) = still.map(|s| (*s.scene).clone()) {
                self.start_loading(scene, &[id], Origin::Reloaded, None);
            }
        }
    }

    fn surface_ready(&mut self, id: &str) {
        if let Err(error) = self.prepare_surface(id) {
            crate::log!("{id}: {error}");
            // Whoever asked for a wallpaper should hear about it.
            if self.gpu.is_none() {
                for loading in self.loading.drain(..) {
                    if let Some(reply) = loading.reply {
                        let _ = reply.send(Err(error.clone()));
                    }
                }
            }
        }
    }

    fn prepare_surface(&mut self, id: &str) -> Result<(), String> {
        let Some(info) = self.platform.surface(id) else { return Ok(()) };
        let Some(screen) = self.screens.iter_mut().find(|s| s.info.id == id) else {
            return Ok(());
        };
        let existing = screen.surface.take().map(|s| s.surface);
        let surface = match (&self.gpu, existing) {
            (Some(_), Some(surface)) => surface,
            (Some(gpu), None) => gpu.create_surface(&info.target)?,
            (None, _) => {
                let preferred = self.platform.preferred_gpu();
                let (gpu, surface) = Gpu::new(Some(&info.target), preferred.as_deref())?;
                crate::log!("drawing with {}", gpu.name());
                self.gpu = Some(gpu);
                surface.ok_or("The GPU cannot draw to this output.")?
            }
        };
        let gpu = self.gpu.as_ref().expect("created above");
        let format = gpu.configure(&surface, info.width, info.height)?;
        screen.surface = Some(Surface { surface, format, width: info.width, height: info.height });
        screen.waiting = false;
        screen.dirty = true;
        Ok(())
    }

    // ---- the main loop --------------------------------------------------

    /// Brings everything up to date. Returns when to do so again, if nothing
    /// else happens first.
    pub fn tick(&mut self) -> Option<Instant> {
        if self.gpu.as_ref().is_some_and(Gpu::is_lost) {
            self.recover();
        }
        let now = Instant::now();
        self.collect_loaded(now);
        self.empty_covered(now);

        if self.rotation.as_ref().is_some_and(|r| now >= r.next) {
            let _ = self.step_playlist(true, now);
        }
        let mut deadlines: Vec<Instant> = self.rotation.iter().map(|r| r.next).collect();
        deadlines.extend(self.behind.iter().map(|behind| behind.until));

        let media = self.media_in_use();
        let animated = media.iter().any(|(m, _)| m.borrow().is_animated());
        if animated && self.saved.config.pause_on_battery {
            if now >= self.next_battery_check {
                self.on_battery = power::on_battery();
                self.next_battery_check = now + BATTERY_INTERVAL;
            }
            deadlines.push(self.next_battery_check);
        }

        let paused = self.is_paused();
        if let Some(gpu) = &self.gpu {
            for (media, visible) in &media {
                media.borrow_mut().advance(gpu, now, paused, *visible, &self.saved.config);
            }
        }

        for index in 0..self.screens.len() {
            let covered = self.platform.is_covered(&self.screens[index].info.id);
            let screen = &mut self.screens[index];
            if screen.retry_at.is_some_and(|t| now >= t) {
                screen.retry_at = None;
            }
            if screen.surface.is_none() || !screen.needs_drawing() {
                continue;
            }
            // A new wallpaper is drawn even where it cannot be seen yet.
            if covered && !screen.dirty {
                deadlines.push(now + COVERED_INTERVAL);
                continue;
            }
            if screen.waiting || screen.retry_at.is_some() {
                deadlines.extend(screen.retry_at);
                continue;
            }
            if let Err(error) = self.draw(index, now) {
                crate::log!("{}: {error}", self.screens[index].info.id);
                self.screens[index].dirty = true;
                self.screens[index].retry_at = Some(now + RETRY_INTERVAL);
            }
            let screen = &self.screens[index];
            deadlines.extend(screen.retry_at);
            if screen.change.is_some() && !screen.waiting {
                // Presenting waits for the display here; this only stops us
                // spinning where it does not.
                deadlines.push(now + Duration::from_millis(3));
            }
        }

        // The same for media, now that drawing has used up some frames.
        for (media, _) in self.media_in_use().iter().filter(|(_, visible)| *visible) {
            deadlines.extend(media.borrow().next_change(now, paused, &self.saved.config));
        }
        let settled = !animated && self.screens.iter().all(|s| s.change.is_none());
        if settled && !self.settled {
            if let Some(gpu) = &self.gpu {
                gpu.drop_spare_canvases();
            }
            crate::memory::trim();
        }
        self.settled = settled;
        deadlines.into_iter().min()
    }

    fn is_paused(&self) -> bool {
        self.paused || (self.on_battery && self.saved.config.pause_on_battery)
    }

    /// Everything being shown, and whether any output could draw it right now.
    fn media_in_use(&self) -> Vec<(Rc<RefCell<Media>>, bool)> {
        let mut result: Vec<(Rc<RefCell<Media>>, bool)> = Vec::new();
        for screen in &self.screens {
            let visible = screen.surface.is_some()
                && !screen.waiting
                && !self.platform.is_covered(&screen.info.id);
            let before = match &screen.change {
                Some(Change { from: Before::Shown(shown), .. }) => Some(shown),
                _ => None,
            };
            for shown in screen.current.iter().chain(before) {
                match result.iter_mut().find(|(m, _)| Rc::ptr_eq(m, &shown.media)) {
                    Some((_, any)) => *any |= visible,
                    None => result.push((shown.media.clone(), visible)),
                }
            }
        }
        result
    }

    fn collect_loaded(&mut self, now: Instant) {
        while let Ok((ticket, result)) = self.loaded.try_recv() {
            let Some(index) = self.loading.iter().position(|l| l.ticket == ticket) else {
                continue;
            };
            match result {
                Ok(Loaded::Elsewhere) => {
                    let loading = self.loading.remove(index);
                    if let Purpose::Show { targets, .. } = loading.purpose {
                        self.shown_elsewhere(ticket, targets);
                    }
                }
                Ok(loaded) => self.loading[index].result = Some(loaded),
                Err(error) => {
                    let loading = self.loading.remove(index);
                    self.failed(loading, error, now);
                }
            }
        }
        // Previews are the one thing that needs no output to draw to.
        let ready = |l: &Loading| l.result.is_some() && matches!(l.purpose, Purpose::Preview(_));
        if self.gpu.is_none() && self.loading.iter().any(ready) {
            match Gpu::new(None, self.platform.preferred_gpu().as_deref()) {
                Ok((gpu, _)) => self.gpu = Some(gpu),
                Err(error) => {
                    while let Some(index) = self.loading.iter().position(ready) {
                        let loading = self.loading.remove(index);
                        self.failed(loading, error.clone(), now);
                    }
                }
            }
        }
        if self.gpu.is_none() {
            return;
        }
        while let Some(index) = self.loading.iter().position(|l| l.result.is_some()) {
            let mut loading = self.loading.remove(index);
            let loaded = loading.result.take().expect("just checked");
            let result = match &loading.purpose {
                Purpose::Show { scene, targets, origin } => {
                    self.show(loading.ticket, scene.clone(), targets, *origin, loaded, now)
                }
                Purpose::Preview(preview) => match self.render_preview(preview, loaded) {
                    // Encoding a PNG takes long enough to drop frames.
                    Ok(save) => {
                        let reply = loading.reply.take();
                        std::thread::spawn(move || {
                            let result = save();
                            if let Some(reply) = reply {
                                let _ = reply.send(result);
                            }
                        });
                        self.release_gpu_if_idle();
                        continue;
                    }
                    Err(error) => Err(error),
                },
            };
            match result {
                Ok(()) => {
                    if let Some(reply) = loading.reply {
                        let _ = reply.send(Ok(Value::Null));
                    }
                }
                Err(error) => self.failed(loading, error, now),
            }
        }
    }

    fn failed(&mut self, loading: Loading, error: String, now: Instant) {
        if let Some(reply) = loading.reply {
            let _ = reply.send(Err(error));
        } else {
            crate::log!("{error}");
        }
        if let Purpose::Show { origin: Origin::Playlist, .. } = loading.purpose {
            match self.rotation.as_mut().map(|rotation| rotation.failed(now)) {
                Some(true) => self.show_from_playlist(None),
                Some(false) => {
                    crate::log!("stopping the playlist: none of its files can be shown");
                    self.rotation = None;
                    self.saved.playlist = None;
                    self.saved.playlist_current = None;
                    self.save();
                }
                None => {}
            }
        }
        self.close_unused();
    }

    fn show(
        &mut self,
        ticket: u64,
        scene: Scene,
        targets: &[(String, Scaling)],
        origin: Origin,
        loaded: Loaded,
        now: Instant,
    ) -> Result<(), String> {
        // Something requested later may have finished loading first.
        let newer = |id: &str| self.screen(id).is_some_and(|screen| screen.ticket > ticket);
        let superseded: Vec<_> =
            targets.iter().map(|(id, _)| id.clone()).filter(|id| newer(id)).collect();
        if superseded.len() == targets.len() {
            self.close_unused();
            return Ok(());
        }

        let gpu = self.gpu.as_ref().ok_or("The GPU is not available.")?;
        let kind = match loaded {
            Loaded::Image(image) => {
                MediaKind::Still(gpu.picture_from_rgba(image.width(), image.height(), &image))
            }
            Loaded::Color(color) => MediaKind::Still(solid(gpu, color)),
            Loaded::Shader(code) => MediaKind::Shader {
                pipeline: gpu.compile_wallpaper(&code)?,
                time: 0.0,
                speed: scene.speed.clamp(0.0, 20.0),
                last: None,
            },
            #[cfg(feature = "video")]
            Loaded::Video(stream) => MediaKind::Video(Box::new(crate::video::Player::new(
                gpu,
                stream,
                scene.speed,
                self.waker.clone(),
            )?)),
            Loaded::Elsewhere => return Ok(()),
        };
        match origin {
            Origin::Request => {
                // The playlist would only replace it again.
                let affected = self.rotation.as_ref().is_some_and(|rotation| {
                    let theirs = &rotation.playlist.style.outputs;
                    theirs.is_empty()
                        || targets.iter().any(|(id, _)| theirs.iter().any(|t| t.id == *id))
                });
                if affected {
                    self.stop_playlist();
                }
                self.saved.remember(&scene);
                for id in &superseded {
                    let current = self.screen(id).and_then(|screen| screen.current.as_ref());
                    if let Some(scene) = current.map(|shown| (*shown.scene).clone()) {
                        self.saved.outputs.insert(id.clone(), scene);
                    }
                }
                self.save();
            }
            Origin::Playlist => {
                if let Some(rotation) = &mut self.rotation {
                    rotation.succeeded();
                }
            }
            Origin::Restored | Origin::Reloaded => {}
        }

        let media = Rc::new(RefCell::new(Media { kind, version: 1, mute: scene.mute }));
        let scene = Rc::new(scene);
        let seed = self.random.unit();
        let kind = match scene.transition.kind {
            // Everything but `cut` and `random` itself.
            TransitionKind::Random => {
                TransitionKind::ALL[1 + self.random.below(TransitionKind::ALL.len() - 2)]
            }
            kind => kind,
        };
        // Nobody would see it behind that.
        let covered = targets.iter().any(|(id, _)| self.elsewhere.contains(id));
        let animate = origin != Origin::Reloaded
            && !covered
            && kind != TransitionKind::Cut
            && scene.transition.duration_ms > 0;

        for (id, scaling) in targets {
            let Some(index) = self.screens.iter().position(|s| s.info.id == *id) else { continue };
            if superseded.contains(id) {
                continue;
            }
            let snapshot = if animate { self.snapshot(index, now) } else { None };
            let screen = &mut self.screens[index];
            screen.ticket = ticket;
            let previous = screen.current.replace(Shown {
                scene: scene.clone(),
                scaling: *scaling,
                media: media.clone(),
                seen: 0,
            });
            screen.change = animate.then(|| Change {
                from: match (snapshot, previous) {
                    (Some(canvas), _) => Before::Snapshot(canvas),
                    (None, Some(shown)) => Before::Shown(shown),
                    (None, None) => Before::Nothing,
                },
                kind,
                style: scene.transition.clone(),
                seed,
                started: None,
            });
            screen.dirty = true;
        }
        // Everybody else who asks for something takes care of that.
        if origin == Origin::Playlist {
            self.end_elsewhere(targets);
        } else {
            self.elsewhere.retain(|id| !targets.iter().any(|(target, _)| target == id));
        }
        self.apply_volume(now);
        self.close_unused();
        Ok(())
    }

    /// Freezes a transition that is about to be interrupted, so the next one
    /// starts from what is on screen instead of jumping.
    fn snapshot(&self, index: usize, now: Instant) -> Option<Canvas> {
        let screen = &self.screens[index];
        let surface = screen.surface.as_ref()?;
        screen.change.as_ref()?.started?;
        let gpu = self.gpu.as_ref()?;
        let canvas = gpu.canvas(surface.width, surface.height);
        let mut encoder = gpu.encoder();
        self.compose(gpu, screen, now, &mut encoder, canvas.target());
        gpu.submit(encoder);
        Some(canvas)
    }

    fn apply_volume(&mut self, now: Instant) {
        #[cfg(feature = "video")]
        {
            let config = &self.saved.config;
            for (media, _) in self.media_in_use() {
                let mut media = media.borrow_mut();
                // Only what is being switched to should be heard.
                let current = self
                    .screens
                    .iter()
                    .filter_map(|s| s.current.as_ref())
                    .any(|shown| std::ptr::eq(shown.media.as_ptr(), &*media));
                let mute = media.mute.unwrap_or(config.mute) || !current;
                if let MediaKind::Video(player) = &mut media.kind {
                    player.set_volume((!mute).then_some(config.volume), now);
                }
            }
        }
        #[cfg(not(feature = "video"))]
        let _ = now;
    }

    // ---- drawing --------------------------------------------------------

    fn draw(&mut self, index: usize, now: Instant) -> Result<(), String> {
        use wgpu::CurrentSurfaceTexture as Acquired;
        let gpu = self.gpu.as_ref().ok_or("The GPU is not available.")?;
        let screen = &mut self.screens[index];
        let id = screen.info.id.clone();

        if let Some(change) = &mut screen.change {
            let started = *change.started.get_or_insert(now);
            let duration = Duration::from_millis(change.style.duration_ms.min(60_000));
            if now.saturating_duration_since(started) >= duration {
                screen.change = None;
            }
        }

        let surface = screen.surface.as_ref().ok_or("There is nothing to draw to.")?;
        let frame = match surface.surface.get_current_texture() {
            Acquired::Success(frame) | Acquired::Suboptimal(frame) => frame,
            Acquired::Outdated => {
                gpu.configure(&surface.surface, surface.width, surface.height)?;
                match surface.surface.get_current_texture() {
                    Acquired::Success(frame) | Acquired::Suboptimal(frame) => frame,
                    _ => return Err("the surface could not be updated".into()),
                }
            }
            Acquired::Lost => {
                screen.surface = None;
                return self.prepare_surface(&id);
            }
            Acquired::Timeout | Acquired::Occluded => {
                screen.retry_at = Some(now + RETRY_INTERVAL);
                return Ok(());
            }
            Acquired::Validation => return Err("the surface was refused".into()),
        };
        let view = frame.texture.create_view(&Default::default());
        let target = Target {
            view: &view,
            format: surface.format,
            width: frame.texture.width(),
            height: frame.texture.height(),
        };
        let mut encoder = gpu.encoder();
        self.compose(gpu, &self.screens[index], now, &mut encoder, target);
        gpu.submit(encoder);

        let waiting = self.platform.before_present(&id);
        gpu.queue.present(frame);
        let screen = &mut self.screens[index];
        screen.waiting = waiting;
        screen.dirty = false;
        screen.frames += 1;
        screen.mark_seen();
        Ok(())
    }

    /// Draws what an output shows right now, including any transition.
    fn compose(
        &self,
        gpu: &Gpu,
        screen: &Screen,
        now: Instant,
        encoder: &mut wgpu::CommandEncoder,
        target: Target,
    ) {
        let Some(current) = &screen.current else { return };
        let Some(change) = &screen.change else {
            return self.draw_shown(gpu, current, &screen.info, encoder, target);
        };
        let elapsed =
            change.started.map_or(0.0, |s| now.saturating_duration_since(s).as_secs_f32());
        let linear = elapsed / (change.style.duration_ms.max(1) as f32 / 1000.0);
        let progress = change.style.easing.apply(linear);

        let after = gpu.canvas(target.width, target.height);
        self.draw_shown(gpu, current, &screen.info, encoder, after.target());
        let owned;
        let before = match &change.from {
            Before::Snapshot(canvas) => canvas,
            Before::Shown(shown) => {
                owned = gpu.canvas(target.width, target.height);
                self.draw_shown(gpu, shown, &screen.info, encoder, owned.target());
                &owned
            }
            Before::Nothing => {
                owned = gpu.canvas(target.width, target.height);
                let black = solid(gpu, [0.0; 3]);
                let placement = Placement::covering(owned.target());
                gpu.draw(encoder, Image::Picture(&black), &placement, owned.target());
                &owned
            }
        };
        gpu.draw_transition(
            encoder,
            before,
            &after,
            change.kind,
            &change.style,
            progress,
            change.seed,
            target,
        );
        gpu.recycle(after);
    }

    fn draw_shown(
        &self,
        gpu: &Gpu,
        shown: &Shown,
        output: &Output,
        encoder: &mut wgpu::CommandEncoder,
        target: Target,
    ) {
        let media = shown.media.borrow();
        let background = shown.scene.background.as_deref().and_then(parse_color);
        let placement = Placement {
            background: background.unwrap_or([0.0; 3]),
            effects: &shown.scene.effects,
            scale: target.width as f32 / output.width.max(1) as f32,
            seed: (media.version % 1024) as f32 / 1024.0,
            ..Placement::covering(target)
        };
        let picture = match &media.kind {
            MediaKind::Still(picture) => picture,
            #[cfg(feature = "video")]
            MediaKind::Video(player) => &player.picture,
            MediaKind::Shader { pipeline, time, .. } => {
                let canvas = gpu.canvas(target.width, target.height);
                gpu.draw_wallpaper(encoder, pipeline, *time, &canvas);
                gpu.draw(encoder, Image::Canvas(&canvas), &placement, target);
                gpu.recycle(canvas);
                return;
            }
        };
        let group = (shown.scaling == Scaling::Span).then(|| self.group(&shown.scene)).flatten();
        let placement = Placement {
            rect: layout::place(
                shown.scaling,
                picture.upright_size(),
                output,
                (target.width, target.height),
                group,
            ),
            tile: shown.scaling == Scaling::Tile,
            ..placement
        };
        gpu.draw(encoder, Image::Picture(picture), &placement, target);
    }

    /// Draws a preview and returns the work of writing it to disk.
    fn render_preview(
        &self,
        preview: &Preview,
        loaded: Loaded,
    ) -> Result<impl FnOnce() -> Result<Value, String> + Send + 'static, String> {
        let gpu = self.gpu.as_ref().ok_or("The GPU is not available.")?;
        let max = gpu.max_size();
        if preview.width > max || preview.height > max {
            return Err(format!("This GPU cannot draw pictures larger than {max} pixels."));
        }
        let kind = match loaded {
            Loaded::Image(image) => {
                MediaKind::Still(gpu.picture_from_rgba(image.width(), image.height(), &image))
            }
            Loaded::Color(color) => MediaKind::Still(solid(gpu, color)),
            Loaded::Shader(code) => MediaKind::Shader {
                pipeline: gpu.compile_wallpaper(&code)?,
                time: 10.0,
                speed: 1.0,
                last: None,
            },
            #[cfg(feature = "video")]
            Loaded::Video(_) => return Err("Previews are made from still pictures.".into()),
            Loaded::Elsewhere => return Err("Only another program can draw this.".into()),
        };
        let mut scene = Scene::new(Source::Color { color: String::new() });
        scene.effects.clone_from(&preview.effects);
        scene.background.clone_from(&preview.background);
        let shown = Shown {
            scene: Rc::new(scene),
            scaling: preview.scaling,
            media: Rc::new(RefCell::new(Media { kind, version: 1, mute: None })),
            seen: 0,
        };
        let canvas = gpu.canvas(preview.width, preview.height);
        let mut encoder = gpu.encoder();
        self.draw_shown(gpu, &shown, &preview_output(preview), &mut encoder, canvas.target());
        gpu.submit(encoder);
        let pixels = gpu.read(&canvas)?;
        gpu.recycle(canvas);

        let (width, height, path) = (preview.width, preview.height, PathBuf::from(&preview.path));
        Ok(move || {
            let describe = |error: &dyn std::fmt::Display| {
                format!("Could not write {}: {error}", path.display())
            };
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| describe(&e))?;
            }
            let image = image::RgbaImage::from_raw(width, height, pixels)
                .ok_or("The preview has a bad size.")?;
            image::DynamicImage::from(image)
                .into_rgb8()
                .save_with_format(&path, image::ImageFormat::Png)
                .map_err(|e| describe(&e))?;
            Ok(json!({ "path": path }))
        })
    }

    // ---- housekeeping ---------------------------------------------------

    /// The area that a scene spans, if it is stretched across outputs.
    fn group(&self, scene: &Scene) -> Option<Rect> {
        Rect::around(self.screens.iter().map(|s| &s.info).filter(|info| {
            scene.outputs.is_empty() || scene.outputs.iter().any(|t| t.id == info.id)
        }))
    }

    /// Closes windows that have nothing to show, so whatever else draws the
    /// desktop is visible there again.
    fn close_unused(&mut self) {
        let loading = |id: &str| {
            self.loading.iter().any(|l| match &l.purpose {
                Purpose::Show { targets, .. } => targets.iter().any(|(target, _)| target == id),
                Purpose::Preview(_) => false,
            })
        };
        for screen in &mut self.screens {
            if screen.current.is_none() && !loading(&screen.info.id) {
                screen.surface = None;
                self.platform.close(&screen.info.id);
            }
        }
        self.release_gpu_if_idle();
    }

    fn release_gpu_if_idle(&mut self) {
        if self.loading.is_empty() && self.screens.iter().all(|s| s.current.is_none()) {
            for screen in &mut self.screens {
                screen.surface = None;
            }
            self.gpu = None;
        }
    }

    /// Starts over after a driver reset, or some cases of waking from sleep.
    fn recover(&mut self) {
        crate::log!("restarting the renderer");
        let mut scenes: Vec<(Rc<Scene>, Vec<String>)> = Vec::new();
        for screen in &mut self.screens {
            screen.surface = None;
            screen.change = None;
            if let Some(shown) = screen.current.take() {
                match scenes.iter_mut().find(|(scene, _)| Rc::ptr_eq(scene, &shown.scene)) {
                    Some((_, ids)) => ids.push(screen.info.id.clone()),
                    None => scenes.push((shown.scene, vec![screen.info.id.clone()])),
                }
            }
            self.platform.close(&screen.info.id);
        }
        self.gpu = None;
        for (scene, ids) in scenes {
            self.start_loading((*scene).clone(), &ids, Origin::Reloaded, None);
        }
    }

    fn save(&self) {
        self.saved.save(&self.state_file);
    }

    fn screen(&self, id: &str) -> Option<&Screen> {
        self.screens.iter().find(|s| s.info.id == id)
    }

    fn screen_mut(&mut self, id: &str) -> Option<&mut Screen> {
        self.screens.iter_mut().find(|s| s.info.id == id)
    }

    pub fn shut_down(&mut self) {
        for screen in &mut self.screens {
            screen.surface = None;
            screen.change = None;
            screen.current = None;
        }
        self.gpu = None;
        self.platform.shut_down();
    }
}

impl Screen {
    fn new(info: Output) -> Self {
        Self {
            info,
            surface: None,
            current: None,
            change: None,
            ticket: 0,
            waiting: false,
            dirty: false,
            retry_at: None,
            frames: 0,
        }
    }

    fn needs_drawing(&self) -> bool {
        let Some(current) = &self.current else { return false };
        self.dirty || self.change.is_some() || current.seen != current.media.borrow().version
    }

    fn mark_seen(&mut self) {
        if let Some(shown) = &mut self.current {
            shown.seen = shown.media.borrow().version;
        }
    }
}

impl Media {
    fn is_animated(&self) -> bool {
        !matches!(self.kind, MediaKind::Still(_))
    }

    fn decoder(&self) -> Option<&'static str> {
        match &self.kind {
            #[cfg(feature = "video")]
            MediaKind::Video(player) => Some(player.decoder()),
            _ => None,
        }
    }

    fn advance(&mut self, gpu: &Gpu, now: Instant, paused: bool, visible: bool, config: &Config) {
        match &mut self.kind {
            MediaKind::Still(_) => {}
            #[cfg(feature = "video")]
            MediaKind::Video(player) => {
                player.set_paused(paused, now);
                // Sound carries on behind a fullscreen window; pictures need not.
                if (visible || player.is_audible()) && player.advance(gpu, now) {
                    self.version += 1;
                }
            }
            MediaKind::Shader { time, speed, last, .. } => {
                if paused || !visible {
                    // Do not count the time spent away.
                    if paused {
                        *last = None;
                    }
                    return;
                }
                let step = shader_step(config);
                let Some(previous) = *last else {
                    *last = Some(now);
                    return;
                };
                let elapsed = now.saturating_duration_since(previous);
                if elapsed + Duration::from_millis(1) >= step {
                    *time += elapsed.min(step * 3).as_secs_f32() * *speed;
                    *last = Some(now);
                    self.version += 1;
                }
            }
        }
    }

    fn next_change(&self, now: Instant, paused: bool, config: &Config) -> Option<Instant> {
        match &self.kind {
            MediaKind::Still(_) => None,
            #[cfg(feature = "video")]
            MediaKind::Video(player) => player.next_change(now),
            MediaKind::Shader { last, .. } => {
                (!paused).then(|| last.map_or(now, |last| last + shader_step(config)))
            }
        }
    }
}

fn shader_step(config: &Config) -> Duration {
    Duration::from_secs(1) / config.shader_fps.max(1)
}

impl Placement<'_> {
    fn covering(target: Target) -> Self {
        Self {
            rect: Rect { x: 0.0, y: 0.0, width: target.width as f32, height: target.height as f32 },
            tile: false,
            background: [0.0; 3],
            effects: &[],
            scale: 1.0,
            seed: 0.0,
        }
    }
}

fn solid(gpu: &Gpu, color: [f32; 3]) -> Picture {
    let [r, g, b] = color.map(|c| (c * 255.0).round() as u8);
    gpu.picture_from_rgba(1, 1, &[r, g, b, 255])
}

/// Shrinks a size to what a texture can hold, keeping its shape.
fn fit_texture((width, height): (u32, u32), max: u32) -> (u32, u32) {
    let scale = (f64::from(max) / f64::from(width.max(height).max(1))).min(1.0);
    let scaled = |v: u32| ((f64::from(v) * scale) as u32).clamp(1, max);
    (scaled(width), scaled(height))
}

fn preview_output(preview: &Preview) -> Output {
    Output {
        id: "preview".into(),
        description: String::new(),
        x: 0,
        y: 0,
        width: preview.width,
        height: preview.height,
        scale: 1.0,
        pixel_width: preview.width,
        pixel_height: preview.height,
    }
}

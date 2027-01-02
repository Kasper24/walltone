//! Scenes made with Wallpaper Engine.

use crate::gpu::{Canvas, Gpu};
use crate::layout::{self, Rect};
use std::cell::{Ref, RefCell};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use walltone_protocol::{Output, Properties, Scaling};
use walltone_scene::files::{Files, Folder, Layers, Package};
use walltone_scene::render::{Moment, Renderer};
use walltone_scene::scene::Settings;

/// After a break a scene goes on from where it was, instead of jumping ahead.
const LONGEST_STEP: Duration = Duration::from_millis(100);
/// When pictures are taken, so that what fades in is there, and how many frames before
/// that are drawn, because some effects build up over time.
const PREVIEW_TIME: f64 = 5.0;
const PREVIEW_FRAMES: u32 = 15;
const FRAME: f64 = 1.0 / 30.0;

/// What a scene is made of, before the GPU knows about it.
pub struct Project {
    name: String,
    own: Box<dyn Files + Send>,
    assets: Folder,
    settings: Settings,
}

/// Where a scene is going to be shown.
pub type Uses = Vec<(Scaling, Output, Option<Rect>)>;

/// A scene with everything it needs on the GPU.
pub struct Prepared {
    pub device: wgpu::Device,
    renderers: Vec<Renderer>,
    time: f64,
}

/// A scene that is being shown. Outputs of the same size share a picture.
pub struct Player {
    views: RefCell<Vec<View>>,
    /// The size it was made in.
    size: (u32, u32),
    largest: u32,
    moves: bool,
    time: f64,
    speed: f64,
    last: Option<Instant>,
}

struct View {
    renderer: Renderer,
    canvas: Canvas,
    /// When the picture is from.
    drawn: Option<f64>,
}

impl Project {
    pub fn open(
        path: &str,
        assets: Option<&Path>,
        properties: &Properties,
    ) -> Result<Self, String> {
        let folder = PathBuf::from(path);
        let failed = |error: walltone_scene::Error| format!("Could not open {path}: {error}");
        let assets = assets.filter(|path| path.is_dir()).ok_or(
            "Scenes need the files of Wallpaper Engine, which were not found. Install it in \
             Steam, or pick its folder in the settings.",
        )?;
        let packages = ["scene.pkg", "gifscene.pkg"].map(|name| folder.join(name));
        let own: Box<dyn Files + Send> = match packages.iter().find(|path| path.is_file()) {
            Some(package) => Box::new(Package::open(package).map_err(failed)?),
            None => Box::new(Folder(folder.clone())),
        };
        let project = Folder(folder).json("project.json").map_err(failed)?;
        let mut settings = Settings::from_project(&project);
        for (name, value) in properties {
            settings.change(name, value);
        }
        Ok(Self { name: path.into(), own, assets: Folder(assets.into()), settings })
    }

    /// Takes a second or so, and is not meant for the thread that draws.
    pub fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        uses: &Uses,
        for_preview: bool,
    ) -> Result<Prepared, String> {
        let largest = device.limits().max_texture_dimension_2d;
        let sizes = |size: walltone_scene::Vec2| {
            let size = whole(size);
            let mut sizes = Vec::new();
            for (scaling, output, group) in uses {
                let size = picture_size(*scaling, size, output, *group, largest);
                if !sizes.contains(&size) {
                    sizes.push(size);
                }
            }
            sizes.into_iter().map(|(width, height)| [width, height]).collect()
        };
        let files = Layers(vec![&*self.own, &self.assets]);
        let mut renderers = Renderer::new(device, queue, &files, &self.settings, sizes)
            .map_err(|error| format!("Could not draw {}: {error}", self.name))?;
        let problems: std::collections::BTreeSet<_> =
            renderers.iter().flat_map(|renderer| &renderer.problems).collect();
        for problem in problems {
            crate::log!("{}: {}", self.name, problem.replace('\n', " "));
        }
        let mut time = 0.0;
        if for_preview {
            time = PREVIEW_TIME;
            for frame in (0..PREVIEW_FRAMES).rev() {
                for renderer in &mut renderers {
                    draw(renderer, time - f64::from(frame) * FRAME, FRAME);
                }
            }
        }
        Ok(Prepared { device: device.clone(), renderers, time })
    }
}

impl Player {
    pub fn new(gpu: &Gpu, prepared: Prepared, speed: f32) -> Result<Self, String> {
        let first = prepared.renderers.first().ok_or("There is nothing to draw the scene for.")?;
        let drawn = (prepared.time > 0.0).then_some(prepared.time);
        Ok(Self {
            size: whole(first.scene_size()),
            largest: gpu.max_size(),
            moves: first.moves(),
            time: prepared.time,
            speed: f64::from(speed.clamp(0.0, 20.0)),
            last: None,
            views: RefCell::new(
                prepared
                    .renderers
                    .into_iter()
                    .map(|renderer| {
                        let canvas = gpu.canvas_of(renderer.picture().clone());
                        View { renderer, canvas, drawn }
                    })
                    .collect(),
            ),
        })
    }

    pub fn moves(&self) -> bool {
        self.moves
    }

    /// Lets time pass. Returns whether there is something new to see.
    pub fn advance(&mut self, now: Instant, paused: bool, visible: bool, step: Duration) -> bool {
        if !self.moves || paused || !visible {
            // Do not count the time spent away.
            if paused {
                self.last = None;
            }
            return false;
        }
        let Some(last) = self.last else {
            self.last = Some(now);
            return false;
        };
        let elapsed = now.saturating_duration_since(last);
        if elapsed + Duration::from_millis(1) < step {
            return false;
        }
        self.time += elapsed.min(LONGEST_STEP.max(step)).as_secs_f64() * self.speed;
        self.last = Some(now);
        true
    }

    pub fn next_change(&self, now: Instant, paused: bool, step: Duration) -> Option<Instant> {
        (self.moves && !paused).then(|| self.last.map_or(now, |last| last + step))
    }

    /// The picture for an output, as it should be now.
    pub fn picture(
        &self,
        scaling: Scaling,
        output: &Output,
        group: Option<Rect>,
    ) -> Ref<'_, Canvas> {
        let wanted = picture_size(scaling, self.size, output, group, self.largest);
        let index = {
            let mut views = self.views.borrow_mut();
            let exact = views.iter().position(|view| view.size() == wanted);
            // The output has just changed, and a better one is on its way.
            let index = exact.unwrap_or(0);
            let view = &mut views[index];
            if view.drawn != Some(self.time) {
                let passed = view.drawn.map_or(FRAME, |drawn| self.time - drawn);
                draw(&mut view.renderer, self.time, passed);
                view.drawn = Some(self.time);
            }
            index
        };
        Ref::map(self.views.borrow(), |views| &views[index].canvas)
    }
}

impl View {
    fn size(&self) -> (u32, u32) {
        (self.canvas.width, self.canvas.height)
    }
}

fn draw(renderer: &mut Renderer, time: f64, passed: f64) {
    let passed = passed.clamp(0.0, LONGEST_STEP.as_secs_f64()) as f32;
    renderer.draw(&Moment { time, passed, day: time_of_day(), ..Moment::default() });
}

/// How much of the day is over.
fn time_of_day() -> f32 {
    let now = jiff::ZonedDateTime::now();
    let seconds = i32::from(now.hour()) * 3600 + i32::from(now.minute()) * 60;
    (seconds + i32::from(now.second())) as f32 / 86400.0
}

fn whole(size: walltone_scene::Vec2) -> (u32, u32) {
    (size.x.round().max(1.0) as u32, size.y.round().max(1.0) as u32)
}

/// How large a scene has to be drawn to be sharp on an output. Where it covers the
/// output it is drawn for just that part, and otherwise as a whole.
fn picture_size(
    scaling: Scaling,
    size: (u32, u32),
    output: &Output,
    group: Option<Rect>,
    largest: u32,
) -> (u32, u32) {
    let pixels = (output.pixel_width, output.pixel_height);
    let size = match scaling {
        Scaling::Fill => pixels,
        Scaling::Center | Scaling::Tile => size,
        Scaling::Stretch | Scaling::Fit | Scaling::Span => {
            let scaling = if scaling == Scaling::Stretch { Scaling::Fill } else { scaling };
            let rect = layout::place(scaling, size, output, pixels, group);
            (rect.width.round() as u32, rect.height.round() as u32)
        }
    };
    layout::fit_texture(size, largest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenes_are_drawn_as_large_as_they_are_shown() {
        let output = Output {
            id: "A".into(),
            description: String::new(),
            x: 0,
            y: 0,
            width: 2000,
            height: 500,
            scale: 2.0,
            pixel_width: 4000,
            pixel_height: 1000,
        };
        let group = Some(Rect { x: 0.0, y: 0.0, width: 4000.0, height: 1000.0 });
        for (scaling, expected) in [
            (Scaling::Fill, (4000, 1000)),
            (Scaling::Fit, (2000, 1000)),
            (Scaling::Stretch, (4000, 2000)),
            (Scaling::Center, (800, 400)),
            (Scaling::Tile, (800, 400)),
            (Scaling::Span, (8000, 4000)),
        ] {
            let size = picture_size(scaling, (800, 400), &output, group, 16384);
            assert_eq!(size, expected, "{}", scaling.name());
        }
        let size = picture_size(Scaling::Span, (800, 400), &output, group, 4096);
        assert_eq!(size, (4096, 2048));
    }

    #[test]
    fn scenes_say_what_they_need() {
        let error = Project::open("/nothing", None, &Properties::new()).err().unwrap();
        assert!(error.contains("Wallpaper Engine"), "{error}");
        let here = std::env::temp_dir();
        let error = Project::open("/nothing", Some(&here), &Properties::new()).err().unwrap();
        assert!(error.contains("/nothing"), "{error}");
    }
}

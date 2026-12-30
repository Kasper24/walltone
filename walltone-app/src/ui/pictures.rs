//! Thumbnails on the graphics card.

use super::movie::{self, Movie};
use crate::api::Http;
use crate::library::Wallpaper;
use crate::theme::color::Color;
use crate::thumbnails;
use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use fast_image_resize as fir;
use image::RgbaImage;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

/// Bytes of textures to keep, not counting what is on screen.
const BUDGET: usize = 80 << 20;
const WORKERS: usize = 4;
const LARGEST_DOWNLOAD: u64 = 16 << 20;

/// Ask for this width to get something tiny and blurred.
pub const GLOW: u32 = 0;
/// Ask for this width to get something that moves.
const MOVING: u32 = u32::MAX;
/// The widths that thumbnails come in, best first.
pub const WIDTHS: [u32; 3] = [640, 480, 320];

/// Where a picture comes from.
#[derive(Debug, Clone)]
pub enum Origin {
    Local(Arc<Wallpaper>),
    Remote(Arc<str>),
}

impl Origin {
    pub fn key(&self) -> String {
        match self {
            Self::Local(wallpaper) => wallpaper.preview.to_string_lossy().into_owned(),
            Self::Remote(url) => url.to_string(),
        }
    }

    /// The thumbnail in full. Takes a while.
    pub fn load(&self, http: &Http, folder: &Path) -> Result<RgbaImage, String> {
        match self {
            Self::Local(wallpaper) => {
                let path = thumbnails::get(wallpaper, folder)?;
                let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                decode(&bytes).inspect_err(|_| {
                    // Damaged, so make a new one next time.
                    let _ = std::fs::remove_file(&path);
                })
            }
            Self::Remote(url) => decode(&thumbnails::online(url, folder, http, LARGEST_DOWNLOAD)?),
        }
    }

    /// The file of a preview that moves, and nothing for any other.
    fn load_movie(&self, http: &Http, folder: &Path) -> Result<Vec<u8>, String> {
        let file = match self {
            Self::Local(wallpaper) => std::fs::read(&wallpaper.preview).map_err(|e| e.to_string()),
            Self::Remote(url) => thumbnails::online(url, folder, http, LARGEST_DOWNLOAD),
        }?;
        Ok(if movie::is_movie(&file) { file } else { Vec::new() })
    }
}

pub fn decode(bytes: &[u8]) -> Result<RgbaImage, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    reader.decode().map(image::DynamicImage::into_rgba8).map_err(|e| e.to_string())
}

/// At most `width` pixels wide.
pub fn shrink(picture: RgbaImage, width: u32) -> RgbaImage {
    if picture.width() <= width {
        return picture;
    }
    let height = u64::from(picture.height()) * u64::from(width) / u64::from(picture.width());
    let mut smaller = RgbaImage::new(width, (height as u32).max(1));
    let algorithm = fir::ResizeAlg::Convolution(fir::FilterType::Bilinear);
    let options = fir::ResizeOptions::new().resize_alg(algorithm);
    match fir::Resizer::new().resize(&picture, &mut smaller, &options) {
        Ok(()) => smaller,
        Err(_) => picture,
    }
}

pub fn to_egui(picture: &RgbaImage) -> ColorImage {
    let size = [picture.width() as usize, picture.height() as usize];
    ColorImage::from_rgba_unmultiplied(size, picture.as_raw())
}

/// Nothing but the colours of a picture, to light up the background with. The upper
/// half is for a dark background, and the lower one for a light one.
fn glow(picture: &RgbaImage) -> RgbaImage {
    let small = image::imageops::thumbnail(picture, 64, 40);
    for_both_themes(&image::imageops::blur(&small, 7.0))
}

/// The glow as long as there is no wallpaper to take one from.
pub fn aurora() -> ColorImage {
    let lights = [
        ([96.0, 84.0, 230.0], (6.0, 0.0), 26.0),
        ([20.0, 150.0, 150.0], (34.0, -4.0), 22.0),
        ([190.0, 60.0, 130.0], (62.0, 8.0), 24.0),
    ];
    let small = RgbaImage::from_fn(64, 40, |x, y| {
        let mut color = [16.0_f32, 17.0, 24.0];
        for (light, (at_x, at_y), size) in lights {
            let distance = (x as f32 - at_x).hypot((y as f32 - at_y) * 1.6) / size;
            let strength = (-distance * distance).exp();
            for (channel, light) in color.iter_mut().zip(light) {
                *channel += light * strength;
            }
        }
        let [r, g, b] = color.map(|channel| channel.min(255.0) as u8);
        image::Rgba([r, g, b, 255])
    });
    to_egui(&for_both_themes(&small))
}

fn for_both_themes(small: &RgbaImage) -> RgbaImage {
    let height = small.height();
    RgbaImage::from_fn(small.width(), height * 2, |x, y| {
        let [r, g, b, _] = small.get_pixel(x, y % height).0.map(f32::from);
        let light = 0.21 * r + 0.72 * g + 0.07 * b;
        // Otherwise bright pictures turn everything grey, and dark ones make a light
        // background look dirty. Text would be hard to read as well.
        let (vivid, dim, lift) = if y < height {
            (1.4, (120.0 / light.max(1.0)).min(1.0), 1.0)
        } else {
            (2.4, 1.0, (45.0 / (255.0 - light).max(1.0)).min(1.0))
        };
        let channel = |channel: f32| {
            let channel = (light + (channel - light) * vivid) * dim;
            (255.0 - (255.0 - channel) * lift).clamp(0.0, 255.0) as u8
        };
        image::Rgba([channel(r), channel(g), channel(b), 255])
    })
}

/// The colour that stands out the most, if there is any.
fn accent(picture: &RgbaImage) -> Option<Color32> {
    const HUES: usize = 18;
    let small = image::imageops::thumbnail(picture, 64, 40);
    let mut hues = [([0.0; 3], 0.0); HUES];
    for pixel in small.pixels() {
        let [r, g, b, _] = pixel.0;
        let [hue, saturation, lightness] = Color::new(r, g, b).hsl();
        if !hue.is_finite() {
            continue;
        }
        // Neither nearly black nor nearly white says much about a hue.
        let weight = saturation * saturation * (1.0 - (2.0 * lightness - 1.0).abs());
        let (sum, total) = &mut hues[(hue / 360.0 * HUES as f64) as usize % HUES];
        for (sum, channel) in sum.iter_mut().zip([r, g, b]) {
            *sum += f64::from(channel) * weight;
        }
        *total += weight;
    }
    let (sum, total) = hues.into_iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    let share = total / f64::from(small.width() * small.height());
    let channel = |sum: f64| (sum / total).round() as u8;
    (share > 0.004).then(|| Color32::from_rgb(channel(sum[0]), channel(sum[1]), channel(sum[2])))
}

enum Loaded {
    Picture(ColorImage, Option<Color32>),
    /// The file, or nothing if it stands still.
    Movie(Vec<u8>),
}

type Key = (String, u32);

#[derive(Default)]
struct Queue {
    waiting: VecDeque<(Key, Origin)>,
    busy: HashSet<Key>,
    closed: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    changed: Condvar,
    folder: PathBuf,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

enum State {
    Ready {
        texture: TextureHandle,
        accent: Option<Color32>,
        since: f64,
        used: u64,
    },
    /// Empty if it turned out to stand still.
    Movie {
        movie: Option<Box<Movie>>,
        used: u64,
    },
    Failed(String),
}

pub enum Picture<'a> {
    Loading,
    /// The number says for how many seconds.
    Ready(&'a TextureHandle, f32),
    Failed(&'a str),
}

pub struct Pictures {
    shared: Arc<Shared>,
    results: Receiver<(Key, Result<Loaded, String>)>,
    states: HashMap<Key, State>,
    wanted: VecDeque<(Key, Origin)>,
    frame: u64,
    time: f64,
}

impl Pictures {
    pub fn new(context: &Context, http: &Http, folder: PathBuf) -> Self {
        let shared = Arc::new(Shared { queue: Mutex::default(), changed: Condvar::new(), folder });
        let (sender, results) = channel();
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 2);
        for _ in 0..threads.clamp(1, WORKERS) {
            let (shared, http) = (Arc::clone(&shared), http.clone());
            let (sender, context) = (sender.clone(), context.clone());
            std::thread::spawn(move || work(&shared, &http, &sender, &context));
        }
        let previews = shared.folder.clone();
        std::thread::spawn(move || thumbnails::tidy_up(&previews));
        let (states, wanted) = (HashMap::new(), VecDeque::new());
        Self { shared, results, states, wanted, frame: 0, time: 0.0 }
    }

    /// Call before anything asks for pictures.
    pub fn begin(&mut self, context: &Context) {
        self.frame += 1;
        self.time = context.input(|input| input.time);
        while let Ok((key, result)) = self.results.try_recv() {
            let state = match result {
                Ok(Loaded::Movie(file)) => {
                    State::Movie { movie: Movie::new(file).map(Box::new), used: self.frame }
                }
                Ok(Loaded::Picture(picture, accent)) => {
                    let options = TextureOptions::LINEAR;
                    let texture = context.load_texture(&key.0, picture, options);
                    State::Ready { texture, accent, since: self.time, used: self.frame }
                }
                Err(error) => State::Failed(error),
            };
            self.states.insert(key, state);
        }
    }

    pub fn get(&mut self, origin: &Origin, width: u32) -> Picture<'_> {
        let key = (origin.key(), width);
        if !self.states.contains_key(&key) {
            self.wanted.push_back((key, origin.clone()));
            return Picture::Loading;
        }
        match self.states.get_mut(&key) {
            Some(State::Ready { texture, used, since, .. }) => {
                *used = self.frame;
                Picture::Ready(texture, (self.time - *since) as f32)
            }
            Some(State::Failed(error)) => Picture::Failed(error),
            _ => Picture::Loading,
        }
    }

    /// What a preview that moves looks like now. Meant for one at a time.
    pub fn moving(&mut self, context: &Context, origin: &Origin) -> Option<&TextureHandle> {
        let key = (origin.key(), MOVING);
        if !self.states.contains_key(&key) {
            self.wanted.push_back((key, origin.clone()));
            return None;
        }
        let Some(State::Movie { movie, used }) = self.states.get_mut(&key) else { return None };
        *used = self.frame;
        movie.as_mut()?.show(context, self.time)
    }

    /// The best version there is at the moment, while asking for a better one.
    pub fn best(&mut self, origin: &Origin) -> Picture<'_> {
        let ready = |width: &u32| {
            matches!(self.states.get(&(origin.key(), *width)), Some(State::Ready { .. }))
        };
        let width = WIDTHS.into_iter().find(ready).unwrap_or(WIDTHS[0]);
        if width != WIDTHS[0] {
            self.get(origin, WIDTHS[0]);
        }
        self.get(origin, width)
    }

    /// The most prominent colour, once the glow of the picture is there.
    pub fn accent(&self, origin: &Origin) -> Option<Option<Color32>> {
        match self.states.get(&(origin.key(), GLOW)) {
            Some(State::Ready { accent, .. }) => Some(*accent),
            _ => None,
        }
    }

    /// Call after everything has asked for pictures. Only what was wanted in
    /// this frame gets loaded, so scrolling past something costs nothing.
    pub fn end(&mut self) {
        let mut queue = self.shared.queue();
        queue.waiting = std::mem::take(&mut self.wanted);
        let Queue { waiting, busy, .. } = &mut *queue;
        waiting.retain(|(key, _)| !busy.contains(key));
        if !waiting.is_empty() {
            self.shared.changed.notify_all();
        }
        drop(queue);
        self.evict();
    }

    fn evict(&mut self) {
        let frame = self.frame;
        // Those that are not shown any more are quickly made again.
        self.states.retain(|_, state| match state {
            State::Movie { movie, used } => movie.is_none() || *used == frame,
            _ => true,
        });
        let mut unused: Vec<(u64, usize, Key)> = Vec::new();
        for (key, state) in &self.states {
            if let State::Ready { texture, used, .. } = state {
                if *used < frame {
                    unused.push((*used, texture.byte_size(), key.clone()));
                }
            }
        }
        let mut total: usize = unused.iter().map(|(_, size, _)| size).sum();
        if total <= BUDGET {
            return;
        }
        unused.sort_unstable();
        for (_, size, key) in unused {
            if total <= BUDGET {
                return;
            }
            self.states.remove(&key);
            total -= size;
        }
    }

    /// Tries again to load what did not work.
    pub fn retry(&mut self) {
        self.states.retain(|_, state| !matches!(state, State::Failed(_)));
    }

    #[cfg(all(test, unix))]
    pub fn is_idle(&self) -> bool {
        let queue = self.shared.queue();
        queue.waiting.is_empty() && queue.busy.is_empty()
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        self.shared.queue().closed = true;
        self.shared.changed.notify_all();
    }
}

fn work(
    shared: &Shared,
    http: &Http,
    results: &Sender<(Key, Result<Loaded, String>)>,
    context: &Context,
) {
    loop {
        let mut queue = shared.queue();
        let (key, origin) = loop {
            if queue.closed {
                return;
            }
            if let Some(next) = queue.waiting.pop_front() {
                break next;
            }
            queue = shared.changed.wait(queue).unwrap_or_else(PoisonError::into_inner);
        };
        queue.busy.insert(key.clone());
        drop(queue);

        let result = if key.1 == MOVING {
            origin.load_movie(http, &shared.folder).map(Loaded::Movie)
        } else {
            origin.load(http, &shared.folder).map(|picture| {
                if key.1 == GLOW {
                    return Loaded::Picture(to_egui(&glow(&picture)), accent(&picture));
                }
                Loaded::Picture(to_egui(&shrink(picture, key.1)), None)
            })
        };
        // In this order, or the picture might be requested once more.
        let sent = results.send((key.clone(), result));
        shared.queue().busy.remove(&key);
        if sent.is_err() {
            return;
        }
        context.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn accents_come_from_what_stands_out() {
        // Mostly dull, with some orange in it.
        let picture = RgbaImage::from_fn(200, 100, |x, _| {
            if x < 40 {
                Rgba([240, 120, 20, 255])
            } else {
                Rgba([60, 62, 66, 255])
            }
        });
        let accent = accent(&picture).unwrap();
        assert!(accent.r() > 200 && accent.b() < 60, "{accent:?}");
    }

    #[test]
    fn grey_pictures_have_no_accent() {
        for value in [0, 128, 255] {
            let picture = RgbaImage::from_pixel(50, 50, Rgba([value, value, value, 255]));
            assert_eq!(accent(&picture), None);
        }
    }
}

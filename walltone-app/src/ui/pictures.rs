//! Thumbnails on the graphics card.

use super::movie::{self, Movie};
use crate::api::{Http, Item};
use crate::library::Wallpaper;
use crate::theme::color::Color;
use crate::thumbnails;
use egui::{Color32, ColorImage, Context, TextureHandle, TextureId, TextureOptions, Vec2};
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

/// How many workers may be busy with sharper versions, so that others get their turn.
const SHARPENERS: usize = 2;
/// How long it takes for a picture to appear.
pub const FADE: f32 = 0.25;

/// The widths that pictures come in. Those that are too large flicker when they are
/// drawn, and need a lot of memory.
const WIDTHS: [u32; 8] = [320, 400, 480, 560, 640, 800, 960, thumbnails::LARGE];
/// How wide ordinary thumbnails are.
const ORDINARY: u32 = 640;

/// A version of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Size {
    /// Tiny and blurred.
    Glow,
    /// Something that moves.
    Moving,
    /// Made from what is quickly there.
    Quick(u32),
    /// Made from something larger, which can take a while.
    Sharp(u32),
}

/// Where a picture comes from.
#[derive(Debug, Clone)]
pub enum Origin {
    Local(Arc<Wallpaper>),
    Remote(Arc<Item>),
}

impl Origin {
    pub fn key(&self) -> String {
        match self {
            Self::Local(wallpaper) => wallpaper.preview.to_string_lossy().into_owned(),
            Self::Remote(item) => item.thumbnail.clone(),
        }
    }

    /// Whether to look for something better than the quick version. It is `width` wide,
    /// was `asked` to be so much, and would have to be as wide as `needed`.
    fn can_be_sharper(&self, width: u32, asked: u32, needed: f32) -> bool {
        let width_now = width as f32;
        if width_now >= needed * 0.9 {
            return false;
        }
        match self {
            // If it is smaller than it should be, then that is all there is.
            Self::Local(wallpaper) => width >= asked || thumbnails::video_of(wallpaper).is_some(),
            Self::Remote(item) => {
                item.larger.as_ref().is_some_and(|larger| !larger.heavy || needed > width_now * 1.5)
            }
        }
    }

    /// The thumbnail in full. Takes a while.
    pub fn load(&self, http: &Http, folder: &Path) -> Result<RgbaImage, String> {
        match self {
            Self::Local(wallpaper) => read(&thumbnails::get(wallpaper, folder)?),
            Self::Remote(item) => {
                decode(&thumbnails::online(&item.thumbnail, folder, http, LARGEST_DOWNLOAD)?)
            }
        }
    }

    /// The best there is, if it has to be this wide.
    fn load_sharp(&self, width: u32, http: &Http, folder: &Path) -> Result<RgbaImage, String> {
        match self {
            Self::Local(wallpaper) => {
                let video = thumbnails::video_of(wallpaper);
                if width <= ORDINARY && video.is_none() {
                    return self.load(http, folder);
                }
                let picture = read(&thumbnails::larger(wallpaper, folder)?)?;
                // Videos may begin in the dark, but nobody makes a preview like that.
                if video.is_some() && is_black(&picture) {
                    return Err("There is nothing to see yet.".into());
                }
                Ok(picture)
            }
            Self::Remote(item) => {
                let larger = item.larger.as_ref().ok_or("There is no larger version.")?;
                decode(&thumbnails::online_larger(larger, folder, http)?)
            }
        }
    }

    /// The file of a preview that moves, and nothing for any other.
    fn load_movie(&self, http: &Http, folder: &Path) -> Result<Vec<u8>, String> {
        let file = match self {
            Self::Local(wallpaper) => std::fs::read(&wallpaper.preview).map_err(|e| e.to_string()),
            Self::Remote(item) => {
                thumbnails::online(&item.thumbnail, folder, http, LARGEST_DOWNLOAD)
            }
        }?;
        Ok(if movie::is_movie(&file) { file } else { Vec::new() })
    }
}

fn read(path: &Path) -> Result<RgbaImage, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    decode(&bytes).inspect_err(|_| {
        // Damaged, so make a new one next time.
        let _ = std::fs::remove_file(path);
    })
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
    resize(picture, width, fir::FilterType::Bilinear)
}

/// For the screen. Small pictures get larger too, because that looks better than what
/// the graphics card makes of them.
fn fit(picture: RgbaImage, width: u32) -> RgbaImage {
    let (now, height) = picture.dimensions();
    let is_near = now <= width && now * 5 > width * 4;
    // Something narrow would get far too high.
    let is_narrow = now < width && height > now * 4;
    if is_near || is_narrow {
        return picture;
    }
    resize(picture, width, fir::FilterType::Lanczos3)
}

fn resize(picture: RgbaImage, width: u32, filter: fir::FilterType) -> RgbaImage {
    let height = u64::from(picture.height()) * u64::from(width) / u64::from(picture.width().max(1));
    let mut resized = RgbaImage::new(width, (height as u32).max(1));
    let options = fir::ResizeOptions::new().resize_alg(fir::ResizeAlg::Convolution(filter));
    match fir::Resizer::new().resize(&picture, &mut resized, &options) {
        Ok(()) => resized,
        Err(_) => picture,
    }
}

/// Whether there is hardly anything to see.
fn is_black(picture: &RgbaImage) -> bool {
    let small = image::imageops::thumbnail(picture, 32, 20);
    let sum: u32 = small.pixels().flat_map(|pixel| &pixel.0[..3]).map(|c| u32::from(*c)).sum();
    sum / (32 * 20 * 3) < 10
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
    /// It may have been made wider than what it comes from, which was this wide.
    Picture { picture: ColorImage, width: u32, accent: Option<Color32> },
    /// The file, or nothing if it stands still.
    Movie(Vec<u8>),
}

type Key = (String, Size);

#[derive(Default)]
struct Queue {
    waiting: VecDeque<(Key, Origin)>,
    /// These have to wait until all the others are there.
    sharper: VecDeque<(Key, Origin)>,
    busy: HashSet<Key>,
    closed: bool,
}

impl Queue {
    fn next(&mut self) -> Option<(Key, Origin)> {
        if let Some(next) = self.waiting.pop_front() {
            return Some(next);
        }
        let sharp = || self.busy.iter().filter(|(_, size)| matches!(size, Size::Sharp(_)));
        if sharp().count() >= SHARPENERS {
            return None;
        }
        // Two sizes of the same picture are made from the same file.
        let is_free = |((name, _), _): &(Key, Origin)| sharp().all(|(busy, _)| busy != name);
        let next = self.sharper.iter().position(is_free)?;
        self.sharper.remove(next)
    }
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
        width: u32,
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

/// Something to draw.
#[derive(Clone, Copy)]
pub struct Layer {
    pub texture: TextureId,
    /// How large it is without having been made larger.
    pub size: Vec2,
    /// For how many seconds it has been there.
    pub age: f32,
}

#[derive(Default)]
pub struct Found {
    /// What there is, from the bottom to the top. If there are two, then the second one
    /// is about to replace the first.
    pub layers: [Option<Layer>; 2],
    /// Why there is nothing.
    pub error: Option<String>,
}

pub struct Pictures {
    shared: Arc<Shared>,
    results: Receiver<(Key, Result<Loaded, String>)>,
    states: HashMap<String, HashMap<Size, State>>,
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
                Ok(Loaded::Picture { picture, width, accent }) => {
                    let options = TextureOptions::LINEAR;
                    let texture = context.load_texture(&key.0, picture, options);
                    State::Ready { texture, width, accent, since: self.time, used: self.frame }
                }
                Err(error) => State::Failed(error),
            };
            self.states.entry(key.0).or_default().insert(key.1, state);
        }
    }

    fn want(&mut self, name: &str, size: Size, origin: &Origin) {
        self.wanted.push_back(((name.into(), size), origin.clone()));
    }

    fn state(&self, name: &str, size: Size) -> Option<&State> {
        self.states.get(name)?.get(&size)
    }

    fn use_layer(&mut self, name: &str, size: Size) -> Option<Layer> {
        let state = self.states.get_mut(name)?.get_mut(&size)?;
        let State::Ready { texture, width, since, used, .. } = state else { return None };
        *used = self.frame;
        let age = (self.time - *since) as f32;
        let size = texture.size_vec2();
        let size = size * (*width as f32 / size.x.max(1.0));
        Some(Layer { texture: texture.id(), size, age })
    }

    /// The versions of a picture that are there. Each one with its width, and with that
    /// of what it was made from.
    fn ready(&self, name: &str) -> Vec<(Size, u32, u32)> {
        let states = self.states.get(name).into_iter().flatten();
        let mut ready: Vec<_> = states
            .filter_map(|(size, state)| match (size, state) {
                (Size::Quick(_) | Size::Sharp(_), State::Ready { texture, width, .. }) => {
                    Some((*size, texture.size()[0] as u32, *width))
                }
                _ => None,
            })
            .collect();
        // Those that were made from something larger are better than all others.
        ready.sort_unstable_by_key(|(size, width, _)| (matches!(size, Size::Sharp(_)), *width));
        ready
    }

    /// What to cover an area with that is this large in pixels. Asks for something that
    /// is sharp there, and finds something else for as long as that takes.
    pub fn get(&mut self, origin: &Origin, area: Vec2) -> Found {
        let name = origin.key();
        let ready = self.ready(&name);
        // Only a part of the picture can be seen if it has another shape.
        let shape = ready.last().and_then(|(size, ..)| match self.state(&name, *size) {
            Some(State::Ready { texture, .. }) => Some(texture.size_vec2()),
            _ => None,
        });
        let part = shape.map_or(0.9, |shape| super::style::cover(shape, area).width());
        let needed = (area.x / part).max(1.0);
        let enough = needed * 0.9..=needed.max(320.0) * 2.2;

        let quick = |(size, ..): &&(Size, u32, u32)| matches!(size, Size::Quick(_));
        let best_quick =
            ready.iter().filter(quick).find(|(_, width, _)| enough.contains(&(*width as f32)));
        let wanted = Size::Quick(wide_enough(needed, ORDINARY));
        let (mut top, mut below) = (None, None);
        match best_quick.map(|(size, ..)| *size) {
            Some(size) => top = Some(size),
            None => match self.state(&name, wanted) {
                Some(State::Ready { .. }) => top = Some(wanted),
                Some(State::Failed(error)) if ready.is_empty() => {
                    return Found { error: Some(error.clone()), ..Found::default() };
                }
                Some(_) => {}
                None => self.want(&name, wanted, origin),
            },
        }
        let made_from = top.and_then(|top| ready.iter().find(|(size, ..)| *size == top));
        if let Some(&(Size::Quick(asked), _, width)) = made_from {
            if origin.can_be_sharper(width, asked, needed) {
                let sharp = Size::Sharp(wide_enough(needed, thumbnails::LARGE));
                match self.state(&name, sharp) {
                    Some(State::Ready { .. }) => (top, below) = (Some(sharp), top),
                    other => {
                        // Another sharp one does it for now.
                        let last = ready.last().map(|(size, ..)| *size);
                        if let Some(Size::Sharp(_)) = last {
                            (top, below) = (last, top);
                        }
                        if other.is_none() {
                            self.want(&name, sharp, origin);
                        }
                    }
                }
            }
        }
        let others = || ready.iter().rev().map(|(size, ..)| *size);
        let below = below.or_else(|| others().find(|other| Some(*other) != top));
        let Some(top) = top else {
            let layer = below.and_then(|size| self.use_layer(&name, size));
            return Found { layers: [layer, None], error: None };
        };
        let top = self.use_layer(&name, top);
        if top.is_some_and(|top| top.age >= FADE) {
            return Found { layers: [top, None], error: None };
        }
        let below = below.and_then(|size| self.use_layer(&name, size));
        match below {
            Some(_) => Found { layers: [below, top], error: None },
            None => Found { layers: [top, None], error: None },
        }
    }

    /// The light of a picture, to put around it.
    pub fn glow(&mut self, origin: &Origin) -> Option<TextureId> {
        let name = origin.key();
        if self.state(&name, Size::Glow).is_none() {
            self.want(&name, Size::Glow, origin);
        }
        self.use_layer(&name, Size::Glow).map(|layer| layer.texture)
    }

    /// What a preview that moves looks like now. Meant for one at a time.
    pub fn moving(&mut self, context: &Context, origin: &Origin) -> Option<&TextureHandle> {
        let name = origin.key();
        if self.state(&name, Size::Moving).is_none() {
            self.want(&name, Size::Moving, origin);
            return None;
        }
        let state = self.states.get_mut(&name)?.get_mut(&Size::Moving);
        let Some(State::Movie { movie, used }) = state else { return None };
        *used = self.frame;
        movie.as_mut()?.show(context, self.time)
    }

    /// The best version there is at the moment, while asking for one that is not small.
    pub fn best(&mut self, origin: &Origin) -> Option<Layer> {
        let name = origin.key();
        let best = self.ready(&name).last().copied();
        if best.is_none_or(|(_, width, _)| width < ORDINARY) {
            let ordinary = Size::Quick(ORDINARY);
            if self.state(&name, ordinary).is_none() {
                self.want(&name, ordinary, origin);
            }
        }
        best.and_then(|(size, ..)| self.use_layer(&name, size))
    }

    /// The most prominent colour, once the glow of the picture is there.
    pub fn accent(&self, origin: &Origin) -> Option<Option<Color32>> {
        match self.state(&origin.key(), Size::Glow) {
            Some(State::Ready { accent, .. }) => Some(*accent),
            _ => None,
        }
    }

    /// Call after everything has asked for pictures. Only what was wanted in
    /// this frame gets loaded, so scrolling past something costs nothing.
    pub fn end(&mut self) {
        let mut queue = self.shared.queue();
        let mut wanted = std::mem::take(&mut self.wanted);
        wanted.retain(|(key, _)| !queue.busy.contains(key));
        let is_sharp = |((_, size), _): &(Key, Origin)| matches!(size, Size::Sharp(_));
        (queue.sharper, queue.waiting) = wanted.into_iter().partition(is_sharp);
        if !queue.waiting.is_empty() || !queue.sharper.is_empty() {
            self.shared.changed.notify_all();
        }
        drop(queue);
        self.evict();
    }

    fn evict(&mut self) {
        let frame = self.frame;
        // Those that are not shown any more are quickly made again.
        for sizes in self.states.values_mut() {
            sizes.retain(|_, state| match state {
                State::Movie { movie, used } => movie.is_none() || *used == frame,
                _ => true,
            });
        }
        let mut unused: Vec<(u64, usize, (&String, &Size))> = Vec::new();
        for (name, sizes) in &self.states {
            for (size, state) in sizes {
                if let State::Ready { texture, used, .. } = state {
                    if *used < frame {
                        unused.push((*used, texture.byte_size(), (name, size)));
                    }
                }
            }
        }
        let mut total: usize = unused.iter().map(|(_, size, _)| size).sum();
        if total <= BUDGET {
            return;
        }
        unused.sort_unstable_by_key(|(used, ..)| *used);
        let mut gone: Vec<Key> = Vec::new();
        for (_, bytes, (name, size)) in unused {
            if total <= BUDGET {
                break;
            }
            gone.push((name.clone(), *size));
            total -= bytes;
        }
        for (name, size) in gone {
            if let Some(sizes) = self.states.get_mut(&name) {
                sizes.remove(&size);
            }
        }
    }

    /// Tries again to load what did not work.
    pub fn retry(&mut self) {
        for sizes in self.states.values_mut() {
            sizes.retain(|_, state| !matches!(state, State::Failed(_)));
        }
    }

    #[cfg(all(test, unix))]
    pub fn is_idle(&self) -> bool {
        let queue = self.shared.queue();
        queue.waiting.is_empty() && queue.sharper.is_empty() && queue.busy.is_empty()
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        self.shared.queue().closed = true;
        self.shared.changed.notify_all();
    }
}

/// The smallest width that is sharp enough, or else the largest one.
fn wide_enough(needed: f32, most: u32) -> u32 {
    WIDTHS.into_iter().find(|width| *width as f32 >= needed * 0.95).unwrap_or(most).min(most)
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
            if let Some(next) = queue.next() {
                break next;
            }
            queue = shared.changed.wait(queue).unwrap_or_else(PoisonError::into_inner);
        };
        queue.busy.insert(key.clone());
        drop(queue);

        let (size, folder) = (key.1, &shared.folder);
        let ready = |picture: RgbaImage, width: u32, accent| Loaded::Picture {
            width,
            picture: to_egui(&picture),
            accent,
        };
        let fitted = |picture: RgbaImage, wanted: u32| {
            let width = picture.width();
            ready(fit(picture, wanted), width.min(wanted), None)
        };
        let result = match size {
            Size::Moving => origin.load_movie(http, folder).map(Loaded::Movie),
            Size::Glow => origin
                .load(http, folder)
                .map(|picture| ready(glow(&picture), picture.width(), accent(&picture))),
            Size::Quick(width) => origin.load(http, folder).map(|p| fitted(p, width)),
            Size::Sharp(width) => origin.load_sharp(width, http, folder).map(|p| fitted(p, width)),
        };
        // In this order, or the picture might be requested once more.
        let sent = results.send((key.clone(), result));
        shared.queue().busy.remove(&key);
        if matches!(size, Size::Sharp(_)) {
            // Another one may have been waiting for this.
            shared.changed.notify_one();
        }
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
    fn widths() {
        assert_eq!(wide_enough(200.0, ORDINARY), 320);
        assert_eq!(wide_enough(400.0, ORDINARY), 400);
        // Nobody sees the difference.
        assert_eq!(wide_enough(415.0, ORDINARY), 400);
        assert_eq!(wide_enough(816.0, ORDINARY), ORDINARY);
        assert_eq!(wide_enough(816.0, thumbnails::LARGE), 800);
        assert_eq!(wide_enough(3000.0, thumbnails::LARGE), 1280);
    }

    #[test]
    fn sharper_ones_are_only_made_if_they_help() {
        let local = |path: &str| Origin::Local(Arc::new(Wallpaper::from_file(Path::new(path))));
        let image = local("/pictures/forest.png");
        assert!(image.can_be_sharper(640, 640, 800.0));
        assert!(!image.can_be_sharper(640, 640, 700.0), "good enough");
        assert!(!image.can_be_sharper(300, 640, 800.0), "the wallpaper itself is small");

        let online = |larger: Option<bool>| {
            Origin::Remote(Arc::new(Item {
                id: "1".into(),
                name: String::new(),
                kind: crate::api::Kind::Image,
                thumbnail: "https://127.0.0.1/small".into(),
                larger: larger.map(|heavy| crate::api::Larger {
                    url: "https://127.0.0.1/large".into(),
                    heavy,
                }),
                download: String::new(),
                page: String::new(),
                size: None,
                author: None,
                tags: Vec::new(),
                facts: None,
            }))
        };
        assert!(!online(None).can_be_sharper(300, 400, 700.0));
        assert!(online(Some(false)).can_be_sharper(300, 400, 360.0));
        // Several megabytes are too much for a slightly sharper picture.
        assert!(!online(Some(true)).can_be_sharper(300, 400, 400.0));
        assert!(online(Some(true)).can_be_sharper(300, 400, 700.0));
    }

    #[test]
    fn sharper_ones_wait_for_the_others() {
        let origin = || Origin::Local(Arc::new(Wallpaper::from_shader("silk")));
        let entry = |name: &str, size| ((name.to_string(), size), origin());
        let mut queue = Queue::default();
        for (name, width) in [("a", 800), ("a", 960), ("b", 800), ("c", 800)] {
            queue.sharper.push_back(entry(name, Size::Sharp(width)));
        }
        queue.waiting.push_back(entry("z", Size::Quick(320)));
        let mut next = || {
            let (key, _) = queue.next()?;
            queue.busy.insert(key.clone());
            Some(key)
        };
        assert_eq!(next(), Some(("z".into(), Size::Quick(320))));
        assert_eq!(next(), Some(("a".into(), Size::Sharp(800))));
        // Not both sizes of the same picture at once.
        assert_eq!(next(), Some(("b".into(), Size::Sharp(800))));
        assert_eq!(next(), None, "others need a worker too");
    }

    #[test]
    fn pictures_are_made_to_fit() {
        let width = |from, to| fit(RgbaImage::new(from, from), to).width();
        assert_eq!(width(1000, 400), 400);
        assert_eq!(width(200, 400), 400);
        assert_eq!(width(380, 400), 380);
        assert_eq!(fit(RgbaImage::new(300, 200), 600).dimensions(), (600, 400));
    }

    #[test]
    fn black_pictures() {
        assert!(is_black(&RgbaImage::from_pixel(90, 50, Rgba([3, 4, 9, 255]))));
        assert!(!is_black(&RgbaImage::from_pixel(90, 50, Rgba([30, 40, 90, 255]))));
    }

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

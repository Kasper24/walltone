//! Previews that move. Only the file is kept, because all of its pictures together
//! would take fifty times as much memory.

use egui::{Context, TextureHandle, TextureOptions};
use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder, Frames, ImageDecoder, Limits};
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

/// Some say that their pictures take no time at all, which means a normal speed.
const TOO_FAST: f64 = 0.015;
const NORMAL: f64 = 0.1;

pub struct Movie {
    file: Arc<[u8]>,
    frames: Frames<'static>,
    texture: Option<TextureHandle>,
    /// When it is time for another picture.
    next: f64,
}

/// Whether there is any point in making a [`Movie`] of it.
pub fn is_movie(file: &[u8]) -> bool {
    file.starts_with(b"GIF8")
}

impl Movie {
    pub fn new(file: Vec<u8>) -> Option<Self> {
        let file: Arc<[u8]> = file.into();
        let frames = open(&file)?;
        Some(Self { file, frames, texture: None, next: 0.0 })
    }

    /// The picture for this moment. Asks to be drawn again when it changes.
    pub fn show(&mut self, context: &Context, time: f64) -> Option<&TextureHandle> {
        // Nobody watches a window in the background, unless they point at it.
        let watched = context.input(|input| input.focused || input.pointer.has_pointer());
        if self.texture.is_none() || (watched && time >= self.next) {
            self.advance(context, time);
        }
        if watched && self.next.is_finite() {
            let wait = Duration::from_secs_f64((self.next - time).max(0.0));
            context.request_repaint_after(wait);
        }
        self.texture.as_ref()
    }

    fn advance(&mut self, context: &Context, time: f64) {
        let frame = match self.frames.next() {
            Some(Ok(frame)) => frame,
            // The end, or something broken that has to do as the end.
            _ => {
                let again = open(&self.file).and_then(|mut frames| {
                    let first = frames.next()?.ok()?;
                    Some((frames, first))
                });
                let Some((frames, first)) = again else {
                    self.next = f64::INFINITY;
                    return;
                };
                self.frames = frames;
                first
            }
        };
        let (milliseconds, parts) = frame.delay().numer_denom_ms();
        let delay = f64::from(milliseconds) / f64::from(parts.max(1)) / 1000.0;
        let delay = if delay < TOO_FAST { NORMAL } else { delay };
        // Stays in time, unless it has fallen behind.
        self.next = if time - self.next < delay { self.next + delay } else { time + delay };
        let picture = super::pictures::to_egui(frame.buffer());
        match &mut self.texture {
            Some(texture) => texture.set(picture, TextureOptions::LINEAR),
            none => *none = Some(context.load_texture("movie", picture, TextureOptions::LINEAR)),
        }
    }
}

fn open(file: &Arc<[u8]>) -> Option<Frames<'static>> {
    let mut decoder = GifDecoder::new(Cursor::new(Arc::clone(file))).ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(64 << 20);
    decoder.set_limits(limits).ok()?;
    Some(decoder.into_frames())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Frame, Rgba, RgbaImage};

    fn gif(colors: &[u8], delay: u32) -> Vec<u8> {
        let mut file = Vec::new();
        let mut encoder = GifEncoder::new(&mut file);
        for color in colors {
            let picture = RgbaImage::from_pixel(8, 8, Rgba([*color, 0, 0, 255]));
            let delay = Delay::from_numer_denom_ms(delay, 1);
            encoder.encode_frame(Frame::from_parts(picture, 0, 0, delay)).unwrap();
        }
        drop(encoder);
        file
    }

    /// Draws at these times, and tells when it wanted to go on.
    fn play(movie: &mut Movie, times: &[f64]) -> Vec<f64> {
        let context = Context::default();
        let mut next = Vec::new();
        for time in times {
            let _ =
                context.run(egui::RawInput { focused: true, ..Default::default() }, |context| {
                    assert!(movie.show(context, *time).is_some());
                });
            next.push((movie.next * 1000.0).round() / 1000.0);
        }
        next
    }

    #[test]
    fn plays_in_time_and_starts_again() {
        let mut movie = Movie::new(gif(&[10, 20, 30], 50)).unwrap();
        // Nothing changes too early, and three pictures are followed by the first one.
        let next = play(&mut movie, &[5.0, 5.02, 5.05, 5.11, 5.16, 5.2]);
        assert_eq!(next, [5.05, 5.05, 5.1, 5.15, 5.2, 5.25]);
        // After a break it goes on from there.
        assert_eq!(play(&mut movie, &[60.0]), [60.05]);
    }

    #[test]
    fn hurried_ones_are_slowed_down() {
        let mut movie = Movie::new(gif(&[10, 20], 0)).unwrap();
        assert_eq!(play(&mut movie, &[1.0]), [1.1]);
    }

    #[test]
    fn broken_files_are_no_movies() {
        assert!(Movie::new(b"GIF89a".to_vec()).is_none());
        assert!(!is_movie(b"\x89PNG"));
        // Half of one shows what there is.
        let whole = gif(&[10, 20, 30, 40], 50);
        let mut movie = Movie::new(whole[..whole.len() * 2 / 3].to_vec()).unwrap();
        play(&mut movie, &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    }
}

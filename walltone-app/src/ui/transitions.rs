//! What transitions look like. The real ones are drawn by the wallpaper
//! service, in `walltone-runtime/src/shaders/transition.wgsl`. These are the
//! same, but work without a graphics card and on much smaller pictures.

use egui::{Color32, ColorImage};
use image::RgbaImage;
use walltone_protocol::{Transition, TransitionKind};

type Rgb = [f32; 3];

/// A picture that can be looked up anywhere from 0 to 1.
#[derive(Clone)]
pub struct Frame {
    width: usize,
    height: usize,
    pixels: Vec<Rgb>,
}

impl Frame {
    /// Cuts off what does not fit into the shape.
    pub fn new(picture: &RgbaImage, width: u32, height: u32) -> Self {
        let filter = image::imageops::FilterType::Triangle;
        let (w, h) = (picture.width().max(1), picture.height().max(1));
        let scale = (f64::from(width) / f64::from(w)).max(f64::from(height) / f64::from(h));
        let part = |size: f64, most: u32| ((size / scale).round() as u32).clamp(1, most);
        let (cw, ch) = (part(f64::from(width), w), part(f64::from(height), h));
        let part = image::imageops::crop_imm(picture, (w - cw) / 2, (h - ch) / 2, cw, ch);
        let small = image::imageops::resize(&*part, width, height, filter);
        let pixels = small.pixels().map(|p| [0, 1, 2].map(|i| f32::from(p.0[i]) / 255.0));
        Self { width: width as usize, height: height as usize, pixels: pixels.collect() }
    }

    pub fn plain(color: Color32, width: u32, height: u32) -> Self {
        let color = [color.r(), color.g(), color.b()].map(|channel| f32::from(channel) / 255.0);
        let pixels = vec![color; (width * height) as usize];
        Self { width: width as usize, height: height as usize, pixels }
    }

    fn at(&self, [u, v]: [f32; 2]) -> Rgb {
        let x = ((u * self.width as f32) as isize).clamp(0, self.width as isize - 1);
        let y = ((v * self.height as f32) as isize).clamp(0, self.height as isize - 1);
        self.pixels[y as usize * self.width + x as usize]
    }
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn fract(x: f32) -> f32 {
    x - x.floor()
}

fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn length([x, y]: [f32; 2]) -> f32 {
    x.hypot(y)
}

fn hash([x, y]: [f32; 2]) -> f32 {
    let q = [x, y, x].map(|v| fract(v * 0.1031));
    let dot = q[0] * (q[1] + 33.33) + q[1] * (q[2] + 33.33) + q[2] * (q[0] + 33.33);
    let q = q.map(|v| v + dot);
    fract((q[0] + q[1]) * q[2])
}

fn value_noise([x, y]: [f32; 2]) -> f32 {
    let (cx, cy) = (x.floor(), y.floor());
    let s = [x - cx, y - cy].map(|f| f * f * (3.0 - 2.0 * f));
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    lerp(
        lerp(hash([cx, cy]), hash([cx + 1.0, cy]), s[0]),
        lerp(hash([cx, cy + 1.0]), hash([cx + 1.0, cy + 1.0]), s[0]),
        s[1],
    )
}

fn clouds([x, y]: [f32; 2]) -> f32 {
    let layer = |scale: f32, offset: f32| value_noise([x * scale + offset, y * scale + offset]);
    let sum = layer(1.0, 0.0) * 0.5
        + layer(2.1, 17.0) * 0.27
        + layer(4.3, 41.0) * 0.15
        + layer(8.9, 73.0) * 0.08;
    ((sum - 0.2) / 0.6).clamp(0.0, 1.0)
}

struct Moment<'a> {
    before: &'a Frame,
    after: &'a Frame,
    kind: TransitionKind,
    size: [f32; 2],
    origin: [f32; 2],
    direction: [f32; 2],
    progress: f32,
}

/// Both pictures have to be of the same size, which is that of the result.
pub fn draw(before: &Frame, after: &Frame, how: &Transition, progress: f32) -> ColorImage {
    let (width, height) = (before.width, before.height);
    let angle = how.angle.to_radians();
    let moment = Moment {
        before,
        after,
        kind: how.kind,
        size: [width as f32, height as f32],
        origin: how.origin,
        direction: [angle.cos(), angle.sin()],
        progress: progress.clamp(0.0, 1.0),
    };
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let color = moment.blend([x as f32 + 0.5, y as f32 + 0.5]);
            let [r, g, b] = color.map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            pixels.push(Color32::from_rgb(r, g, b));
        }
    }
    ColorImage::new([width, height], pixels)
}

impl Moment<'_> {
    fn front(&self, at: f32, softness: f32) -> f32 {
        ((self.progress * (1.0 + softness) - at) / softness).clamp(0.0, 1.0)
    }

    fn along(&self, [u, v]: [f32; 2]) -> f32 {
        let [x, y] = self.direction;
        ((u - 0.5) * x + (v - 0.5) * y) / (x.abs() + y.abs()) + 0.5
    }

    fn seen_from_origin(&self, [u, v]: [f32; 2]) -> [f32; 2] {
        [(u - self.origin[0]) * self.size[0] / self.size[1], v - self.origin[1]]
    }

    fn farthest_corner(&self) -> [f32; 2] {
        let [x, y] = self.origin.map(|o| o.max(1.0 - o));
        [x * self.size[0] / self.size[1], y]
    }

    fn blend(&self, pixel: [f32; 2]) -> Rgb {
        use TransitionKind as Kind;
        let uv @ [u, v] = [pixel[0] / self.size[0], pixel[1] / self.size[1]];
        let p = self.progress;
        let peak = 1.0 - (2.0 * p - 1.0).abs();
        let both = |amount: f32| mix(self.before.at(uv), self.after.at(uv), amount);
        match self.kind {
            Kind::Cut => both(f32::from(u8::from(p >= 0.5))),
            Kind::Fade | Kind::Random => both(p),
            Kind::Wipe => both(self.front(self.along(uv), 0.08)),
            Kind::Slide => {
                let [x, y] = self.direction;
                let axis = if x.abs() >= y.abs() { [x.signum(), 0.0] } else { [0.0, y.signum()] };
                let incoming = [u + axis[0] * (1.0 - p), v + axis[1] * (1.0 - p)];
                if incoming.iter().all(|at| (0.0..=1.0).contains(at)) {
                    return self.after.at(incoming);
                }
                self.before.at([u - axis[0] * p, v - axis[1] * p])
            }
            Kind::Circle | Kind::CircleClose => {
                let radius = length(self.seen_from_origin(uv)) / length(self.farthest_corner());
                let at = if self.kind == Kind::Circle { radius } else { 1.0 - radius };
                both(self.front(at, 0.02))
            }
            Kind::Diamond => {
                let corner = self.farthest_corner();
                let [x, y] = self.seen_from_origin(uv);
                both(self.front((x.abs() + y.abs()) / (corner[0] + corner[1]), 0.02))
            }
            Kind::Wave => {
                let across = (v - 0.5) * self.direction[0] - (u - 0.5) * self.direction[1];
                let ripple =
                    (across * 18.0 + p * 7.0).sin() * 0.04 + (across * 7.0 - p * 4.0).sin() * 0.05;
                both(self.front((self.along(uv) + ripple + 0.09) / 1.18, 0.02))
            }
            Kind::Zoom => {
                let towards = |scale: f32| {
                    let [x, y] = self.origin;
                    [(u - x) / scale + x, (v - y) / scale + y]
                };
                mix(
                    self.before.at(towards(1.0 + 0.8 * p)),
                    self.after.at(towards(1.0 + 0.3 * (1.0 - p))),
                    smoothstep(0.0, 1.0, p),
                )
            }
            Kind::Pixelate => {
                let block = (peak * peak * self.size[1] / 14.0).max(1.0);
                let snap = |at: f32, size: f32| ((at / block).floor() + 0.5) * block / size;
                let at = [snap(pixel[0], self.size[0]), snap(pixel[1], self.size[1])];
                mix(self.before.at(at), self.after.at(at), smoothstep(0.4, 0.6, p))
            }
            Kind::Dissolve => {
                // Grains are smaller here than they are on a real screen.
                both(self.front(hash([pixel[0].floor() + 31.0, pixel[1].floor() + 31.0]), 0.1))
            }
            Kind::Burn => self.burn(uv),
            Kind::Blinds => both(self.front(fract(self.along(uv) * 11.999), 0.05)),
            Kind::Ripple => {
                let offset = self.seen_from_origin(uv);
                let distance = length(offset).max(0.0001);
                let push = (distance * 34.0 - p * 22.0).sin() * 0.022 * peak / distance;
                let at = [u + offset[0] * push, v + offset[1] * push];
                let amount = self.front(distance / length(self.farthest_corner()), 0.5);
                mix(self.before.at(at), self.after.at(at), amount)
            }
            Kind::Glitch => self.glitch(uv, peak),
        }
    }

    fn burn(&self, uv: [f32; 2]) -> Rgb {
        let at = clouds([uv[0] * self.size[0] / self.size[1] * 4.0 + 20.0, uv[1] * 4.0 + 20.0]);
        let ember = 0.14;
        let edge = (self.progress * (1.0 + ember) - at) / ember;
        if edge >= 1.0 {
            return self.after.at(uv);
        }
        if edge <= 0.0 {
            return self.before.at(uv);
        }
        let black = self.before.at(uv).map(|c| c * (1.0 - edge) * (1.0 - edge));
        let heat = edge.powi(3) * (1.0 - smoothstep(0.85, 1.0, edge)) * 1.6;
        let picture = mix(black, self.after.at(uv), smoothstep(0.85, 1.0, edge));
        [picture[0] + 1.6 * heat, picture[1] + 0.55 * heat, picture[2] + 0.12 * heat]
    }

    fn glitch(&self, [u, v]: [f32; 2], peak: f32) -> Rgb {
        let p = self.progress;
        let tick = (p * 16.0).floor() + 11.0;
        let row = (v * 26.0).floor();
        let moves = hash([tick, row + 9.0]) >= 0.45;
        let shift = if moves { (hash([row, tick]) - 0.5) * 0.16 * peak } else { 0.0 };
        let split = 0.012 * peak;
        let swapped = p >= 1.0 || (p > 0.0 && hash([row + 3.0, tick + 5.0]) < p);
        let picture = if swapped { self.after } else { self.before };
        let x = fract(u + shift);
        let channel = |x: f32, i: usize| picture.at([fract(x), v])[i];
        [channel(x + split, 0), channel(x, 1), channel(x - split + 1.0, 2)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_starts_with_one_and_ends_with_the_other() {
        let picture = |seed: u32| {
            RgbaImage::from_fn(40, 24, |x, y| {
                image::Rgba([(x * 6) as u8, (y * 10) as u8, (seed * 200) as u8, 255])
            })
        };
        let (before, after) = (Frame::new(&picture(0), 40, 24), Frame::new(&picture(1), 40, 24));
        for kind in TransitionKind::ALL {
            let how = Transition { kind, angle: 30.0, ..Transition::default() };
            let expected = |frame: &Frame| {
                let how = Transition { kind: TransitionKind::Fade, ..Transition::default() };
                draw(frame, frame, &how, 0.0)
            };
            assert_eq!(draw(&before, &after, &how, 0.0), expected(&before), "{kind:?} starts");
            assert_eq!(draw(&before, &after, &how, 1.0), expected(&after), "{kind:?} ends");
        }
    }

    #[test]
    fn pictures_are_cut_to_shape() {
        // The outer quarters are red.
        let picture = RgbaImage::from_fn(80, 20, |x, _| {
            if (20..60).contains(&x) {
                image::Rgba([0, 0, 255, 255])
            } else {
                image::Rgba([255, 0, 0, 255])
            }
        });
        let frame = Frame::new(&picture, 40, 20);
        assert_eq!(frame.at([0.02, 0.5]), [0.0, 0.0, 1.0]);
        assert_eq!(frame.at([0.98, 0.5]), [0.0, 0.0, 1.0]);
    }
}

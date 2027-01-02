//! Where a picture goes on an output.

use walltone_protocol::{Output, Scaling};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    /// The smallest rectangle around these outputs, in logical coordinates.
    pub fn around<'a>(outputs: impl IntoIterator<Item = &'a Output>) -> Option<Self> {
        outputs
            .into_iter()
            .map(|o| {
                (o.x as f32, o.y as f32, o.x as f32 + o.width as f32, o.y as f32 + o.height as f32)
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
            .map(|(left, top, right, bottom)| Self {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            })
    }
}

/// Scales `picture` about the centre of `area` until it covers or fits it.
fn centred(picture: (f32, f32), area: Rect, scale: f32) -> Rect {
    let (width, height) = (picture.0 * scale, picture.1 * scale);
    Rect {
        x: area.x + (area.width - width) / 2.0,
        y: area.y + (area.height - height) / 2.0,
        width,
        height,
    }
}

/// Position and size of a picture in the output's physical pixels.
///
/// `pixels` is the size of the surface being drawn to, and `group` the area
/// spanned by every output showing the same scene.
pub fn place(
    scaling: Scaling,
    picture: (u32, u32),
    output: &Output,
    pixels: (u32, u32),
    group: Option<Rect>,
) -> Rect {
    let picture = (picture.0.max(1) as f32, picture.1.max(1) as f32);
    let screen = Rect { x: 0.0, y: 0.0, width: pixels.0 as f32, height: pixels.1 as f32 };
    let cover = |area: Rect| (area.width / picture.0).max(area.height / picture.1);

    match scaling {
        Scaling::Fill => centred(picture, screen, cover(screen)),
        Scaling::Fit => {
            let scale = (screen.width / picture.0).min(screen.height / picture.1);
            centred(picture, screen, scale)
        }
        Scaling::Stretch => screen,
        Scaling::Center => {
            let rect = centred(picture, screen, 1.0);
            // Half-pixel offsets would blur an otherwise exact copy.
            Rect { x: rect.x.floor(), y: rect.y.floor(), ..rect }
        }
        Scaling::Tile => Rect { x: 0.0, y: 0.0, width: picture.0, height: picture.1 },
        Scaling::Span => {
            let Some(group) = group else {
                return centred(picture, screen, cover(screen));
            };
            let whole = centred(picture, group, cover(group));
            let to_pixels = screen.width / output.width.max(1) as f32;
            Rect {
                x: (whole.x - output.x as f32) * to_pixels,
                y: (whole.y - output.y as f32) * to_pixels,
                width: whole.width * to_pixels,
                height: whole.height * to_pixels,
            }
        }
    }
}

/// Largest size at which any of these outputs will show the picture, or `None`
/// if it has to stay at its original size.
pub fn largest_use(
    picture: (u32, u32),
    uses: impl IntoIterator<Item = (Scaling, Output, Option<Rect>)>,
) -> Option<(u32, u32)> {
    let mut largest = (0.0f32, 0.0f32);
    for (scaling, output, group) in uses {
        if matches!(scaling, Scaling::Center | Scaling::Tile) {
            return None;
        }
        let pixels = (output.pixel_width, output.pixel_height);
        let rect = place(scaling, picture, &output, pixels, group);
        largest = (largest.0.max(rect.width), largest.1.max(rect.height));
    }
    Some((largest.0.ceil() as u32, largest.1.ceil() as u32))
}

/// Shrinks a size to what a texture can hold, keeping its shape.
pub fn fit_texture((width, height): (u32, u32), max: u32) -> (u32, u32) {
    let scale = (f64::from(max) / f64::from(width.max(height).max(1))).min(1.0);
    let scaled = |v: u32| ((f64::from(v) * scale) as u32).clamp(1, max);
    (scaled(width), scaled(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(x: i32, y: i32, width: u32, height: u32, scale: f64) -> Output {
        Output {
            id: format!("{x},{y}"),
            description: String::new(),
            x,
            y,
            width,
            height,
            scale,
            pixel_width: (width as f64 * scale) as u32,
            pixel_height: (height as f64 * scale) as u32,
        }
    }

    fn placed(scaling: Scaling, picture: (u32, u32)) -> (f32, f32, f32, f32) {
        let out = output(0, 0, 1920, 1080, 1.0);
        let r = place(scaling, picture, &out, (1920, 1080), None);
        (r.x, r.y, r.width, r.height)
    }

    #[test]
    fn fill_crops_evenly_on_both_sides() {
        assert_eq!(placed(Scaling::Fill, (1000, 1000)), (0.0, -420.0, 1920.0, 1920.0));
        assert_eq!(placed(Scaling::Fill, (4000, 1000)), (-1200.0, 0.0, 4320.0, 1080.0));
    }

    #[test]
    fn fit_letterboxes_evenly() {
        assert_eq!(placed(Scaling::Fit, (1000, 1000)), (420.0, 0.0, 1080.0, 1080.0));
    }

    #[test]
    fn center_keeps_pixels_exact() {
        assert_eq!(placed(Scaling::Center, (101, 101)), (909.0, 489.0, 101.0, 101.0));
        assert_eq!(placed(Scaling::Center, (3840, 2160)), (-960.0, -540.0, 3840.0, 2160.0));
    }

    #[test]
    fn span_lines_up_across_outputs_with_different_scales() {
        let left = output(0, 0, 1920, 1080, 1.0);
        let right = output(1920, 0, 1920, 1080, 2.0);
        let group = Rect::around([&left, &right]);
        let a = place(Scaling::Span, (3840, 1080), &left, (1920, 1080), group);
        let b = place(Scaling::Span, (3840, 1080), &right, (3840, 2160), group);
        assert_eq!((a.x, a.y, a.width, a.height), (0.0, 0.0, 3840.0, 1080.0));
        assert_eq!((b.x, b.y, b.width, b.height), (-3840.0, 0.0, 7680.0, 2160.0));
    }

    #[test]
    fn largest_use_considers_every_output() {
        let small = output(0, 0, 1920, 1080, 1.0);
        let large = output(1920, 0, 1920, 1080, 2.0);
        let uses = |scaling| [(Scaling::Fill, small.clone(), None), (scaling, large.clone(), None)];
        assert_eq!(largest_use((8000, 4500), uses(Scaling::Fill)), Some((3840, 2160)));
        assert_eq!(largest_use((8000, 4500), uses(Scaling::Center)), None);
    }
}

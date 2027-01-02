//! Reads `.tex` pictures: plain or block-compressed pixels, whole PNG, JPEG or MP4 files, sheets
//! of animation frames and the 3D tables that change colours.

use std::borrow::Cow;

use crate::bytes::Reader;
use crate::{Error, Result};

/// How the pixels are stored when they aren't a whole image file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Rgba8,
    /// BC1.
    Dxt1,
    /// BC2.
    Dxt3,
    /// BC3.
    Dxt5,
    Rg8,
    R8,
    Rg16Float,
    R16Float,
    Bc7,
    Rgb10A2,
    Rgba16Float,
}

impl Format {
    fn new(raw: u32) -> Result<Self> {
        Ok(match raw {
            0 => Format::Rgba8,
            4 => Format::Dxt5,
            6 => Format::Dxt3,
            7 => Format::Dxt1,
            8 => Format::Rg8,
            9 => Format::R8,
            10 => Format::Rg16Float,
            11 => Format::R16Float,
            12 => Format::Bc7,
            13 => Format::Rgb10A2,
            14 => Format::Rgba16Float,
            _ => return Err(Error::new(format!("unknown picture format {raw}"))),
        })
    }

    /// Bytes for a level of this size. Compressed formats store blocks of 4 by 4 pixels.
    pub fn bytes(self, width: u32, height: u32) -> u64 {
        let (w, h) = (u64::from(width), u64::from(height));
        let blocks = w.div_ceil(4) * h.div_ceil(4);
        match self {
            Format::Dxt1 => blocks * 8,
            Format::Dxt3 | Format::Dxt5 | Format::Bc7 => blocks * 16,
            Format::R8 => w * h,
            Format::Rg8 | Format::R16Float => w * h * 2,
            Format::Rgba8 | Format::Rg16Float | Format::Rgb10A2 => w * h * 4,
            Format::Rgba16Float => w * h * 8,
        }
    }
}

const NEAREST: u32 = 0x1;
const CLAMP: u32 = 0x2;
const ANIMATED: u32 = 0x4;
const VOLUME: u32 = 0x40;
/// The bits from here on say which channels were painted.
const PARTS_SHIFT: u32 = 20;

/// Largest level that is unpacked: 16384 by 16384 pixels in full colour.
const MAX_LEVEL: u32 = 1 << 30;

#[derive(Debug)]
pub struct Texture<'a> {
    pub format: Format,
    /// Size of the stored picture, which can be padded.
    pub width: u32,
    pub height: u32,
    /// Size of the part that holds the picture.
    pub used_width: u32,
    pub used_height: u32,
    /// Above 1 only for colour tables.
    pub depth: u32,
    /// Show hard pixels instead of smoothing.
    pub nearest: bool,
    /// Stretch the edge instead of repeating the picture.
    pub clamp: bool,
    /// Each image with its levels, largest first.
    pub images: Vec<Vec<Level<'a>>>,
    pub animation: Option<Animation>,
}

/// One size of a picture.
#[derive(Debug)]
pub struct Level<'a> {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub data: Cow<'a, [u8]>,
}

/// What [`Level::data`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// Pixels in the texture's format.
    Pixels,
    /// A whole PNG, JPEG or similar file.
    Image,
    /// A whole MP4 file.
    Video,
}

#[derive(Debug, Default)]
pub struct Animation {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<Frame>,
}

/// A rectangle of one image, shown for a while. Its sides can point in any direction, because
/// frames may be stored turned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub image: u32,
    pub seconds: f32,
    pub origin: [f32; 2],
    pub across: [f32; 2],
    pub down: [f32; 2],
}

/// The number of the format, and which channels were painted. Shaders are built differently
/// depending on these.
pub(crate) fn format_and_parts(data: &[u8]) -> Result<(u32, u32)> {
    let r = &mut Reader::new(data);
    expect(r, "TEXV", 5)?;
    expect(r, "TEXI", 1)?;
    Ok((r.u32()?, r.u32()? >> PARTS_SHIFT))
}

impl<'a> Texture<'a> {
    pub fn read(data: &'a [u8]) -> Result<Self> {
        let r = &mut Reader::new(data);
        expect(r, "TEXV", 5)?;
        expect(r, "TEXI", 1)?;
        let format = Format::new(r.u32()?)?;
        let flags = r.u32()?;
        let (width, height) = (r.u32()?, r.u32()?);
        let (used_width, used_height) = (r.u32()?, r.u32()?);
        let volume = flags & VOLUME != 0;
        let depth = if volume { r.u32()? } else { 1 };
        let _average_colour = r.u32()?;

        let version = r.version("TEXB")?;
        if !(1..=4).contains(&version) {
            return Err(Error::new(format!("unknown picture version {version}")));
        }
        let count = r.count(4)?;
        // Which kind of image file it is. The content tells the same, and more reliably.
        let kind = if version >= 3 { r.i32()? } else { -1 };
        let video = version >= 4 && r.u32()? == 1;
        let layout = Layout { version, volume, described: video || (version >= 4 && kind == 35) };
        let mut images = Vec::with_capacity(count);
        for _ in 0..count {
            let levels = r.count(12)?;
            images.push((0..levels).map(|_| level(r, layout)).collect::<Result<_>>()?);
        }
        let animation = if flags & ANIMATED != 0 { Some(animation(r)?) } else { None };
        Ok(Texture {
            format,
            width,
            height,
            used_width,
            used_height,
            depth,
            nearest: flags & NEAREST != 0,
            clamp: flags & CLAMP != 0,
            images,
            animation,
        })
    }

    /// What a level holds, told from the data itself.
    pub fn content(&self, level: &Level) -> Content {
        content(self.format, level)
    }
}

pub(crate) fn content(format: Format, level: &Level) -> Content {
    let pixels = format.bytes(level.width, level.height) * u64::from(level.depth);
    if level.data.len() as u64 == pixels {
        Content::Pixels
    } else if level.data.get(4..8) == Some(b"ftyp") {
        Content::Video
    } else if image::guess_format(&level.data).is_ok() {
        Content::Image
    } else {
        Content::Pixels
    }
}

fn expect(r: &mut Reader, name: &str, newest: u32) -> Result<()> {
    match r.version(name)? {
        v if v == newest => Ok(()),
        v => Err(Error::new(format!("unknown {name} version {v}"))),
    }
}

#[derive(Clone, Copy)]
struct Layout {
    version: u32,
    volume: bool,
    /// Each level starts with a description of the video.
    described: bool,
}

fn level<'a>(r: &mut Reader<'a>, layout: Layout) -> Result<Level<'a>> {
    if layout.described {
        r.take(8)?;
        r.text()?;
        r.u32()?;
    }
    let (width, height) = (r.u32()?, r.u32()?);
    let depth = if layout.volume { r.u32()? } else { 1 };
    let (packed, size) = if layout.version >= 2 { (r.u32()?, r.u32()?) } else { (0, 0) };
    let stored = r.blob()?;
    let data = match packed {
        0 => Cow::Borrowed(stored),
        1 if size > MAX_LEVEL => return Err(Error::new(format!("picture of {size} bytes"))),
        1 => {
            let unpacked = lz4_flex::block::decompress(stored, size as usize);
            Cow::Owned(unpacked.map_err(|e| Error::new(format!("damaged picture: {e}")))?)
        }
        other => return Err(Error::new(format!("unknown picture compression {other}"))),
    };
    Ok(Level { width, height, depth, data })
}

fn animation(r: &mut Reader) -> Result<Animation> {
    let version = r.version("TEXS")?;
    if !(1..=3).contains(&version) {
        return Err(Error::new(format!("unknown animation version {version}")));
    }
    let count = r.u32()? as usize;
    let (mut width, mut height) = if version >= 3 { (r.u32()?, r.u32()?) } else { (0, 0) };
    if count.saturating_mul(32) > r.remaining() {
        return Err(Error::new(format!("{count} animation frames don't fit in the file")));
    }
    let mut frames = Vec::with_capacity(count);
    for _ in 0..count {
        let (image, seconds) = (r.u32()?, r.f32()?);
        // The first version has whole numbers where later ones have fractions.
        let mut side = || if version == 1 { Ok(r.i32()? as f32) } else { r.f32() };
        let v = [side()?, side()?, side()?, side()?, side()?, side()?];
        // Frames can lie on their side to save space.
        let (across, down) = ([v[2], v[3]], [v[4], v[5]]);
        frames.push(Frame { image, seconds, origin: [v[0], v[1]], across, down });
    }
    if let (true, Some(first)) = (version < 3, frames.first()) {
        (width, height) = (first.across[0] as u32, first.down[1] as u32);
    }
    Ok(Animation { width, height, frames })
}

impl Animation {
    pub fn seconds(&self) -> f64 {
        self.frames.iter().map(|f| f64::from(f.seconds)).sum()
    }

    /// The frame shown at a time, starting over at the end.
    pub fn frame_at(&self, seconds: f64) -> Option<&Frame> {
        let total = self.seconds();
        let mut left = if total > 0.0 { seconds.rem_euclid(total) } else { 0.0 };
        let shown = self.frames.iter().find(|f| {
            left -= f64::from(f.seconds);
            left <= 0.0
        });
        shown.or(self.frames.last())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct File(Vec<u8>);

    impl File {
        fn new(format: u32, flags: u32, size: u32, container: &str) -> Self {
            let mut f = File(b"TEXV0005\0TEXI0001\0".to_vec());
            f.add(&[format, flags, size, size, size, size, 0]);
            f.0.extend(container.as_bytes());
            f.0.push(0);
            f
        }

        fn add(&mut self, values: &[u32]) {
            values.iter().for_each(|v| self.0.extend(v.to_le_bytes()));
        }
    }

    fn plain() -> File {
        let mut f = File::new(9, CLAMP, 2, "TEXB0003");
        f.add(&[1, u32::MAX, 1, 2, 2, 0, 0, 4]);
        f.0.extend([1, 2, 3, 4]);
        f
    }

    #[test]
    fn reads_plain_pixels() {
        let f = plain();
        let t = Texture::read(&f.0).unwrap();
        assert_eq!((t.format, t.width, t.clamp, t.nearest), (Format::R8, 2, true, false));
        assert_eq!(t.images[0][0].data.as_ref(), [1, 2, 3, 4]);
        assert_eq!(t.content(&t.images[0][0]), Content::Pixels);
    }

    #[test]
    fn unpacks_compressed_pixels() {
        let packed = lz4_flex::block::compress(&[7; 64]);
        let mut f = File::new(0, 0, 4, "TEXB0002");
        f.add(&[1, 1, 4, 4, 1, 64, packed.len() as u32]);
        f.0.extend(packed);
        assert_eq!(Texture::read(&f.0).unwrap().images[0][0].data.as_ref(), [7; 64]);
    }

    #[test]
    fn a_cut_off_file_is_an_error() {
        let f = plain();
        for len in 0..f.0.len() {
            assert!(Texture::read(&f.0[..len]).is_err(), "{len} bytes");
        }
    }

    #[test]
    fn plays_frames_in_turn() {
        let mut f = File::new(9, ANIMATED, 2, "TEXB0001");
        f.add(&[1, 1, 2, 2, 4, 0]);
        f.0.extend(b"TEXS0003\0");
        f.add(&[2, 1, 2]);
        for x in [0.0f32, 1.0] {
            f.add(&[0]);
            [0.5, x, 0.0, 1.0, 0.0, 0.0, 2.0]
                .iter()
                .for_each(|v: &f32| f.0.extend(v.to_le_bytes()));
        }
        let t = Texture::read(&f.0).unwrap();
        let a = t.animation.unwrap();
        assert_eq!((a.width, a.height, a.frames[1].down), (1, 2, [0.0, 2.0]));
        let x = |t| a.frame_at(t).unwrap().origin[0];
        assert_eq!([x(0.1), x(0.7), x(1.2), x(9.9)], [0.0, 1.0, 0.0, 1.0]);
        assert!(Animation::default().frame_at(1.0).is_none());
    }

    #[test]
    fn the_first_version_has_whole_numbers() {
        let mut f = File::new(9, ANIMATED, 2, "TEXB0001");
        f.add(&[1, 1, 2, 2, 4, 0]);
        f.0.extend(b"TEXS0001\0");
        // Once as it is, once lying on its side.
        for frame in [[0, 0, 2, 0, 0, 1], [0, 2, 0, -2, 1, 0i32]] {
            if frame[2] == 2 {
                f.add(&[2]);
            }
            f.add(&[0, 0.1f32.to_bits()]);
            f.add(&frame.map(|n| n as u32));
        }
        let animation = Texture::read(&f.0).unwrap().animation.unwrap();
        assert_eq!((animation.width, animation.height), (2, 1));
        let frame = animation.frames[1];
        assert_eq!((frame.origin, frame.across, frame.down), ([0.0, 2.0], [0.0, -2.0], [1.0, 0.0]));
    }
}

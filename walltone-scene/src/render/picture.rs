//! Puts picture files on the GPU.

use wgpu::{TextureDimension, TextureFormat};

use crate::tex::{Animation, Content, Format, Texture};
use crate::{Error, Result};

/// A picture file on the GPU.
pub struct Picture {
    /// One view for each image: frames of an animation can be spread over several.
    pub views: Vec<wgpu::TextureView>,
    /// Width and height as stored, then those of the part that is used.
    pub size: [f32; 4],
    /// The full size of each image, which frames are measured in.
    pub sheets: Vec<[f32; 2]>,
    pub levels: u32,
    pub nearest: bool,
    pub clamp: bool,
    pub animation: Option<Animation>,
}

/// Unpacked and ready to be sent to the GPU, which can be prepared on any thread.
pub struct Prepared {
    format: TextureFormat,
    depth: u32,
    images: Vec<Vec<(u32, u32, Vec<u8>)>>,
    used: [f32; 2],
    sheets: Vec<[f32; 2]>,
    nearest: bool,
    clamp: bool,
    animation: Option<Animation>,
}

fn gpu_format(format: Format) -> TextureFormat {
    match format {
        Format::Rgba8 => TextureFormat::Rgba8Unorm,
        Format::Dxt1 => TextureFormat::Bc1RgbaUnorm,
        Format::Dxt3 => TextureFormat::Bc2RgbaUnorm,
        Format::Dxt5 => TextureFormat::Bc3RgbaUnorm,
        Format::Rg8 => TextureFormat::Rg8Unorm,
        Format::R8 => TextureFormat::R8Unorm,
        Format::Rg16Float => TextureFormat::Rg16Float,
        Format::R16Float => TextureFormat::R16Float,
        Format::Bc7 => TextureFormat::Bc7RgbaUnorm,
        Format::Rgb10A2 => TextureFormat::Rgb10a2Unorm,
        Format::Rgba16Float => TextureFormat::Rgba16Float,
    }
}

impl Prepared {
    pub fn read(data: &[u8], largest: u32) -> Result<Self> {
        let texture = Texture::read(data)?;
        let mut format = gpu_format(texture.format);
        let mut used = [texture.used_width as f32, texture.used_height as f32];
        let mut stored = (texture.width, texture.height);
        // Levels that are too large for this GPU are left out.
        let fits = |width: u32, height: u32| width.max(height) <= largest;
        let mut images = Vec::new();
        let mut sheets = Vec::new();
        for levels in texture.images {
            let mut image: Vec<(u32, u32, Vec<u8>)> = Vec::new();
            for level in levels {
                let (width, height, data) = match content(texture.format, &level) {
                    Content::Pixels => (level.width, level.height, level.data.into_owned()),
                    Content::Image => {
                        let pixels = image::load_from_memory(&level.data)
                            .map_err(|e| Error::new(format!("damaged picture: {e}")))?
                            .into_rgba8();
                        format = TextureFormat::Rgba8Unorm;
                        (pixels.width(), pixels.height(), pixels.into_raw())
                    }
                    Content::Video => return Err(Error::new("videos in scenes don't work yet")),
                };
                let half = |n: u32| (n / 2).max(1);
                let follows =
                    image.last().is_none_or(|l| (half(l.0), half(l.1)) == (width, height));
                if !follows || width == 0 || height == 0 {
                    break;
                }
                if sheets.len() == images.len() {
                    sheets.push([width as f32, height as f32]);
                }
                if fits(width, height) {
                    image.push((width, height, data));
                } else if (width, height) == stored {
                    stored = (half(width), half(height));
                    used = used.map(|n| (n / 2.0).max(1.0));
                }
            }
            if image.is_empty() {
                return Err(Error::new("picture without pixels"));
            }
            images.push(image);
        }
        if images.is_empty() {
            return Err(Error::new("picture without images"));
        }
        let (nearest, clamp, animation) = (texture.nearest, texture.clamp, texture.animation);
        // Padding is in the stored pixels or not there at all.
        let (width, height, _) = images[0][0];
        let size = [width as f32, height as f32];
        let used = if (width, height) == stored { used } else { size };
        let depth = texture.depth;
        Ok(Prepared { format, depth, images, used, sheets, nearest, clamp, animation })
    }

    pub fn upload(self, device: &wgpu::Device, queue: &wgpu::Queue) -> Picture {
        let (width, height, _) = self.images[0][0];
        let levels = self.images[0].len() as u32;
        let volume = self.depth > 1;
        let views = self.images.iter().map(|image| {
            let (width, height, _) = image[0];
            let block = self.format.block_dimensions().0;
            let bytes = self.format.block_copy_size(None).unwrap_or(4);
            // Compressed pictures have to be made of whole blocks.
            let size = wgpu::Extent3d {
                width: width.next_multiple_of(block),
                height: height.next_multiple_of(block),
                depth_or_array_layers: self.depth,
            };
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size,
                mip_level_count: if volume { 1 } else { image.len() as u32 },
                sample_count: 1,
                dimension: if volume { TextureDimension::D3 } else { TextureDimension::D2 },
                format: self.format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let image = if volume { &image[..1] } else { &image[..] };
            for (level, (width, height, data)) in (0..).zip(image) {
                let (columns, rows) = (width.div_ceil(block), height.div_ceil(block));
                let needed = u64::from(columns * bytes) * u64::from(rows) * u64::from(self.depth);
                if (data.len() as u64) < needed {
                    continue;
                }
                let layout = wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(columns * bytes),
                    rows_per_image: Some(rows),
                };
                let to = wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                };
                let size = wgpu::Extent3d {
                    width: columns * block,
                    height: rows * block,
                    depth_or_array_layers: self.depth,
                };
                queue.write_texture(to, data, layout, size);
            }
            texture.create_view(&wgpu::TextureViewDescriptor::default())
        });
        Picture {
            views: views.collect(),
            size: [width as f32, height as f32, self.used[0], self.used[1]],
            sheets: self.sheets,
            levels,
            nearest: self.nearest,
            clamp: self.clamp,
            animation: self.animation,
        }
    }
}

fn content(format: Format, level: &crate::tex::Level) -> Content {
    crate::tex::content(format, level)
}

#[cfg(feature = "wgpu-compositor")]
use crate::renderer::TransitionKind;
use crate::renderer::{RasterAsset, RenderedFrame};
use std::env;
use std::sync::{Mutex, OnceLock};

#[cfg(feature = "wgpu-compositor")]
use std::borrow::Cow;
#[cfg(feature = "wgpu-compositor")]
use std::sync::mpsc;

#[cfg(feature = "wgpu-compositor")]
use pollster::block_on;
#[cfg(feature = "wgpu-compositor")]
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingResource, BindingType, BlendState, Buffer, BufferBindingType,
    BufferDescriptor, BufferUsages, Color, ColorTargetState, ColorWrites, CommandEncoderDescriptor,
    Device, DeviceDescriptor, Extent3d, Features, FilterMode, FragmentState, ImageCopyBuffer,
    ImageCopyTexture, ImageDataLayout, Instance, Limits, LoadOp, MultisampleState, Operations,
    Origin3d, PipelineCompilationOptions, PipelineLayoutDescriptor, PowerPreference,
    PrimitiveState, Queue, RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline,
    RenderPipelineDescriptor, RequestAdapterOptions, Sampler, SamplerBindingType,
    SamplerDescriptor, ShaderModuleDescriptor, ShaderSource, ShaderStages, StoreOp, Texture,
    TextureAspect, TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType,
    TextureUsages, TextureViewDescriptor, TextureViewDimension, VertexState,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompositorOutputBackend {
    SoftwareRaster,
    #[cfg(feature = "wgpu-compositor")]
    WgpuReadback,
}

#[derive(Debug, Clone)]
pub(crate) struct ComposedFrame {
    pub(crate) raster: RasterAsset,
    pub(crate) backend: CompositorOutputBackend,
}

pub(crate) fn compose_frame(
    frame: &RenderedFrame,
    dst_width: u32,
    dst_height: u32,
) -> Result<ComposedFrame, String> {
    let backend = compositor_backend()?;
    let mut backend = backend
        .lock()
        .map_err(|_| "Compositor backend lock was poisoned.".to_string())?;
    backend.compose_frame(frame, dst_width, dst_height)
}

fn compositor_backend() -> Result<&'static Mutex<CompositorBackend>, String> {
    static BACKEND: OnceLock<Result<Mutex<CompositorBackend>, String>> = OnceLock::new();

    BACKEND
        .get_or_init(|| CompositorBackend::new().map(Mutex::new))
        .as_ref()
        .map_err(Clone::clone)
}

enum CompositorBackend {
    Software,
    #[cfg(feature = "wgpu-compositor")]
    Wgpu(WgpuCompositor),
}

impl CompositorBackend {
    fn new() -> Result<Self, String> {
        match env::var("WALLTONE_COMPOSITOR")
            .unwrap_or_else(|_| "software".to_string())
            .as_str()
        {
            #[cfg(feature = "wgpu-compositor")]
            "wgpu" => Ok(Self::Wgpu(WgpuCompositor::new()?)),
            #[cfg(not(feature = "wgpu-compositor"))]
            "wgpu" => Err(
                "WALLTONE_COMPOSITOR=wgpu was requested but walltone-runtime was built without the wgpu-compositor feature."
                    .to_string(),
            ),
            _ => Ok(Self::Software),
        }
    }

    fn compose_frame(
        &mut self,
        frame: &RenderedFrame,
        dst_width: u32,
        dst_height: u32,
    ) -> Result<ComposedFrame, String> {
        match self {
            Self::Software => software::compose_frame(frame, dst_width, dst_height),
            #[cfg(feature = "wgpu-compositor")]
            Self::Wgpu(compositor) => compositor.compose_frame(frame, dst_width, dst_height),
        }
    }
}

mod software {
    use super::Rect;
    use super::{ComposedFrame, CompositorOutputBackend};
    use crate::renderer::{FrameEffect, RasterAsset, RenderedFrame, TransitionKind};

    pub(super) fn compose_frame(
        frame: &RenderedFrame,
        dst_width: u32,
        dst_height: u32,
    ) -> Result<ComposedFrame, String> {
        if dst_width == 0 || dst_height == 0 {
            return Err("Compositor target size must be non-zero.".to_string());
        }

        let src = &frame.raster;
        if src.width == 0 || src.height == 0 {
            return Err(format!(
                "Compositor source frame for output {} has invalid size.",
                frame.output_id
            ));
        }

        let layout = compute_layout(
            frame.scaling_mode.as_str(),
            src.width,
            src.height,
            dst_width,
            dst_height,
        );
        let mut raster = compose_single_raster(src, layout, dst_width, dst_height);

        if let Some(previous) = &frame.previous_raster {
            let previous_layout = compute_layout(
                frame.scaling_mode.as_str(),
                previous.width,
                previous.height,
                dst_width,
                dst_height,
            );
            let previous_raster =
                compose_single_raster(previous, previous_layout, dst_width, dst_height);
            apply_transition(
                &previous_raster,
                &mut raster,
                frame.transition_kind,
                frame.transition_progress.clamp(0.0, 1.0),
            );
        }

        apply_effects(&mut raster, &frame.effects);

        Ok(ComposedFrame {
            raster,
            backend: CompositorOutputBackend::SoftwareRaster,
        })
    }

    #[derive(Clone, Copy)]
    enum ComposeMode {
        Stretch,
        RectOnly,
        CenterCopy,
    }

    #[derive(Clone, Copy)]
    struct SoftwareLayout {
        mode: ComposeMode,
        dst_rect: Rect,
    }

    fn compose_single_raster(
        src: &RasterAsset,
        layout: SoftwareLayout,
        dst_width: u32,
        dst_height: u32,
    ) -> RasterAsset {
        let mut raster = RasterAsset {
            width: dst_width,
            height: dst_height,
            stride: dst_width as usize * 4,
            data: vec![0; dst_width as usize * dst_height as usize * 4],
        };

        match layout.mode {
            ComposeMode::Stretch => blit_scaled(src, &mut raster, layout.dst_rect),
            ComposeMode::RectOnly => blit_scaled(src, &mut raster, layout.dst_rect),
            ComposeMode::CenterCopy => copy_centered(src, &mut raster),
        }

        raster
    }

    fn compute_layout(
        scaling_mode: &str,
        src_width: u32,
        src_height: u32,
        dst_width: u32,
        dst_height: u32,
    ) -> SoftwareLayout {
        match scaling_mode {
            "stretch" => SoftwareLayout {
                mode: ComposeMode::Stretch,
                dst_rect: Rect {
                    x: 0,
                    y: 0,
                    width: dst_width,
                    height: dst_height,
                },
            },
            "fit" => {
                let scale = f32::min(
                    dst_width as f32 / src_width as f32,
                    dst_height as f32 / src_height as f32,
                );
                let width = ((src_width as f32 * scale).round() as u32).max(1);
                let height = ((src_height as f32 * scale).round() as u32).max(1);
                let x = (dst_width.saturating_sub(width)) / 2;
                let y = (dst_height.saturating_sub(height)) / 2;

                SoftwareLayout {
                    mode: ComposeMode::RectOnly,
                    dst_rect: Rect {
                        x,
                        y,
                        width,
                        height,
                    },
                }
            }
            "center" => SoftwareLayout {
                mode: ComposeMode::CenterCopy,
                dst_rect: Rect {
                    x: 0,
                    y: 0,
                    width: dst_width,
                    height: dst_height,
                },
            },
            "fill" => {
                let scale = f32::max(
                    dst_width as f32 / src_width as f32,
                    dst_height as f32 / src_height as f32,
                );
                let scaled_width = ((src_width as f32 * scale).round() as u32).max(dst_width);
                let scaled_height = ((src_height as f32 * scale).round() as u32).max(dst_height);
                let x = (dst_width.saturating_sub(scaled_width)) / 2;
                let y = (dst_height.saturating_sub(scaled_height)) / 2;

                SoftwareLayout {
                    mode: ComposeMode::RectOnly,
                    dst_rect: Rect {
                        x,
                        y,
                        width: scaled_width,
                        height: scaled_height,
                    },
                }
            }
            _ => compute_layout("fill", src_width, src_height, dst_width, dst_height),
        }
    }

    fn copy_centered(src: &RasterAsset, dst: &mut RasterAsset) {
        let dst_x = if src.width >= dst.width {
            0
        } else {
            (dst.width - src.width) / 2
        };
        let dst_y = if src.height >= dst.height {
            0
        } else {
            (dst.height - src.height) / 2
        };
        let src_x = if src.width > dst.width {
            (src.width - dst.width) / 2
        } else {
            0
        };
        let src_y = if src.height > dst.height {
            (src.height - dst.height) / 2
        } else {
            0
        };
        let copy_width = src.width.min(dst.width);
        let copy_height = src.height.min(dst.height);

        for row in 0..copy_height as usize {
            let src_offset = (src_y as usize + row) * src.stride + src_x as usize * 4;
            let dst_offset = (dst_y as usize + row) * dst.stride + dst_x as usize * 4;
            let row_bytes = copy_width as usize * 4;
            dst.data[dst_offset..dst_offset + row_bytes]
                .copy_from_slice(&src.data[src_offset..src_offset + row_bytes]);
        }
    }

    fn blit_scaled(src: &RasterAsset, dst: &mut RasterAsset, rect: Rect) {
        if rect.width == 0 || rect.height == 0 {
            return;
        }

        let start_x = rect.x.min(dst.width);
        let start_y = rect.y.min(dst.height);
        let end_x = rect.x.saturating_add(rect.width).min(dst.width);
        let end_y = rect.y.saturating_add(rect.height).min(dst.height);

        for dst_y in start_y..end_y {
            let local_y = dst_y.saturating_sub(rect.y);
            let src_y = local_y as usize * src.height as usize / rect.height as usize;

            for dst_x in start_x..end_x {
                let local_x = dst_x.saturating_sub(rect.x);
                let src_x = local_x as usize * src.width as usize / rect.width as usize;

                let src_offset = src_y * src.stride + src_x * 4;
                let dst_offset = dst_y as usize * dst.stride + dst_x as usize * 4;
                dst.data[dst_offset..dst_offset + 4]
                    .copy_from_slice(&src.data[src_offset..src_offset + 4]);
            }
        }
    }

    fn apply_transition(
        previous: &RasterAsset,
        current: &mut RasterAsset,
        kind: TransitionKind,
        progress: f32,
    ) {
        match kind {
            TransitionKind::Cut => {}
            TransitionKind::Fade => {
                let inverse = 1.0 - progress;
                for (current_px, previous_px) in current
                    .data
                    .chunks_exact_mut(4)
                    .zip(previous.data.chunks_exact(4))
                {
                    for channel in 0..4 {
                        let blended = previous_px[channel] as f32 * inverse
                            + current_px[channel] as f32 * progress;
                        current_px[channel] = blended.round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
            TransitionKind::WipeLeft | TransitionKind::WipeRight => {
                let width = current.width.max(1) as usize;
                for (index, current_px) in current.data.chunks_exact_mut(4).enumerate() {
                    let x = index % width;
                    let normalized_x = (x as f32 + 0.5) / width as f32;
                    let use_current = match kind {
                        TransitionKind::WipeLeft => normalized_x >= 1.0 - progress,
                        TransitionKind::WipeRight => normalized_x <= progress,
                        _ => true,
                    };

                    if !use_current {
                        let offset = index * 4;
                        current_px.copy_from_slice(&previous.data[offset..offset + 4]);
                    }
                }
            }
        }
    }

    fn apply_effects(raster: &mut RasterAsset, effects: &[FrameEffect]) {
        for effect in effects {
            match effect {
                FrameEffect::Dim { intensity } => {
                    apply_color_effect(raster, |rgb, _, _| {
                        let scale = 1.0 - intensity.clamp(0.0, 1.0);
                        [rgb[0] * scale, rgb[1] * scale, rgb[2] * scale]
                    });
                }
                FrameEffect::Grayscale { intensity } => {
                    apply_color_effect(raster, |rgb, _, _| {
                        let amount = intensity.clamp(0.0, 1.0);
                        let luminance = rgb[0] * 0.2126 + rgb[1] * 0.7152 + rgb[2] * 0.0722;
                        [
                            rgb[0] * (1.0 - amount) + luminance * amount,
                            rgb[1] * (1.0 - amount) + luminance * amount,
                            rgb[2] * (1.0 - amount) + luminance * amount,
                        ]
                    });
                }
                FrameEffect::Vignette { intensity } => {
                    apply_color_effect(raster, |rgb, normalized_distance, _| {
                        let strength = 1.0
                            - intensity.clamp(0.0, 1.0)
                                * normalized_distance.powf(1.75).clamp(0.0, 1.0);
                        [rgb[0] * strength, rgb[1] * strength, rgb[2] * strength]
                    });
                }
                FrameEffect::Sepia { intensity } => {
                    apply_color_effect(raster, |rgb, _, _| {
                        let amount = intensity.clamp(0.0, 1.0);
                        let sepia = [
                            (rgb[0] * 0.393 + rgb[1] * 0.769 + rgb[2] * 0.189).clamp(0.0, 1.0),
                            (rgb[0] * 0.349 + rgb[1] * 0.686 + rgb[2] * 0.168).clamp(0.0, 1.0),
                            (rgb[0] * 0.272 + rgb[1] * 0.534 + rgb[2] * 0.131).clamp(0.0, 1.0),
                        ];
                        [
                            rgb[0] * (1.0 - amount) + sepia[0] * amount,
                            rgb[1] * (1.0 - amount) + sepia[1] * amount,
                            rgb[2] * (1.0 - amount) + sepia[2] * amount,
                        ]
                    });
                }
                FrameEffect::Tint { intensity, color } => {
                    apply_color_effect(raster, |rgb, _, _| {
                        let amount = intensity.clamp(0.0, 1.0);
                        [
                            rgb[0] * (1.0 - amount) + color[0] * amount,
                            rgb[1] * (1.0 - amount) + color[1] * amount,
                            rgb[2] * (1.0 - amount) + color[2] * amount,
                        ]
                    });
                }
                FrameEffect::Blur { intensity, radius } => {
                    if *intensity > 0.0 && *radius >= 1.0 {
                        apply_box_blur(raster, intensity.clamp(0.0, 1.0), radius.round() as usize);
                    }
                }
            }
        }
    }

    fn apply_color_effect(
        raster: &mut RasterAsset,
        mut transform: impl FnMut([f32; 3], f32, [f32; 2]) -> [f32; 3],
    ) {
        let width = raster.width.max(1) as f32;
        let height = raster.height.max(1) as f32;
        let center_x = width * 0.5;
        let center_y = height * 0.5;
        let max_distance = (center_x * center_x + center_y * center_y).sqrt().max(1.0);

        for (index, pixel) in raster.data.chunks_exact_mut(4).enumerate() {
            let x = (index % raster.width as usize) as f32 + 0.5;
            let y = (index / raster.width as usize) as f32 + 0.5;
            let dx = x - center_x;
            let dy = y - center_y;
            let normalized_distance = (dx * dx + dy * dy).sqrt() / max_distance;
            let rgb = [
                pixel[0] as f32 / 255.0,
                pixel[1] as f32 / 255.0,
                pixel[2] as f32 / 255.0,
            ];
            let transformed = transform(rgb, normalized_distance, [x / width, y / height]);
            pixel[0] = (transformed[0].clamp(0.0, 1.0) * 255.0).round() as u8;
            pixel[1] = (transformed[1].clamp(0.0, 1.0) * 255.0).round() as u8;
            pixel[2] = (transformed[2].clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }

    fn apply_box_blur(raster: &mut RasterAsset, blur: f32, radius: usize) {
        if radius == 0 || raster.width == 0 || raster.height == 0 {
            return;
        }

        let original = raster.data.clone();
        let mut horizontal = original.clone();
        let width = raster.width as usize;
        let height = raster.height as usize;

        for y in 0..height {
            for x in 0..width {
                for channel in 0..4 {
                    let mut sum = 0u32;
                    let mut count = 0u32;
                    let start_x = x.saturating_sub(radius);
                    let end_x = (x + radius).min(width - 1);
                    for sample_x in start_x..=end_x {
                        sum += original[(y * width + sample_x) * 4 + channel] as u32;
                        count += 1;
                    }
                    horizontal[(y * width + x) * 4 + channel] = (sum / count) as u8;
                }
            }
        }

        let mut blurred = horizontal.clone();
        for y in 0..height {
            for x in 0..width {
                for channel in 0..4 {
                    let mut sum = 0u32;
                    let mut count = 0u32;
                    let start_y = y.saturating_sub(radius);
                    let end_y = (y + radius).min(height - 1);
                    for sample_y in start_y..=end_y {
                        sum += horizontal[(sample_y * width + x) * 4 + channel] as u32;
                        count += 1;
                    }
                    blurred[(y * width + x) * 4 + channel] = (sum / count) as u8;
                }
            }
        }

        for (dst, (base, blurred)) in raster
            .data
            .iter_mut()
            .zip(original.iter().zip(blurred.iter()))
        {
            let mixed = *base as f32 * (1.0 - blur) + *blurred as f32 * blur;
            *dst = mixed.round().clamp(0.0, 255.0) as u8;
        }
    }
}

#[cfg(feature = "wgpu-compositor")]
struct WgpuCompositor {
    device: Device,
    queue: Queue,
    sampler: Sampler,
    bind_group_layout: BindGroupLayout,
    pipeline: RenderPipeline,
}

#[cfg(feature = "wgpu-compositor")]
impl WgpuCompositor {
    fn new() -> Result<Self, String> {
        let (device, queue) = block_on(async {
            let instance = Instance::default();
            let adapter = instance
                .request_adapter(&RequestAdapterOptions {
                    power_preference: PowerPreference::HighPerformance,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                })
                .await
                .ok_or_else(|| "Failed to acquire a GPU adapter for the compositor.".to_string())?;

            adapter
                .request_device(
                    &DeviceDescriptor {
                        label: Some("walltone-runtime-wgpu-device"),
                        required_features: Features::empty(),
                        required_limits: Limits::downlevel_defaults(),
                    },
                    None,
                )
                .await
                .map_err(|error| format!("Failed to create wgpu device: {error}"))
        })?;

        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("walltone-runtime-compositor-sampler"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });

        let bind_group_layout = create_compositor_bind_group_layout(
            &device,
            "walltone-runtime-compositor-bind-group-layout",
        );

        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("walltone-runtime-compositor-shader"),
            source: ShaderSource::Wgsl(Cow::Borrowed(WGSL_COMPOSITOR_SHADER)),
        });

        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("walltone-runtime-compositor-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("walltone-runtime-compositor-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: VertexState {
                module: &shader,
                entry_point: "vs_main",
                buffers: &[],
                compilation_options: PipelineCompilationOptions::default(),
            },
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: "fs_main",
                targets: &[Some(ColorTargetState {
                    format: TextureFormat::Rgba8UnormSrgb,
                    blend: Some(BlendState::ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
                compilation_options: PipelineCompilationOptions::default(),
            }),
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            multiview: None,
        });

        Ok(Self {
            device,
            queue,
            sampler,
            bind_group_layout,
            pipeline,
        })
    }

    fn compose_frame(
        &mut self,
        frame: &RenderedFrame,
        dst_width: u32,
        dst_height: u32,
    ) -> Result<ComposedFrame, String> {
        if dst_width == 0 || dst_height == 0 {
            return Err("Compositor target size must be non-zero.".to_string());
        }

        let src = &frame.raster;
        let layout = compute_layout(
            frame.scaling_mode.as_str(),
            src.width,
            src.height,
            dst_width,
            dst_height,
        );
        let previous_layout = frame.previous_raster.as_ref().map(|previous| {
            compute_layout(
                frame.scaling_mode.as_str(),
                previous.width,
                previous.height,
                dst_width,
                dst_height,
            )
        });
        let uniform = base_pass_uniforms(
            layout,
            previous_layout,
            frame.transition_kind,
            frame.transition_progress,
        );

        let src_texture = create_texture(
            &self.device,
            src.width,
            src.height,
            TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
            "walltone-runtime-compositor-source",
        );
        self.queue.write_texture(
            ImageCopyTexture {
                texture: &src_texture,
                mip_level: 0,
                origin: Origin3d::ZERO,
                aspect: TextureAspect::All,
            },
            &src.data,
            ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(src.stride as u32),
                rows_per_image: Some(src.height),
            },
            Extent3d {
                width: src.width,
                height: src.height,
                depth_or_array_layers: 1,
            },
        );
        let previous_texture = frame.previous_raster.as_ref().map(|previous| {
            let texture = create_texture(
                &self.device,
                previous.width,
                previous.height,
                TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
                "walltone-runtime-compositor-previous",
            );
            self.queue.write_texture(
                ImageCopyTexture {
                    texture: &texture,
                    mip_level: 0,
                    origin: Origin3d::ZERO,
                    aspect: TextureAspect::All,
                },
                &previous.data,
                ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(previous.stride as u32),
                    rows_per_image: Some(previous.height),
                },
                Extent3d {
                    width: previous.width,
                    height: previous.height,
                    depth_or_array_layers: 1,
                },
            );
            texture
        });
        let fallback_previous = if previous_texture.is_none() {
            Some(create_solid_texture(
                &self.device,
                &self.queue,
                [0, 0, 0, 0],
                "walltone-runtime-compositor-empty-previous",
            ))
        } else {
            None
        };

        let base_texture = create_texture(
            &self.device,
            dst_width,
            dst_height,
            TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
            "walltone-runtime-compositor-base-output",
        );
        let src_view = src_texture.create_view(&TextureViewDescriptor::default());
        let previous_view = previous_texture
            .as_ref()
            .or(fallback_previous.as_ref())
            .expect("previous texture fallback always exists")
            .create_view(&TextureViewDescriptor::default());
        let empty_previous = create_solid_texture(
            &self.device,
            &self.queue,
            [0, 0, 0, 0],
            "walltone-runtime-compositor-empty-effect-previous",
        );
        let empty_previous_view = empty_previous.create_view(&TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("walltone-runtime-compositor-encoder"),
            });

        let base_view = base_texture.create_view(&TextureViewDescriptor::default());
        self.render_pass(
            &mut encoder,
            &base_view,
            &src_view,
            &previous_view,
            &uniform,
            "walltone-runtime-compositor-base-pass",
        );

        let mut effect_a: Option<Texture> = None;
        let mut effect_b: Option<Texture> = None;
        let mut latest_slot = 0u8;
        for (index, effect) in frame.effects.iter().enumerate() {
            let latest_view = match latest_slot {
                0 => base_texture.create_view(&TextureViewDescriptor::default()),
                1 => effect_a
                    .as_ref()
                    .expect("effect_a must exist when selected as latest slot")
                    .create_view(&TextureViewDescriptor::default()),
                2 => effect_b
                    .as_ref()
                    .expect("effect_b must exist when selected as latest slot")
                    .create_view(&TextureViewDescriptor::default()),
                _ => unreachable!(),
            };
            let target_texture = if index % 2 == 0 {
                effect_a.get_or_insert_with(|| {
                    create_texture(
                        &self.device,
                        dst_width,
                        dst_height,
                        TextureUsages::RENDER_ATTACHMENT
                            | TextureUsages::TEXTURE_BINDING
                            | TextureUsages::COPY_SRC,
                        "walltone-runtime-compositor-effect-a",
                    )
                })
            } else {
                effect_b.get_or_insert_with(|| {
                    create_texture(
                        &self.device,
                        dst_width,
                        dst_height,
                        TextureUsages::RENDER_ATTACHMENT
                            | TextureUsages::TEXTURE_BINDING
                            | TextureUsages::COPY_SRC,
                        "walltone-runtime-compositor-effect-b",
                    )
                })
            };
            let target_view = target_texture.create_view(&TextureViewDescriptor::default());
            let effect_uniforms = effect_pass_uniforms(effect, dst_width, dst_height);
            self.render_pass(
                &mut encoder,
                &target_view,
                &latest_view,
                &empty_previous_view,
                &effect_uniforms,
                "walltone-runtime-compositor-effect-pass",
            );
            latest_slot = if index % 2 == 0 { 1 } else { 2 };
        }

        let latest_texture = match latest_slot {
            0 => &base_texture,
            1 => effect_a
                .as_ref()
                .expect("effect_a must exist when selected as latest slot"),
            2 => effect_b
                .as_ref()
                .expect("effect_b must exist when selected as latest slot"),
            _ => unreachable!(),
        };
        let readback = self.readback_output(&mut encoder, latest_texture, dst_width, dst_height)?;
        self.queue.submit(Some(encoder.finish()));
        self.device.poll(wgpu::Maintain::Wait);

        let raster = readback_to_raster(readback, dst_width, dst_height)?;
        Ok(ComposedFrame {
            raster,
            backend: CompositorOutputBackend::WgpuReadback,
        })
    }

    fn render_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        src_view: &wgpu::TextureView,
        previous_view: &wgpu::TextureView,
        uniforms: &[f32; 32],
        label: &str,
    ) {
        let uniform_buffer = create_uniform_buffer(&self.device, uniforms);
        let bind_group = self.create_bind_group(src_view, previous_view, &uniform_buffer);
        let mut render_pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target_view,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::TRANSPARENT),
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, &bind_group, &[]);
        render_pass.draw(0..6, 0..1);
    }

    fn create_bind_group(
        &self,
        src_view: &wgpu::TextureView,
        previous_view: &wgpu::TextureView,
        uniform_buffer: &Buffer,
    ) -> BindGroup {
        self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("walltone-runtime-compositor-bind-group"),
            layout: &self.bind_group_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(src_view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(previous_view),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&self.sampler),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: uniform_buffer.as_entire_binding(),
                },
            ],
        })
    }

    fn readback_output(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &Texture,
        width: u32,
        height: u32,
    ) -> Result<Buffer, String> {
        let bytes_per_row = width * 4;
        let padded_bytes_per_row = align_to(bytes_per_row, wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer_size = padded_bytes_per_row as u64 * height as u64;

        let staging_buffer = self.device.create_buffer(&BufferDescriptor {
            label: Some("walltone-runtime-compositor-readback"),
            size: buffer_size,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        encoder.copy_texture_to_buffer(
            ImageCopyTexture {
                texture,
                mip_level: 0,
                origin: Origin3d::ZERO,
                aspect: TextureAspect::All,
            },
            ImageCopyBuffer {
                buffer: &staging_buffer,
                layout: ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        Ok(staging_buffer)
    }
}

#[cfg(feature = "wgpu-compositor")]
#[derive(Clone, Copy)]
pub(crate) struct Layout {
    dst_scale: [f32; 2],
    dst_offset: [f32; 2],
    uv_scale: [f32; 2],
    uv_offset: [f32; 2],
}

#[cfg(feature = "wgpu-compositor")]
pub(crate) fn compute_layout(
    scaling_mode: &str,
    src_width: u32,
    src_height: u32,
    dst_width: u32,
    dst_height: u32,
) -> Layout {
    let src_aspect = src_width as f32 / src_height as f32;
    let dst_aspect = dst_width as f32 / dst_height as f32;

    match scaling_mode {
        "stretch" => Layout {
            dst_scale: [1.0, 1.0],
            dst_offset: [0.0, 0.0],
            uv_scale: [1.0, 1.0],
            uv_offset: [0.0, 0.0],
        },
        "fit" => {
            let (width, height) = if src_aspect > dst_aspect {
                (1.0, dst_aspect / src_aspect)
            } else {
                (src_aspect / dst_aspect, 1.0)
            };
            Layout {
                dst_scale: [width, height],
                dst_offset: [(1.0 - width) * 0.5, (1.0 - height) * 0.5],
                uv_scale: [1.0, 1.0],
                uv_offset: [0.0, 0.0],
            }
        }
        "center" => {
            let dst_scale_x = f32::min(src_width as f32 / dst_width as f32, 1.0);
            let dst_scale_y = f32::min(src_height as f32 / dst_height as f32, 1.0);
            let uv_scale_x = if src_width > dst_width {
                dst_width as f32 / src_width as f32
            } else {
                1.0
            };
            let uv_scale_y = if src_height > dst_height {
                dst_height as f32 / src_height as f32
            } else {
                1.0
            };
            Layout {
                dst_scale: [dst_scale_x, dst_scale_y],
                dst_offset: [(1.0 - dst_scale_x) * 0.5, (1.0 - dst_scale_y) * 0.5],
                uv_scale: [uv_scale_x, uv_scale_y],
                uv_offset: [(1.0 - uv_scale_x) * 0.5, (1.0 - uv_scale_y) * 0.5],
            }
        }
        "fill" => {
            let (uv_scale_x, uv_scale_y) = if src_aspect > dst_aspect {
                (dst_aspect / src_aspect, 1.0)
            } else {
                (1.0, src_aspect / dst_aspect)
            };
            Layout {
                dst_scale: [1.0, 1.0],
                dst_offset: [0.0, 0.0],
                uv_scale: [uv_scale_x, uv_scale_y],
                uv_offset: [(1.0 - uv_scale_x) * 0.5, (1.0 - uv_scale_y) * 0.5],
            }
        }
        _ => compute_layout("fill", src_width, src_height, dst_width, dst_height),
    }
}

#[cfg(feature = "wgpu-compositor")]
pub(crate) fn layout_to_uniforms(layout: Layout) -> [f32; 8] {
    [
        layout.dst_scale[0],
        layout.dst_scale[1],
        layout.dst_offset[0],
        layout.dst_offset[1],
        layout.uv_scale[0],
        layout.uv_scale[1],
        layout.uv_offset[0],
        layout.uv_offset[1],
    ]
}

#[cfg(feature = "wgpu-compositor")]
pub(crate) fn identity_layout() -> Layout {
    Layout {
        dst_scale: [1.0, 1.0],
        dst_offset: [0.0, 0.0],
        uv_scale: [1.0, 1.0],
        uv_offset: [0.0, 0.0],
    }
}

#[cfg(feature = "wgpu-compositor")]
pub(crate) fn base_pass_uniforms(
    current: Layout,
    previous: Option<Layout>,
    transition_kind: TransitionKind,
    transition_progress: f32,
) -> [f32; 32] {
    let current = layout_to_uniforms(current);
    let previous_enabled = previous.is_some();
    let previous = previous.map(layout_to_uniforms).unwrap_or(current);

    [
        current[0],
        current[1],
        current[2],
        current[3],
        current[4],
        current[5],
        current[6],
        current[7],
        previous[0],
        previous[1],
        previous[2],
        previous[3],
        previous[4],
        previous[5],
        previous[6],
        previous[7],
        transition_progress.clamp(0.0, 1.0),
        if previous_enabled { 1.0 } else { 0.0 },
        0.0,
        match transition_kind {
            TransitionKind::Cut => 0.0,
            TransitionKind::Fade => 1.0,
            TransitionKind::WipeLeft => 2.0,
            TransitionKind::WipeRight => 3.0,
        },
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        1.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ]
}

#[cfg(feature = "wgpu-compositor")]
pub(crate) fn effect_pass_uniforms(
    effect: &crate::renderer::FrameEffect,
    output_width: u32,
    output_height: u32,
) -> [f32; 32] {
    let identity = layout_to_uniforms(identity_layout());
    let (effect_kind, intensity, params, color) = match effect {
        crate::renderer::FrameEffect::Dim { intensity } => (
            1.0,
            intensity.clamp(0.0, 1.0),
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        ),
        crate::renderer::FrameEffect::Grayscale { intensity } => (
            2.0,
            intensity.clamp(0.0, 1.0),
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        ),
        crate::renderer::FrameEffect::Vignette { intensity } => (
            3.0,
            intensity.clamp(0.0, 1.0),
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        ),
        crate::renderer::FrameEffect::Sepia { intensity } => (
            4.0,
            intensity.clamp(0.0, 1.0),
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        ),
        crate::renderer::FrameEffect::Tint { intensity, color } => (
            5.0,
            intensity.clamp(0.0, 1.0),
            [0.0, 0.0, 0.0],
            [
                color[0].clamp(0.0, 1.0),
                color[1].clamp(0.0, 1.0),
                color[2].clamp(0.0, 1.0),
            ],
        ),
        crate::renderer::FrameEffect::Blur { intensity, radius } => (
            6.0,
            intensity.clamp(0.0, 1.0),
            [
                radius.clamp(0.0, output_width.max(output_height) as f32),
                output_width.max(1) as f32,
                output_height.max(1) as f32,
            ],
            [1.0, 1.0, 1.0],
        ),
    };

    [
        identity[0],
        identity[1],
        identity[2],
        identity[3],
        identity[4],
        identity[5],
        identity[6],
        identity[7],
        identity[0],
        identity[1],
        identity[2],
        identity[3],
        identity[4],
        identity[5],
        identity[6],
        identity[7],
        1.0,
        0.0,
        1.0,
        effect_kind,
        intensity,
        params[0],
        params[1],
        params[2],
        color[0],
        color[1],
        color[2],
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
    ]
}

#[cfg(feature = "wgpu-compositor")]
pub(crate) fn create_compositor_bind_group_layout(device: &Device, label: &str) -> BindGroupLayout {
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[
            BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    multisampled: false,
                    view_dimension: TextureViewDimension::D2,
                    sample_type: TextureSampleType::Float { filterable: true },
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 1,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    multisampled: false,
                    view_dimension: TextureViewDimension::D2,
                    sample_type: TextureSampleType::Float { filterable: true },
                },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 2,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Sampler(SamplerBindingType::Filtering),
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 3,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    })
}

#[cfg(feature = "wgpu-compositor")]
pub(crate) fn create_texture(
    device: &Device,
    width: u32,
    height: u32,
    usage: TextureUsages,
    label: &str,
) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8UnormSrgb,
        usage,
        view_formats: &[],
    })
}

#[cfg(feature = "wgpu-compositor")]
pub(crate) fn create_uniform_buffer(device: &Device, uniforms: &[f32]) -> Buffer {
    let mut bytes = Vec::with_capacity(uniforms.len() * 4);
    for value in uniforms {
        bytes.extend_from_slice(&value.to_ne_bytes());
    }

    device
        .create_buffer(&BufferDescriptor {
            label: Some("walltone-runtime-compositor-uniform-buffer"),
            size: bytes.len() as u64,
            usage: BufferUsages::COPY_DST | BufferUsages::UNIFORM,
            mapped_at_creation: true,
        })
        .tap(|buffer| {
            buffer
                .slice(..)
                .get_mapped_range_mut()
                .copy_from_slice(&bytes);
            buffer.unmap();
        })
}

#[cfg(feature = "wgpu-compositor")]
pub(crate) fn create_solid_texture(
    device: &Device,
    queue: &Queue,
    rgba: [u8; 4],
    label: &str,
) -> Texture {
    let texture = create_texture(
        device,
        1,
        1,
        TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
        label,
    );
    queue.write_texture(
        ImageCopyTexture {
            texture: &texture,
            mip_level: 0,
            origin: Origin3d::ZERO,
            aspect: TextureAspect::All,
        },
        &rgba,
        ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    texture
}

#[cfg(feature = "wgpu-compositor")]
fn readback_to_raster(buffer: Buffer, width: u32, height: u32) -> Result<RasterAsset, String> {
    let padded_bytes_per_row = align_to(width * 4, wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) as usize;
    let slice = buffer.slice(..);
    let (tx, rx) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result.map_err(|error| format!("{error:?}")));
    });

    rx.recv()
        .map_err(|error| format!("Failed to receive GPU readback status: {error}"))??;

    let mapped = slice.get_mapped_range();
    let mut data = Vec::with_capacity(width as usize * height as usize * 4);
    let row_bytes = width as usize * 4;

    for row in 0..height as usize {
        let start = row * padded_bytes_per_row;
        let end = start + row_bytes;
        data.extend_from_slice(&mapped[start..end]);
    }

    drop(mapped);
    buffer.unmap();

    Ok(RasterAsset {
        width,
        height,
        stride: row_bytes,
        data,
    })
}

#[cfg(feature = "wgpu-compositor")]
fn align_to(value: u32, alignment: u32) -> u32 {
    value.div_ceil(alignment) * alignment
}

#[derive(Clone, Copy)]
struct Rect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

#[cfg(feature = "wgpu-compositor")]
trait Tap: Sized {
    fn tap(self, f: impl FnOnce(&Self)) -> Self;
}

#[cfg(feature = "wgpu-compositor")]
impl<T> Tap for T {
    fn tap(self, f: impl FnOnce(&Self)) -> Self {
        f(&self);
        self
    }
}

#[cfg(feature = "wgpu-compositor")]
pub(crate) const WGSL_COMPOSITOR_SHADER: &str = r#"
struct Uniforms {
  current_rect: vec4<f32>,
  current_uv: vec4<f32>,
  previous_rect: vec4<f32>,
  previous_uv: vec4<f32>,
  controls_a: vec4<f32>,
  controls_b: vec4<f32>,
  controls_c: vec4<f32>,
  controls_d: vec4<f32>,
}

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var previous_tex: texture_2d<f32>;
@group(0) @binding(2) var source_sampler: sampler;
@group(0) @binding(3) var<uniform> uniforms: Uniforms;

struct VertexOut {
  @builtin(position) position: vec4<f32>,
  @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOut {
  var positions = array<vec2<f32>, 6>(
    vec2<f32>(0.0, 0.0),
    vec2<f32>(1.0, 0.0),
    vec2<f32>(0.0, 1.0),
    vec2<f32>(0.0, 1.0),
    vec2<f32>(1.0, 0.0),
    vec2<f32>(1.0, 1.0),
  );

  let pos = positions[vertex_index];

  var out: VertexOut;
  out.position = vec4<f32>(
    pos.x * 2.0 - 1.0,
    1.0 - pos.y * 2.0,
    0.0,
    1.0,
  );
  out.uv = pos;
  return out;
}

fn sample_layer(
  tex: texture_2d<f32>,
  rect: vec4<f32>,
  uv_transform: vec4<f32>,
  pos: vec2<f32>,
) -> vec4<f32> {
  if rect.x <= 0.0 || rect.y <= 0.0 {
    return vec4<f32>(0.0, 0.0, 0.0, 0.0);
  }

  let rect_min = rect.zw;
  let rect_max = rect.zw + rect.xy;
  if pos.x < rect_min.x || pos.y < rect_min.y || pos.x > rect_max.x || pos.y > rect_max.y {
    return vec4<f32>(0.0, 0.0, 0.0, 0.0);
  }

  let local = (pos - rect_min) / rect.xy;
  let tex_uv = local * uv_transform.xy + uv_transform.zw;
  return textureSample(tex, source_sampler, tex_uv);
}

fn sample_fullscreen(tex: texture_2d<f32>, pos: vec2<f32>) -> vec4<f32> {
  return textureSample(tex, source_sampler, clamp(pos, vec2<f32>(0.0), vec2<f32>(1.0)));
}

fn composed_color_at(pos: vec2<f32>) -> vec4<f32> {
  let current = sample_layer(source_tex, uniforms.current_rect, uniforms.current_uv, pos);
  let previous = sample_layer(previous_tex, uniforms.previous_rect, uniforms.previous_uv, pos);
  if uniforms.controls_a.y < 0.5 {
    return current;
  }

  let transition_kind = i32(uniforms.controls_a.w + 0.5);
  let progress = clamp(uniforms.controls_a.x, 0.0, 1.0);

  if transition_kind == 2 {
    if pos.x >= 1.0 - progress {
      return current;
    }
    return previous;
  }

  if transition_kind == 3 {
    if pos.x <= progress {
      return current;
    }
    return previous;
  }

  let mix_amount = select(progress, 1.0, transition_kind == 0);
  return mix(previous, current, mix_amount);
}

fn apply_single_effect(base: vec4<f32>, pos: vec2<f32>) -> vec4<f32> {
  let effect_kind = i32(uniforms.controls_a.w + 0.5);
  let intensity = clamp(uniforms.controls_b.x, 0.0, 1.0);
  var rgb = base.rgb;

  if effect_kind == 1 {
    rgb = rgb * (1.0 - intensity);
    return vec4<f32>(rgb, base.a);
  }

  if effect_kind == 2 {
    let gray = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    rgb = mix(rgb, vec3<f32>(gray, gray, gray), intensity);
    return vec4<f32>(rgb, base.a);
  }

  if effect_kind == 3 {
    let centered = pos * 2.0 - vec2<f32>(1.0, 1.0);
    let vignette = 1.0 - intensity * clamp(pow(length(centered), 1.75), 0.0, 1.0);
    rgb = rgb * vignette;
    return vec4<f32>(rgb, base.a);
  }

  if effect_kind == 4 {
    let sepia = clamp(
      vec3<f32>(
        dot(rgb, vec3<f32>(0.393, 0.769, 0.189)),
        dot(rgb, vec3<f32>(0.349, 0.686, 0.168)),
        dot(rgb, vec3<f32>(0.272, 0.534, 0.131))
      ),
      vec3<f32>(0.0),
      vec3<f32>(1.0)
    );
    rgb = mix(rgb, sepia, intensity);
    return vec4<f32>(rgb, base.a);
  }

  if effect_kind == 5 {
    rgb = mix(rgb, uniforms.controls_c.xyz, intensity);
    return vec4<f32>(rgb, base.a);
  }

  if effect_kind == 6 {
    let radius_x = uniforms.controls_b.y / max(uniforms.controls_b.z, 1.0);
    let radius_y = uniforms.controls_b.y / max(uniforms.controls_b.w, 1.0);
    if radius_x <= 0.0 && radius_y <= 0.0 {
      return base;
    }
    let offset = vec2<f32>(radius_x, radius_y);
    let blurred =
      sample_fullscreen(source_tex, pos) +
      sample_fullscreen(source_tex, pos + vec2<f32>( offset.x, 0.0)) +
      sample_fullscreen(source_tex, pos + vec2<f32>(-offset.x, 0.0)) +
      sample_fullscreen(source_tex, pos + vec2<f32>(0.0,  offset.y)) +
      sample_fullscreen(source_tex, pos + vec2<f32>(0.0, -offset.y)) +
      sample_fullscreen(source_tex, pos + offset) +
      sample_fullscreen(source_tex, pos - offset) +
      sample_fullscreen(source_tex, pos + vec2<f32>( offset.x, -offset.y)) +
      sample_fullscreen(source_tex, pos + vec2<f32>(-offset.x,  offset.y));
    let averaged = blurred / 9.0;
    return mix(base, averaged, intensity);
  }

  return base;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
  if uniforms.controls_a.z < 0.5 {
    return composed_color_at(in.uv);
  }

  let base = sample_fullscreen(source_tex, in.uv);
  return apply_single_effect(base, in.uv);
}
"#;

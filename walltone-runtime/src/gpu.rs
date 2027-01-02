//! The renderer, shared by every platform.

use crate::layout::Rect;
use bytemuck::{Pod, Zeroable};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use walltone_protocol::{parse_color, Effect, Transition, TransitionKind};

/// Format of every intermediate texture. Colours stay gamma-encoded throughout,
/// which is how the rest of the desktop blends too.
/// Goes before every fragment shader.
const FULLSCREEN: &str = include_str!("shaders/fullscreen.wgsl");
const OFFSCREEN: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const MAX_EFFECTS: usize = 8;
const UNIFORM_SLOT: u32 = 512;
const UNIFORM_SLOTS: u32 = 64;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Pass {
    Layer,
    Blur,
    Transition,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct EffectUniform {
    kind: u32,
    amount: f32,
    _pad: [f32; 2],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LayerUniform {
    rect: [f32; 4],
    size: [f32; 2],
    format: u32,
    tile: u32,
    background: [f32; 4],
    yuv_to_rgb: [[f32; 4]; 3],
    rotation: u32,
    effect_count: u32,
    seed: f32,
    _pad: f32,
    effects: [EffectUniform; MAX_EFFECTS],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlurUniform {
    step: [f32; 2],
    size: [f32; 2],
    sigma: f32,
    _pad: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TransitionUniform {
    size: [f32; 2],
    origin: [f32; 2],
    direction: [f32; 2],
    progress: f32,
    seed: f32,
    kind: u32,
    _pad: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ShaderUniform {
    size: [f32; 2],
    time: f32,
    _pad: f32,
}

/// How the bytes of a picture are laid out.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PixelLayout {
    Rgba,
    /// Three planes with quarter-size chroma.
    Yuv420,
    /// Luma, then interleaved quarter-size chroma.
    Nv12,
}

pub struct Plane<'a> {
    pub data: &'a [u8],
    pub stride: u32,
}

/// A picture in GPU memory.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    layout: PixelLayout,
    planes: Vec<wgpu::Texture>,
    bind_group: wgpu::BindGroup,
    pub yuv_to_rgb: [[f32; 4]; 3],
    /// Quarter turns clockwise.
    pub rotation: u32,
}

impl Picture {
    pub fn matches(&self, width: u32, height: u32, layout: PixelLayout) -> bool {
        self.width == width && self.height == height && self.layout == layout
    }

    /// Size once turned upright.
    pub fn upright_size(&self) -> (u32, u32) {
        if self.rotation % 2 == 1 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
}

/// An intermediate texture that can be drawn to and sampled.
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

/// What to draw on one output, before any transition.
pub struct Placement<'a> {
    pub rect: Rect,
    pub tile: bool,
    pub background: [f32; 3],
    pub effects: &'a [Effect],
    /// Physical pixels per logical pixel, so blur looks the same everywhere.
    pub scale: f32,
    pub seed: f32,
}

pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    lost: Arc<AtomicBool>,
    sampler: wgpu::Sampler,
    uniforms: wgpu::Buffer,
    next_uniform: Cell<u32>,
    bind_layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    pipelines: RefCell<HashMap<(Pass, wgpu::TextureFormat), Rc<wgpu::RenderPipeline>>>,
    blank: wgpu::TextureView,
    /// Canvases waiting to be reused by the next frame of an animation.
    spare: RefCell<Vec<Canvas>>,
}

pub struct RawTarget {
    pub display: raw_window_handle::RawDisplayHandle,
    pub window: raw_window_handle::RawWindowHandle,
}

impl Gpu {
    /// Picks the GPU driving the desktop when `preferred_pci` names it, since
    /// presenting from another one means copying every frame between them.
    pub fn new(
        target: Option<&RawTarget>,
        preferred_pci: Option<&str>,
    ) -> Result<(Self, Option<wgpu::Surface<'static>>), String> {
        let wanted = std::env::var("WALLTONE_GPU").ok().map(|name| name.to_lowercase());
        let mut problems = Vec::new();
        // Loading OpenGL as well as the native API costs memory, so only fall
        // back to it when nothing else can present here.
        for backends in [wgpu::Backends::PRIMARY, wgpu::Backends::GL] {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends,
                ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
            });
            let surface = match target.map(|target| create_surface(&instance, target)).transpose() {
                Ok(surface) => surface,
                Err(error) => {
                    problems.push(error);
                    continue;
                }
            };
            let mut adapters: Vec<_> = pollster::block_on(instance.enumerate_adapters(backends))
                .into_iter()
                .filter(|a| surface.as_ref().is_none_or(|s| a.is_surface_supported(s)))
                .collect();
            adapters.sort_by_key(|adapter| {
                let info = adapter.get_info();
                let named = wanted.as_ref().is_some_and(|w| info.name.to_lowercase().contains(w));
                let drives_desktop = preferred_pci
                    .is_some_and(|pci| info.device_pci_bus_id.eq_ignore_ascii_case(pci));
                let kind = match info.device_type {
                    wgpu::DeviceType::IntegratedGpu => 0,
                    wgpu::DeviceType::DiscreteGpu => 1,
                    wgpu::DeviceType::VirtualGpu | wgpu::DeviceType::Other => 2,
                    wgpu::DeviceType::Cpu => 3,
                };
                (!named, !drives_desktop, kind)
            });
            for adapter in adapters {
                match Self::with_adapter(instance.clone(), adapter) {
                    Ok(gpu) => return Ok((gpu, surface)),
                    Err(error) => problems.push(error),
                }
            }
        }
        if problems.is_empty() {
            problems.push("no compatible graphics driver found".into());
        }
        Err(format!("Could not use the GPU: {}", problems.join("; ")))
    }

    fn with_adapter(instance: wgpu::Instance, adapter: wgpu::Adapter) -> Result<Self, String> {
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("walltone"),
            // Scenes need more than is certain to be there.
            required_features: walltone_scene::render::features(&adapter),
            required_limits: adapter.limits(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .map_err(|error| format!("{}: {error}", adapter.get_info().name))?;

        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            if reason != wgpu::DeviceLostReason::Destroyed {
                crate::log!("the GPU was lost: {message}");
                flag.store(true, Ordering::Relaxed);
            }
        });
        // The default handler panics, which would take every wallpaper down.
        device.on_uncaptured_error(Arc::new(|error: wgpu::Error| {
            crate::log!("GPU error: {error}");
        }));

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniforms"),
            size: u64::from(UNIFORM_SLOT * UNIFORM_SLOTS),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pictures"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_entry(2),
                texture_entry(3),
                texture_entry(4),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&bind_layout)],
            immediate_size: 0,
        });
        let blank = create_texture(&device, 1, 1, OFFSCREEN, wgpu::TextureUsages::TEXTURE_BINDING)
            .create_view(&Default::default());

        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            lost,
            sampler,
            uniforms,
            next_uniform: Cell::new(0),
            bind_layout,
            pipeline_layout,
            pipelines: RefCell::default(),
            blank,
            spare: RefCell::default(),
        })
    }

    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    pub fn name(&self) -> String {
        let info = self.adapter.get_info();
        format!("{} ({})", info.name, info.backend)
    }

    pub fn max_size(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    pub fn create_surface(&self, target: &RawTarget) -> Result<wgpu::Surface<'static>, String> {
        create_surface(&self.instance, target)
    }

    pub fn configure(
        &self,
        surface: &wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> Result<wgpu::TextureFormat, String> {
        let capabilities = surface.get_capabilities(&self.adapter);
        // An sRGB target would encode our already-encoded colours again.
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(|f| {
                matches!(f, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm)
            })
            .or_else(|| capabilities.formats.iter().copied().find(|f| f.remove_srgb_suffix() == *f))
            .or_else(|| capabilities.formats.first().copied())
            .ok_or("The desktop offered no usable surface format.")?;
        let alpha_mode = if capabilities.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            wgpu::CompositeAlphaMode::Auto
        };
        let max = self.max_size();
        surface.configure(
            &self.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format,
                color_space: Default::default(),
                width: width.clamp(1, max),
                height: height.clamp(1, max),
                present_mode: wgpu::PresentMode::Fifo,
                desired_maximum_frame_latency: 1,
                alpha_mode,
                view_formats: vec![],
            },
        );
        Ok(format)
    }

    // ---- pictures -------------------------------------------------------

    pub fn create_picture(&self, width: u32, height: u32, layout: PixelLayout) -> Picture {
        use wgpu::TextureFormat::{R8Unorm, Rg8Unorm};
        let chroma = (width.div_ceil(2), height.div_ceil(2));
        let planes = match layout {
            PixelLayout::Rgba => vec![(OFFSCREEN, (width, height))],
            PixelLayout::Yuv420 => {
                vec![(R8Unorm, (width, height)), (R8Unorm, chroma), (R8Unorm, chroma)]
            }
            PixelLayout::Nv12 => vec![(R8Unorm, (width, height)), (Rg8Unorm, chroma)],
        };
        let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        let planes: Vec<_> = planes
            .into_iter()
            .map(|(format, (w, h))| create_texture(&self.device, w, h, format, usage))
            .collect();
        let views: Vec<_> = planes.iter().map(|t| t.create_view(&Default::default())).collect();
        Picture {
            width,
            height,
            layout,
            bind_group: self.bind(&views.iter().collect::<Vec<_>>()),
            planes,
            yuv_to_rgb: [[0.0; 4]; 3],
            rotation: 0,
        }
    }

    pub fn upload(&self, picture: &Picture, planes: &[Plane]) {
        for (texture, plane) in picture.planes.iter().zip(planes) {
            self.queue.write_texture(
                texture.as_image_copy(),
                plane.data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(plane.stride),
                    rows_per_image: None,
                },
                texture.size(),
            );
        }
    }

    pub fn picture_from_rgba(&self, width: u32, height: u32, data: &[u8]) -> Picture {
        let picture = self.create_picture(width, height, PixelLayout::Rgba);
        self.upload(&picture, &[Plane { data, stride: width * 4 }]);
        picture
    }

    // ---- canvases -------------------------------------------------------

    pub fn canvas(&self, width: u32, height: u32) -> Canvas {
        let (width, height) = (width.max(1), height.max(1));
        let mut spare = self.spare.borrow_mut();
        if let Some(i) = spare.iter().position(|c| c.width == width && c.height == height) {
            return spare.swap_remove(i);
        }
        drop(spare);
        let texture = create_texture(
            &self.device,
            width,
            height,
            OFFSCREEN,
            wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC,
        );
        self.canvas_of(texture)
    }

    /// For a texture that something else draws to.
    pub fn canvas_of(&self, texture: wgpu::Texture) -> Canvas {
        let view = texture.create_view(&Default::default());
        let (width, height) = (texture.width(), texture.height());
        Canvas { width, height, bind_group: self.bind(&[&view]), texture, view }
    }

    pub fn recycle(&self, canvas: Canvas) {
        self.spare.borrow_mut().push(canvas);
    }

    /// Gives the memory back once nothing is animating.
    pub fn drop_spare_canvases(&self) {
        if !self.spare.borrow().is_empty() {
            self.spare.borrow_mut().clear();
            // Freeing happens when the device is next polled.
            self.queue.submit([]);
            let _ = self.device.poll(wgpu::PollType::Poll);
        }
    }

    pub fn encoder(&self) -> wgpu::CommandEncoder {
        self.device.create_command_encoder(&Default::default())
    }

    pub fn submit(&self, encoder: wgpu::CommandEncoder) {
        self.queue.submit([encoder.finish()]);
        // Writes are ordered with submissions, so the slots are free again.
        self.next_uniform.set(0);
    }

    // ---- drawing --------------------------------------------------------

    /// Places a picture on the target and applies its effects.
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        image: Image,
        placement: &Placement,
        target: Target,
    ) {
        let radius: f32 = placement
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Blur { radius } => Some(radius.clamp(0.0, 200.0) * placement.scale),
                _ => None,
            })
            .sum();
        if radius < 0.5 {
            self.draw_layer(encoder, image, placement, target);
            return;
        }

        // Blurring a smaller copy looks the same and is far cheaper.
        let shrink = (radius / 8.0).max(1.0).log2().floor().exp2();
        let small = |v: u32| ((v as f32 / shrink).ceil() as u32).max(1);
        let (width, height) = (small(target.width), small(target.height));
        let ratio = (width as f32 / target.width as f32, height as f32 / target.height as f32);
        let mut front = self.canvas(width, height);
        let mut back = self.canvas(width, height);
        let sharp = Placement {
            rect: Rect {
                x: placement.rect.x * ratio.0,
                y: placement.rect.y * ratio.1,
                width: placement.rect.width * ratio.0,
                height: placement.rect.height * ratio.1,
            },
            effects: &[],
            ..*placement
        };
        self.draw_layer(encoder, image, &sharp, front.target());
        for step in [[1.0 / width as f32, 0.0], [0.0, 1.0 / height as f32]] {
            let uniform = BlurUniform {
                step,
                size: [width as f32, height as f32],
                sigma: radius / shrink / 2.0,
                _pad: [0.0; 3],
            };
            self.run(encoder, Pass::Blur, &front.bind_group, &uniform, back.target());
            std::mem::swap(&mut front, &mut back);
        }
        let whole = Placement {
            rect: Rect { x: 0.0, y: 0.0, width: target.width as f32, height: target.height as f32 },
            tile: false,
            ..*placement
        };
        self.draw_layer(encoder, Image::Canvas(&front), &whole, target);
        self.recycle(front);
        self.recycle(back);
    }

    fn draw_layer(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        image: Image,
        placement: &Placement,
        target: Target,
    ) {
        let (source, picture) = match image {
            Image::Picture(picture) => (&picture.bind_group, Some(picture)),
            Image::Canvas(canvas) => (&canvas.bind_group, None),
        };
        let mut effects = [EffectUniform::zeroed(); MAX_EFFECTS];
        let mut effect_count = 0;
        for effect in placement.effects.iter().filter_map(effect_uniform).take(MAX_EFFECTS) {
            effects[effect_count] = effect;
            effect_count += 1;
        }
        let [r, g, b] = placement.background;
        let rect = placement.rect;
        let uniform = LayerUniform {
            rect: [rect.x, rect.y, rect.width, rect.height],
            size: [target.width as f32, target.height as f32],
            format: picture.map_or(0, |p| match p.layout {
                PixelLayout::Rgba => 0,
                PixelLayout::Yuv420 => 1,
                PixelLayout::Nv12 => 2,
            }),
            tile: placement.tile.into(),
            background: [r, g, b, 1.0],
            yuv_to_rgb: picture.map_or([[0.0; 4]; 3], |p| p.yuv_to_rgb),
            rotation: picture.map_or(0, |p| p.rotation),
            effect_count: effect_count as u32,
            seed: placement.seed,
            _pad: 0.0,
            effects,
        };
        self.run(encoder, Pass::Layer, source, &uniform, target);
    }

    /// `kind` must already be resolved to something other than `Random`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_transition(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        before: &Canvas,
        after: &Canvas,
        kind: TransitionKind,
        style: &Transition,
        progress: f32,
        seed: f32,
        target: Target,
    ) {
        let views = [&before.view, &after.view];
        let angle = style.angle.to_radians();
        let uniform = TransitionUniform {
            size: [target.width as f32, target.height as f32],
            origin: style.origin,
            direction: [angle.cos(), angle.sin()],
            progress,
            seed,
            kind: kind as u32,
            _pad: [0; 3],
        };
        self.run(encoder, Pass::Transition, &self.bind(&views), &uniform, target);
    }

    fn run<U: Pod>(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pass: Pass,
        source: &wgpu::BindGroup,
        uniform: &U,
        target: Target,
    ) {
        let offset = self.write_uniform(uniform);
        let pipeline = self.pipeline(pass, target.format);
        let mut render = begin(encoder, target.view);
        render.set_pipeline(&pipeline);
        render.set_bind_group(0, source, &[offset]);
        render.draw(0..3, 0..1);
    }

    fn write_uniform<U: Pod>(&self, uniform: &U) -> u32 {
        let bytes = bytemuck::bytes_of(uniform);
        debug_assert!(bytes.len() <= UNIFORM_SLOT as usize);
        let slot = self.next_uniform.get() % UNIFORM_SLOTS;
        self.next_uniform.set(slot + 1);
        let offset = slot * UNIFORM_SLOT;
        self.queue.write_buffer(&self.uniforms, offset.into(), bytes);
        offset
    }

    fn bind(&self, views: &[&wgpu::TextureView]) -> wgpu::BindGroup {
        let view = |i: usize| {
            wgpu::BindingResource::TextureView(views.get(i).copied().unwrap_or(&self.blank))
        };
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.uniforms,
                        offset: 0,
                        size: wgpu::BufferSize::new(UNIFORM_SLOT.into()),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry { binding: 2, resource: view(0) },
                wgpu::BindGroupEntry { binding: 3, resource: view(1) },
                wgpu::BindGroupEntry { binding: 4, resource: view(2) },
            ],
        })
    }

    fn pipeline(&self, pass: Pass, format: wgpu::TextureFormat) -> Rc<wgpu::RenderPipeline> {
        if let Some(pipeline) = self.pipelines.borrow().get(&(pass, format)) {
            return pipeline.clone();
        }
        let source = match pass {
            Pass::Layer => include_str!("shaders/layer.wgsl"),
            Pass::Blur => include_str!("shaders/blur.wgsl"),
            Pass::Transition => include_str!("shaders/transition.wgsl"),
        };
        let module = self.compile(&[source]);
        let pipeline = Rc::new(self.create_pipeline(&module, "fragment", format));
        self.pipelines.borrow_mut().insert((pass, format), pipeline.clone());
        pipeline
    }

    fn compile(&self, fragment: &[&str]) -> wgpu::ShaderModule {
        self.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl([&[FULLSCREEN], fragment].concat().concat().into()),
        })
    }

    fn create_pipeline(
        &self,
        module: &wgpu::ShaderModule,
        entry_point: &str,
        format: wgpu::TextureFormat,
    ) -> wgpu::RenderPipeline {
        self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&self.pipeline_layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some(entry_point),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    // ---- shader wallpapers ----------------------------------------------

    /// Compiles the body of a shader wallpaper, reporting mistakes in it.
    pub fn compile_wallpaper(&self, code: &str) -> Result<wgpu::RenderPipeline, String> {
        let wrapper = include_str!("shaders/user.wgsl");
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = self.compile(&[wrapper, code]);
        if let Some(error) = pollster::block_on(scope.pop()) {
            let info = pollster::block_on(module.get_compilation_info());
            let message = info
                .messages
                .iter()
                .find(|m| m.message_type == wgpu::CompilationMessageType::Error)
                .map_or_else(|| error.to_string(), |m| m.message.trim().to_string());
            // Count lines from the start of their file, not of our wrapper.
            let before = (FULLSCREEN.lines().count() + wrapper.lines().count()) as u32;
            let line = info
                .messages
                .iter()
                .find_map(|m| m.location)
                .and_then(|at| at.line_number.checked_sub(before))
                .filter(|line| *line > 0);
            let place = line.map(|line| format!(" (line {line})")).unwrap_or_default();
            return Err(format!("The shader does not compile{place}: {message}"));
        }
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipeline = self.create_pipeline(&module, "walltone_fragment", OFFSCREEN);
        match pollster::block_on(scope.pop()) {
            Some(error) => Err(format!("The shader cannot be used: {error}")),
            None => Ok(pipeline),
        }
    }

    /// Runs a shader wallpaper into a picture of its own.
    pub fn draw_wallpaper(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        time: f32,
        canvas: &Canvas,
    ) {
        let size = [canvas.width as f32, canvas.height as f32];
        let offset = self.write_uniform(&ShaderUniform { size, time, _pad: 0.0 });
        let blank = self.bind(&[]);
        let mut render = begin(encoder, &canvas.view);
        render.set_pipeline(pipeline);
        render.set_bind_group(0, &blank, &[offset]);
        render.draw(0..3, 0..1);
    }

    // ---- reading back ---------------------------------------------------

    pub fn read(&self, canvas: &Canvas) -> Result<Vec<u8>, String> {
        let row = canvas.width * 4;
        let padded = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(padded) * u64::from(canvas.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.encoder();
        encoder.copy_texture_to_buffer(
            canvas.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: None,
                },
            },
            canvas.texture.size(),
        );
        self.submit(encoder);
        let (tx, rx) = std::sync::mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| format!("Reading the picture back failed: {error}"))?;
        rx.recv()
            .map_err(|error| error.to_string())?
            .map_err(|error| format!("Reading the picture back failed: {error}"))?;
        let mapped = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|error| format!("Reading the picture back failed: {error}"))?;
        let mut pixels = Vec::with_capacity((row * canvas.height) as usize);
        for line in mapped.chunks_exact(padded as usize) {
            pixels.extend_from_slice(&line[..row as usize]);
        }
        Ok(pixels)
    }
}

/// Something to draw.
#[derive(Clone, Copy)]
pub enum Image<'a> {
    Picture(&'a Picture),
    Canvas(&'a Canvas),
}

/// Somewhere to draw.
#[derive(Clone, Copy)]
pub struct Target<'a> {
    pub view: &'a wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub width: u32,
    pub height: u32,
}

impl Canvas {
    pub fn target(&self) -> Target<'_> {
        Target { view: &self.view, format: OFFSCREEN, width: self.width, height: self.height }
    }
}

fn begin<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

fn create_surface(
    instance: &wgpu::Instance,
    target: &RawTarget,
) -> Result<wgpu::Surface<'static>, String> {
    // SAFETY: the engine drops every surface before asking the platform to
    // close the window it belongs to.
    unsafe {
        instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(target.display),
            raw_window_handle: target.window,
        })
    }
    .map_err(|error| format!("Could not draw to the desktop: {error}"))
}

fn create_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn effect_uniform(effect: &Effect) -> Option<EffectUniform> {
    let unit = |amount: &f32| amount.clamp(0.0, 1.0);
    let gain = |amount: &f32| amount.clamp(0.0, 4.0);
    let (kind, amount, color) = match effect {
        Effect::Blur { .. } => return None,
        Effect::Dim { amount } => (1, unit(amount), [0.0; 3]),
        Effect::Brightness { amount } => (2, gain(amount), [0.0; 3]),
        Effect::Contrast { amount } => (3, gain(amount), [0.0; 3]),
        Effect::Saturation { amount } => (4, gain(amount), [0.0; 3]),
        Effect::Sepia { amount } => (5, unit(amount), [0.0; 3]),
        Effect::Vignette { amount } => (6, unit(amount), [0.0; 3]),
        Effect::Tint { color, amount } => (7, unit(amount), parse_color(color)?),
        Effect::Grain { amount } => (8, unit(amount), [0.0; 3]),
    };
    let [r, g, b] = color;
    Some(EffectUniform { kind, amount, _pad: [0.0; 2], color: [r, g, b, 1.0] })
}

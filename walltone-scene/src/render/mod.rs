//! Draws scenes with the GPU.

mod mesh;
mod particles;
mod pass;
mod picture;
mod plan;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use glam::{Mat4, Vec2, Vec3, Vec4};
use rayon::prelude::*;
use wgpu::TextureFormat;

use crate::files::Files;
use crate::particles::Surroundings;
use crate::puppet::Puppet;
use crate::scene::{Object, Scene, Settings, numbers};
use crate::shader::Translator;
use crate::tex::Texture;
use crate::{Error, Result};
use mesh::{Bones, Mesh};
use particles::{Crowds, perspective};
use pass::{Bound, Kind, Round, Setup, Shape, Values, buffer, rectangle};
use picture::{Picture, Prepared};
pub use plan::Plan;
use plan::{BEHIND, Blend, Draw, PixelFormat, SCENE, Step, TargetId, View};

/// Size of the values that are the same for a whole frame.
const FRAME_BLOCK: u64 = 944;

/// From how far away a flat scene is seen.
const FAR: f32 = 1e5;

/// What the GPU has to offer for scenes.
pub fn features(adapter: &wgpu::Adapter) -> wgpu::Features {
    adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC
}

/// Room for expressions that are nested as deeply as a shader may have them.
const STACK: usize = 64 << 20;

/// What changes from frame to frame.
#[derive(Clone, Copy, Debug)]
pub struct Moment {
    /// Seconds since the scene started.
    pub time: f64,
    /// Seconds since the last frame.
    pub passed: f32,
    /// How much of the day is over, from 0 to 1.
    pub day: f32,
    /// Where the mouse is, from 0 to 1. The y axis points down.
    pub pointer: Option<Vec2>,
}

impl Moment {
    /// Without a mouse everything is as if it was in the middle.
    fn pointer(&self) -> Vec2 {
        self.pointer.unwrap_or(Vec2::splat(0.5))
    }
}

impl Default for Moment {
    fn default() -> Self {
        Moment { time: 0.0, passed: 0.0, day: 0.5, pointer: None }
    }
}

struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: [u32; 2],
}

struct Ready {
    round: Round,
    target: TargetId,
    view: View,
    layer: Option<usize>,
    color: Vec4,
    clear: bool,
    corners: wgpu::Buffer,
    /// What is drawn instead of a rectangle.
    mesh: Option<Mesh>,
    /// Sizes of the pictures by slot.
    pictures: [[f32; 4]; 10],
    levels: [u32; 10],
    /// The picture of slot 0, if it's an animation.
    animated: Option<Arc<Picture>>,
    particles: Option<plan::Particles>,
}

enum Action {
    Draw(Box<Ready>),
    Copy { from: TargetId, to: TargetId },
}

/// The mesh of a layer, if it has one.
fn puppet_of<'a>(scene: &'a Scene, layer: &plan::Placed) -> Option<&'a Puppet> {
    scene.objects[layer.object].layer.as_ref()?.puppet.as_deref()
}

fn lock(crowds: &Mutex<Crowds>) -> MutexGuard<'_, Crowds> {
    crowds.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    scene: Scene,
    layers: Vec<plan::Placed>,
    targets: Vec<Target>,
    actions: Vec<Action>,
    /// Shared by all sizes of a scene.
    crowds: Arc<Mutex<Crowds>>,
    frame: wgpu::Buffer,
    screen: Vec2,
    moves: bool,
    /// What couldn't be drawn, in words.
    pub problems: Vec<String>,
}

impl Renderer {
    /// Prepares a scene for pictures of some sizes, which can depend on the size of the scene.
    /// They share whatever they can. This can take a second, so it shouldn't be done where
    /// something else is waiting.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        files: &dyn Files,
        settings: &Settings,
        sizes: impl FnOnce(Vec2) -> Vec<[u32; 2]> + Send,
    ) -> Result<Vec<Self>> {
        let threads = rayon::ThreadPoolBuilder::new().stack_size(STACK).build();
        let threads = threads.map_err(|e| Error::new(e.to_string()))?;
        threads.install(|| {
            let full = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let renderers = Self::prepare(device, queue, files, settings, sizes);
            match pollster::block_on(full.pop()) {
                Some(_) => Err(Error::new("it needs more graphics memory than there is")),
                None => renderers,
            }
        })
    }

    fn prepare(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        files: &dyn Files,
        settings: &Settings,
        sizes: impl FnOnce(Vec2) -> Vec<[u32; 2]>,
    ) -> Result<Vec<Self>> {
        let mut scene = Scene::read(files, settings)?;
        let largest = device.limits().max_texture_dimension_2d;
        let size_of = |name: &str| {
            let file = files.read(&format!("materials/{name}.tex"))?;
            let texture = Texture::read(&file).ok()?;
            Some(match &texture.animation {
                Some(a) => Vec2::new(a.width as f32, a.height as f32),
                None => Vec2::new(texture.used_width as f32, texture.used_height as f32),
            })
        };
        let size = scene.size.unwrap_or_else(|| {
            // Without a size of its own, the scene is as large as its first layer.
            let screen = Vec2::new(1920.0, 1080.0);
            let plan = plan::plan(files, &scene, screen, largest, &size_of);
            plan.layers.first().map_or(screen, |layer| layer.size)
        });
        scene.size = Some(size);
        let mut builder = Builder {
            device,
            queue,
            files,
            scene: &scene,
            settings,
            translator: Translator::new(files),
            targets: Vec::new(),
            pictures: HashMap::new(),
            samplers: HashMap::new(),
            setups: HashMap::new(),
            blank: blank(device, queue),
            frame: frame(device),
            problems: Vec::new(),
        };
        let mut crowds = None;
        let renderer = |size: [u32; 2]| {
            let screen = Vec2::new(size[0].max(1) as f32, size[1].max(1) as f32);
            let plan = plan::plan(files, &scene, screen, largest, &size_of);
            let targets = plan.targets.iter().map(|t| target(device, t.size, gpu_format(t.format)));
            builder.targets = targets.collect();
            builder.frame = frame(device);
            builder.problems = plan.problems;
            let actions = builder.actions(&plan.steps, &plan.layers, largest);
            let moves = actions.iter().any(|action| match action {
                Action::Draw(ready) => {
                    let layer = ready.layer.filter(|_| ready.mesh.is_some());
                    let puppet = layer.and_then(|index| puppet_of(&scene, &plan.layers[index]));
                    ready.animated.is_some()
                        || ready.particles.is_some()
                        || ready.round.moves()
                        || puppet.is_some_and(Puppet::moves)
                }
                Action::Copy { .. } => false,
            });
            let new = || Arc::new(Mutex::new(Crowds::new(&scene, &plan.crowds)));
            let crowds = crowds.get_or_insert_with(new).clone();
            for action in &actions {
                if let Action::Draw(ready) = action
                    && let Some(about) = &ready.particles
                {
                    lock(&crowds).show(about.crowd, about.system, about.look);
                }
            }
            Renderer {
                crowds,
                device: device.clone(),
                queue: queue.clone(),
                layers: plan.layers,
                scene: scene.clone(),
                targets: std::mem::take(&mut builder.targets),
                actions,
                frame: builder.frame.clone(),
                screen,
                moves,
                problems: std::mem::take(&mut builder.problems),
            }
        };
        Ok(sizes(size).into_iter().map(renderer).collect())
    }

    /// How large the scene was made.
    pub fn scene_size(&self) -> Vec2 {
        self.scene.size.unwrap_or(self.screen)
    }

    /// How large the picture is.
    pub fn size(&self) -> [u32; 2] {
        self.targets[SCENE].size
    }

    /// Whether one frame can look different from another.
    pub fn moves(&self) -> bool {
        self.moves
    }

    /// The picture that [`Renderer::draw`] draws into.
    pub fn picture(&self) -> &wgpu::Texture {
        &self.targets[SCENE].texture
    }

    /// Bytes the pictures that are drawn into take.
    pub fn target_bytes(&self) -> u64 {
        let bytes = |t: &Target| {
            let pixel = t.texture.format().block_copy_size(None).unwrap_or(4);
            u64::from(t.size[0]) * u64::from(t.size[1]) * u64::from(pixel)
        };
        self.targets.iter().map(bytes).sum()
    }

    /// How many pixels one unit of the scene has.
    fn cover(&self) -> f32 {
        (self.screen / self.scene_size()).max_element() * self.scene.zoom
    }

    /// From the scene to the screen, which it covers completely.
    fn scene_matrix(&self) -> Mat4 {
        let (size, cover) = (self.scene_size(), self.cover());
        let scale = Vec2::splat(2.0 * cover) / self.screen;
        // Nearly flat, but not fully: shaders need the way back from the screen too.
        Mat4::from_translation(Vec3::Z / 2.0)
            * Mat4::from_scale(scale.extend(1e-6))
            * Mat4::from_translation(-(size / 2.0).extend(0.0))
    }

    /// Where the mouse is in the scene.
    fn mouse(&self, moment: &Moment) -> Option<Vec2> {
        let from_middle = moment.pointer? - 0.5;
        let way = Vec2::new(from_middle.x, -from_middle.y) * self.screen / self.cover();
        Some(self.scene_size() / 2.0 + way)
    }

    /// How far the mouse moves something that is at a place in the scene.
    fn parallax(&self, object: &Object, matrix: &Mat4, moment: &Moment) -> Mat4 {
        let Some(parallax) = self.scene.parallax else { return Mat4::IDENTITY };
        let size = self.scene_size();
        let pointer = moment.pointer();
        let pointer = Vec2::new(0.5 - pointer.x, pointer.y - 0.5);
        let origin = matrix.w_axis.truncate().truncate();
        let off = origin - size / 2.0 + pointer * size * parallax.mouse;
        let off = off * object.parallax_depth * parallax.amount;
        Mat4::from_translation(off.extend(0.0))
    }

    fn model(&self, layer: &plan::Placed, moment: &Moment) -> Mat4 {
        let object = &self.scene.objects[layer.object];
        let matrix = self.scene.matrix(object, moment.time);
        self.parallax(object, &matrix, moment) * matrix
    }

    /// Where an object with particles is. It may be flat, but there has to be a way back.
    fn place(&self, object: usize, time: f64) -> Mat4 {
        let mut matrix = self.scene.matrix(&self.scene.objects[object], time);
        if matrix.z_axis.truncate().length_squared() < 1e-12 {
            matrix.z_axis = Vec4::Z;
        }
        matrix
    }

    /// Draws one frame.
    pub fn draw(&mut self, moment: &Moment) {
        let crowds = self.crowds.clone();
        let mut crowds = lock(&crowds);
        let mouse = self.mouse(moment);
        let around = |object| Surroundings { object: self.place(object, moment.time), mouse };
        crowds.advance(moment.time, (&self.device, &self.queue), around);
        // The places of their objects, where the mouse moved them, and the same without the
        // objects.
        let crowd_places: Vec<_> = crowds
            .objects()
            .map(|index| {
                let place = self.place(index, moment.time);
                let moved = self.parallax(&self.scene.objects[index], &place, moment);
                [moved * place, moved]
            })
            .collect();
        self.queue.write_buffer(&self.frame, 0, &self.frame_values(moment));
        let scene = self.scene_matrix();
        let size = self.scene_size();
        let places: Vec<_> = self
            .layers
            .iter()
            .map(|layer| match layer.fullscreen {
                true => (Mat4::IDENTITY, Mat4::IDENTITY),
                false => {
                    let model = self.model(layer, moment);
                    (scene * model, model)
                }
            })
            .collect();
        let bones: Vec<_> = self
            .layers
            .iter()
            .map(|layer| Some(Bones::new(puppet_of(&self.scene, layer)?, moment.time)))
            .collect();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let clear = self.scene.clear;
        let mut load = HashSet::from([SCENE]);
        for action in &mut self.actions {
            let ready = match action {
                Action::Copy { from, to } => {
                    let [from, to] = [&self.targets[*from], &self.targets[*to]];
                    let size = wgpu::Extent3d {
                        width: from.size[0].min(to.size[0]),
                        height: from.size[1].min(to.size[1]),
                        depth_or_array_layers: 1,
                    };
                    if load.remove(&SCENE) {
                        clear_to(&mut encoder, &self.targets[SCENE].view, clear);
                    }
                    let (a, b) = (from.texture.as_image_copy(), to.texture.as_image_copy());
                    encoder.copy_texture_to_texture(a, b, size);
                    continue;
                }
                Action::Draw(ready) => ready,
            };
            let layer = ready.layer.map(|index| (&self.layers[index], places[index]));
            let corners = layer.map_or(Mat4::IDENTITY, |(layer, _)| layer.corners());
            let (mut place, mut model) = layer.map_or((Mat4::IDENTITY, Mat4::IDENTITY), |(_, p)| p);
            let mut eye = Vec3::Z;
            let mut extra = [Vec4::ZERO; 2];
            let mut particles = None;
            if let Some(about) = &ready.particles {
                particles = crowds.corners(about.crowd, about.system);
                if particles.is_none() {
                    continue;
                }
                let look = &about.look;
                model = crowd_places[about.crowd][usize::from(look.in_scene)];
                (place, eye) = match look.perspective {
                    true => (scene * perspective(size) * model, particles::eye(size)),
                    false => (scene * model, (size / 2.0).extend(FAR)),
                };
                extra = look.extra();
            }
            let shown = ready.animated.as_ref().and_then(|picture| {
                let frame = *picture.animation.as_ref()?.frame_at(moment.time)?;
                let size = Vec2::from(*picture.sheets.get(frame.image as usize)?);
                let sides = [Vec2::from(frame.across) / size, Vec2::from(frame.down) / size];
                let sides = sides[0].extend(sides[1].x).extend(sides[1].y);
                Some((frame.image as usize, Vec2::from(frame.origin) / size, sides))
            });
            let (image, origin, sides) =
                shown.unwrap_or((0, Vec2::ZERO, Vec4::new(1.0, 0.0, 0.0, 1.0)));
            if ready.mesh.is_some()
                && let Some(bones) = ready.layer.and_then(|index| bones[index].as_ref())
            {
                ready.round.move_bones(bones);
            }
            ready.round.update(
                &self.queue,
                &Values {
                    view: match ready.view {
                        View::Fill => Mat4::IDENTITY,
                        View::Place | View::Particles => place,
                    },
                    place,
                    model,
                    corners: place * corners,
                    scene,
                    color: ready.color,
                    frame: (origin, sides),
                    pictures: ready.pictures,
                    levels: ready.levels,
                    screen: self.screen,
                    pointer: moment.pointer(),
                    ambient: self.scene.ambient,
                    skylight: self.scene.skylight,
                    frame_time: moment.passed,
                    eye,
                    extra,
                },
            );
            let view = &self.targets[ready.target].view;
            let load = match ready.target {
                SCENE if load.remove(&SCENE) => wgpu::LoadOp::Clear(color(clear, 1.0)),
                _ if ready.clear => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                _ => wgpu::LoadOp::Load,
            };
            let mut pass = begin(&mut encoder, view, load);
            match particles {
                Some(corners) => {
                    ready.round.set(&mut pass, 0);
                    corners.draw(&mut pass);
                }
                None => match &ready.mesh {
                    Some(mesh) => {
                        ready.round.set(&mut pass, image);
                        mesh.draw(&mut pass);
                    }
                    None => ready.round.draw(&mut pass, &ready.corners, image),
                },
            }
        }
        if load.contains(&SCENE) {
            clear_to(&mut encoder, &self.targets[SCENE].view, clear);
        }
        self.queue.submit([encoder.finish()]);
    }

    fn frame_values(&self, moment: &Moment) -> Vec<u8> {
        let texel = Vec2::ONE / self.screen;
        let pointer = moment.pointer();
        let mut values = vec![moment.time as f32, moment.day];
        for v in [pointer, pointer, texel, texel / 2.0] {
            values.extend(v.to_array());
        }
        values.resize(FRAME_BLOCK as usize / 4, 0.0);
        values.iter().flat_map(|n| n.to_le_bytes()).collect()
    }
}

fn color(c: Vec3, alpha: f64) -> wgpu::Color {
    wgpu::Color { r: c.x.into(), g: c.y.into(), b: c.z.into(), a: alpha }
}

fn begin<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    })
}

fn clear_to(encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, clear: Vec3) {
    begin(encoder, view, wgpu::LoadOp::Clear(color(clear, 1.0)));
}

fn gpu_format(format: PixelFormat) -> TextureFormat {
    match format {
        PixelFormat::Rgba8 => TextureFormat::Rgba8Unorm,
        PixelFormat::Rg8 => TextureFormat::Rg8Unorm,
        PixelFormat::R8 => TextureFormat::R8Unorm,
        PixelFormat::Rgba16Float => TextureFormat::Rgba16Float,
        PixelFormat::Rg16Float => TextureFormat::Rg16Float,
        PixelFormat::R16Float => TextureFormat::R16Float,
    }
}

fn target(device: &wgpu::Device, size: [u32; 2], format: TextureFormat) -> Target {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Target { texture, view, size }
}

/// Room for the values that are the same for a whole frame.
fn frame(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: FRAME_BLOCK,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// What a shader sees in a slot without a picture: nothing, in two and in three dimensions.
fn blank(device: &wgpu::Device, queue: &wgpu::Queue) -> [wgpu::TextureView; 2] {
    [wgpu::TextureDimension::D2, wgpu::TextureDimension::D3].map(|dimension| {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d::default(),
            mip_level_count: 1,
            sample_count: 1,
            dimension,
            format: TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        };
        let size = wgpu::Extent3d::default();
        queue.write_texture(texture.as_image_copy(), &[0; 4], layout, size);
        texture.create_view(&wgpu::TextureViewDescriptor::default())
    })
}

/// A picture a shader reads.
#[derive(Clone)]
enum Source {
    Target(TargetId),
    File(Arc<Picture>),
}

struct Builder<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    files: &'a dyn Files,
    scene: &'a Scene,
    settings: &'a Settings,
    translator: Translator<'a>,
    targets: Vec<Target>,
    pictures: HashMap<String, Option<Arc<Picture>>>,
    samplers: HashMap<(bool, bool), wgpu::Sampler>,
    setups: HashMap<Kind, Arc<Setup>>,
    blank: [wgpu::TextureView; 2],
    frame: wgpu::Buffer,
    problems: Vec<String>,
}

impl Builder<'_> {
    fn actions(&mut self, steps: &[Step], layers: &[plan::Placed], largest: u32) -> Vec<Action> {
        let draws: Vec<&Draw> = steps
            .iter()
            .filter_map(|step| match step {
                Step::Draw(draw) => Some(&**draw),
                _ => None,
            })
            .collect();
        let requests: Vec<_> = draws.iter().map(|d| d.pass.request(&self.translator)).collect();
        let shaders = self.translator.load_all(&requests);

        // Pictures that might be needed, unpacked on all processors.
        let mut names: HashSet<&str> = HashSet::new();
        for (draw, shader) in draws.iter().zip(&shaders) {
            names.extend(draw.pass.textures.values().map(String::as_str));
            if let Ok(shader) = shader {
                let samplers = [&shader.vertex_params.samplers, &shader.fragment_params.samplers];
                let defaults = samplers.into_iter().flatten();
                names.extend(defaults.filter_map(|s| s.default_texture.as_deref()));
            }
        }
        names.retain(|name| {
            let is_file = !name.starts_with("_rt_") && !name.starts_with("_alias_");
            !name.is_empty() && is_file && !self.pictures.contains_key(*name)
        });
        let names: Vec<&str> = names.into_iter().collect();
        for names in names.chunks(rayon::current_num_threads() * 2) {
            let prepare = |name: &&str| {
                let file = self.files.read(&format!("materials/{name}.tex"));
                let file = file.ok_or_else(|| Error::new("missing"));
                (name.to_string(), file.and_then(|file| Prepared::read(&file, largest)))
            };
            let prepared: Vec<_> = names.par_iter().map(prepare).collect();
            for (name, prepared) in prepared {
                let picture = match prepared {
                    Ok(prepared) => Some(Arc::new(prepared.upload(self.device, self.queue))),
                    Err(e) => {
                        self.problems.push(format!("picture {name}: {e}"));
                        None
                    }
                };
                self.pictures.insert(name, picture);
            }
            // Sends them off now, so that the copies waiting for the GPU don't pile up.
            self.queue.submit([]);
        }

        let mut actions = Vec::new();
        let mut behind_is_old = true;
        let mut shaders = shaders.into_iter();
        for step in steps {
            let draw = match step {
                Step::Copy { from, to } => {
                    actions.push(Action::Copy { from: *from, to: *to });
                    continue;
                }
                Step::Swap(a, b) => {
                    let spare = self.spare(*a);
                    for (from, to) in [(*a, spare), (*b, *a), (spare, *b)] {
                        actions.push(Action::Copy { from, to });
                    }
                    continue;
                }
                Step::Draw(draw) => draw,
            };
            let shader = match shaders.next() {
                Some(Ok(shader)) => shader,
                Some(Err(e)) => {
                    let e: String = e.to_string().chars().take(300).collect();
                    self.problems.push(format!("shader {}: {e}", draw.pass.shader));
                    continue;
                }
                None => break,
            };
            let mut sources = self.sources(draw, &shader);
            let reads = |sources: &[(u32, Option<Source>)], id| {
                sources.iter().any(|(_, s)| matches!(s, Some(Source::Target(t)) if *t == id))
            };
            if reads(&sources, BEHIND) && behind_is_old {
                actions.push(Action::Copy { from: SCENE, to: BEHIND });
                behind_is_old = false;
            }
            if draw.target == SCENE {
                behind_is_old = true;
            }
            // A picture can't be read while it's drawn into.
            if reads(&sources, draw.target) {
                let copy = match draw.target {
                    SCENE => BEHIND,
                    id => self.spare(id),
                };
                actions.push(Action::Copy { from: draw.target, to: copy });
                for (_, source) in &mut sources {
                    if matches!(source, Some(Source::Target(t)) if *t == draw.target) {
                        *source = Some(Source::Target(copy));
                    }
                }
            }
            // A shader the GPU refuses only costs its own layer.
            let errors = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let ready = self.ready(draw, &shader, &sources, layers);
            match pollster::block_on(errors.pop()) {
                Some(e) => {
                    let e: String = e.to_string().chars().take(300).collect();
                    self.problems.push(format!("shader {}: {e}", draw.pass.shader));
                }
                None => actions.push(Action::Draw(Box::new(ready))),
            }
        }
        actions
    }

    fn spare(&mut self, like: TargetId) -> TargetId {
        let size = self.targets[like].size;
        let format = self.targets[like].texture.format();
        self.targets.push(target(self.device, size, format));
        self.targets.len() - 1
    }

    /// The pictures for each slot the shader reads.
    fn sources(
        &mut self,
        draw: &Draw,
        shader: &crate::shader::PassShader,
    ) -> Vec<(u32, Option<Source>)> {
        let samplers = [&shader.fragment_params.samplers, &shader.vertex_params.samplers];
        let standard = |slot| {
            let mut samplers = samplers.iter().copied().flatten();
            samplers.find_map(|s| s.default_texture.clone().filter(|_| s.slot == Some(slot)))
        };
        let slots = shader.reflection().textures.iter().map(|t| t.unit);
        slots
            .map(|slot| {
                let previous = || draw.previous.filter(|_| slot == 0).map(Source::Target);
                let bound = draw.inputs.get(&slot).and_then(|name| self.find(draw, name));
                let own = || draw.pass.textures.get(&slot).and_then(|name| self.find(draw, name));
                let standard = || standard(slot).and_then(|name| self.find(draw, &name));
                (slot, bound.or_else(own).or_else(previous).or_else(standard))
            })
            .collect()
    }

    fn find(&self, draw: &Draw, name: &str) -> Option<Source> {
        if name == "previous" {
            return draw.previous.map(Source::Target);
        }
        if let Some(&id) = draw.names.get(name) {
            return Some(Source::Target(id));
        }
        match name {
            "_rt_FullFrameBuffer" | "_rt_MipMappedFrameBuffer" => Some(Source::Target(BEHIND)),
            _ => self.pictures.get(name)?.clone().map(Source::File),
        }
    }

    fn sampler(&mut self, nearest: bool, clamp: bool) -> wgpu::Sampler {
        let make = || {
            use wgpu::{AddressMode, FilterMode, MipmapFilterMode};
            let edge = if clamp { AddressMode::ClampToEdge } else { AddressMode::Repeat };
            let filter = if nearest { FilterMode::Nearest } else { FilterMode::Linear };
            let mipmap = if nearest { MipmapFilterMode::Nearest } else { MipmapFilterMode::Linear };
            self.device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: edge,
                address_mode_v: edge,
                address_mode_w: edge,
                mag_filter: filter,
                min_filter: filter,
                mipmap_filter: mipmap,
                // Same strength as Wallpaper Engine: without it, thin patterns flicker.
                anisotropy_clamp: if nearest { 1 } else { 8 },
                ..Default::default()
            })
        };
        self.samplers.entry((nearest, clamp)).or_insert_with(make).clone()
    }

    fn ready(
        &mut self,
        draw: &Draw,
        shader: &crate::shader::PassShader,
        sources: &[(u32, Option<Source>)],
        layers: &[plan::Placed],
    ) -> Ready {
        let kind = Kind {
            program: Arc::as_ptr(&shader.program) as usize,
            format: self.targets[draw.target].texture.format(),
            blend: draw.blend,
            keep_alpha: draw.target == SCENE,
            shape: match &draw.particles {
                None if draw.mesh => Shape::Mesh,
                None => Shape::Rectangle,
                Some(about) if about.look.is_ribbon() => Shape::Ribbon,
                Some(_) => Shape::Particles,
            },
        };
        let device = self.device;
        let setup = self.setups.entry(kind);
        let setup = setup.or_insert_with(|| Arc::new(Setup::new(device, shader, kind))).clone();

        let mut sizes = [[1.0; 4]; 10];
        let mut levels = [1; 10];
        let mut animated = None;
        let mut images = 1;
        let mut used = Vec2::ONE;
        for (slot, source) in sources {
            let Some(size) = sizes.get_mut(*slot as usize) else { continue };
            match source {
                Some(Source::Target(id)) => {
                    let [width, height] = self.targets[*id].size.map(|n| n as f32);
                    *size = [width, height, width, height];
                }
                Some(Source::File(picture)) => {
                    *size = picture.size;
                    levels[*slot as usize] = picture.levels;
                    if draw.particles.is_some() {
                        // They show frames in their own way.
                    } else if *slot == 0 && picture.animation.is_some() {
                        animated = Some(picture.clone());
                        images = picture.views.len();
                    } else if *slot == 0 && draw.previous.is_none() {
                        let [width, height, w, h] = picture.size;
                        used = Vec2::new(w / width, h / height);
                    }
                }
                None => {}
            }
        }
        let reflection = shader.reflection();
        let volume = |slot: u32| {
            let binding = reflection.textures.iter().find(|t| t.unit == slot);
            binding.is_some_and(|t| pass::is_volume(shader, t.texture_binding))
        };
        let sets: Vec<Vec<_>> = (0..images)
            .map(|image| {
                let bound = sources.iter().map(|(slot, source)| {
                    let (view, nearest, clamp) = match source {
                        Some(Source::Target(id)) => (self.targets[*id].view.clone(), false, true),
                        Some(Source::File(p)) => {
                            let view = p.views.get(image).unwrap_or(&p.views[0]);
                            (view.clone(), p.nearest, p.clamp)
                        }
                        None => (self.blank[usize::from(volume(*slot))].clone(), false, true),
                    };
                    (*slot, Bound { view, sampler: self.sampler(nearest, clamp) })
                });
                bound.collect()
            })
            .collect();
        let constants: Vec<_> = draw
            .pass
            .constants
            .iter()
            .map(|(key, value)| (key.clone(), numbers(&self.settings.resolve(value))))
            .collect();
        let round = Round::new(self.device, shader, &setup, &self.frame, &constants, &sets);
        // Some shaders take positions as they are, so those that fill a picture go from -1 to 1.
        let corners = match draw.layer.map(|index| &layers[index]) {
            Some(layer) if draw.view == View::Place => layer.corners(),
            _ => Mat4::IDENTITY,
        };
        // Wallpaper Engine leaves out a sliver at the edges, so that nothing bleeds in.
        let padded = draw.layer.is_some_and(|i| !layers[i].no_padding && !layers[i].fullscreen);
        let inset = match draw.view {
            View::Place if padded => 0.15 / Vec2::new(sizes[0][0], sizes[0][1]),
            _ => Vec2::ZERO,
        };
        let corners = rectangle(corners, [inset, used - inset]);
        let mesh = draw.layer.filter(|_| draw.mesh).and_then(|index| {
            let layer = &layers[index];
            let middle = -layer.anchor * layer.size;
            let puppet = puppet_of(self.scene, layer)?;
            Some(Mesh::new(self.device, self.queue, puppet, middle, used))
        });
        Ready {
            round,
            target: draw.target,
            view: draw.view,
            layer: draw.layer,
            color: draw.color,
            clear: draw.clear || (draw.target != SCENE && draw.blend != Blend::Replace),
            corners: buffer(self.device, self.queue, &corners, wgpu::BufferUsages::VERTEX),
            mesh,
            pictures: sizes,
            levels,
            animated,
            particles: draw.particles,
        }
    }
}

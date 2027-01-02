//! One round of drawing on the GPU: a shader, its values and its pictures.

use std::num::NonZeroU64;

use glam::{Mat3, Mat4, Vec2, Vec4};
use wgpu::{ShaderStages, TextureFormat};

use super::mesh::{self, Bones};
use super::particles;
use super::plan::Blend;
use crate::shader::{
    ConstantValue, FRAME_BLOCK_BINDING, PassShader, ScalarKind, UniformMember, UniformType,
};

/// Corners of a rectangle: position, place in the picture, colour, and zeros for everything else
/// a shader may ask for.
pub const CORNER: u64 = 13 * 4;
const CORNERS: [[f32; 2]; 4] = [[-1.0, 1.0], [1.0, 1.0], [-1.0, -1.0], [1.0, -1.0]];

/// A rectangle whose corners are at -1 and 1 before `matrix` moves them, and that shows the part
/// of the picture between two of its points.
pub fn rectangle(matrix: Mat4, [from, to]: [Vec2; 2]) -> Vec<u8> {
    let mut out = Vec::new();
    for [x, y] in CORNERS {
        let position = matrix.transform_point3(glam::vec3(x, y, 0.0));
        let place = from + Vec2::new(x + 1.0, 1.0 - y) / 2.0 * (to - from);
        out.extend(position.to_array());
        out.extend(place.to_array());
        out.extend([1.0; 4]);
        out.extend([0.0; 4]);
    }
    out.iter().flat_map(|n: &f32| n.to_le_bytes()).collect()
}

/// Everything about a round that shaders can ask for, apart from what is the same for all.
#[derive(Clone, Copy, Debug)]
pub struct Values {
    /// Positions to the picture that is drawn into.
    pub view: Mat4,
    /// Positions to the screen, whatever is drawn into.
    pub place: Mat4,
    /// Positions to the scene.
    pub model: Mat4,
    /// The layer's corners, -1 to 1, to the screen.
    pub corners: Mat4,
    /// The scene to the screen.
    pub scene: Mat4,
    pub color: Vec4,
    /// Where the animation frame is in the picture: origin, then its sides.
    pub frame: (Vec2, Vec4),
    pub pictures: [[f32; 4]; 10],
    pub levels: [u32; 10],
    pub screen: Vec2,
    pub pointer: Vec2,
    pub ambient: glam::Vec3,
    pub skylight: glam::Vec3,
    pub frame_time: f32,
    /// Where it's seen from.
    pub eye: glam::Vec3,
    /// Extra values for particles.
    pub extra: [Vec4; 2],
}

enum Value {
    Number(f32),
    List([f32; 4]),
    Matrix(Mat4),
}

impl Values {
    fn get(&self, name: &str) -> Option<Value> {
        use Value::*;
        let vec4 = |v: Vec4| List(v.to_array());
        let vec3 = |v: glam::Vec3| List(v.extend(0.0).to_array());
        if let Some(rest) = name.strip_prefix("g_Texture")
            && let Some(slot) = rest.bytes().next().filter(u8::is_ascii_digit)
        {
            let slot = usize::from(slot - b'0');
            let [width, height, ..] = self.pictures[slot];
            return Some(match &rest[1..] {
                "Resolution" => List(self.pictures[slot]),
                "Texel" => List([1.0 / width, 1.0 / height, width, height]),
                "Rotation" => vec4(self.frame.1),
                "Translation" => vec4(self.frame.0.extend(0.0).extend(0.0)),
                "MipMapInfo" => Number(self.levels[slot].saturating_sub(1) as f32),
                _ => return None,
            });
        }
        Some(match name {
            "g_ModelViewProjectionMatrix" => Matrix(self.view),
            "g_ModelViewProjectionMatrixInverse" => Matrix(self.view.inverse()),
            "g_EffectModelViewProjectionMatrix" => Matrix(self.place),
            "g_EffectModelViewProjectionMatrixInverse" => Matrix(self.place.inverse()),
            "g_ModelMatrix" | "g_EffectModelMatrix" | "g_AltModelMatrix" => Matrix(self.model),
            "g_ModelMatrixInverse" => Matrix(self.model.inverse()),
            "g_NormalModelMatrix" | "g_AltNormalModelMatrix" => {
                let normal = Mat3::from_mat4(self.model).inverse().transpose();
                Matrix(Mat4::from_mat3(normal))
            }
            "g_ViewProjectionMatrix" | "g_AltViewProjectionMatrix" => Matrix(self.scene),
            "g_EffectTextureProjectionMatrix" => Matrix(self.corners),
            "g_EffectTextureProjectionMatrixInverse" => Matrix(self.corners.inverse()),
            "g_Color4" => vec4(self.color),
            "g_Color" | "g_CompositeColor" => vec3(self.color.truncate()),
            "g_Alpha" | "g_UserAlpha" => Number(self.color.w),
            "g_Brightness" | "g_TextureReductionScale" => Number(1.0),
            "g_Screen" => List([self.screen.x, self.screen.y, self.screen.x / self.screen.y, 0.0]),
            "g_ParallaxPosition" => List([self.pointer.x, self.pointer.y, 0.0, 0.0]),
            "g_LightAmbientColor" => vec3(self.ambient),
            "g_LightSkylightColor" => vec3(self.skylight),
            "g_EyePosition" => vec3(self.eye),
            "g_RenderVar0" => vec4(self.extra[0]),
            "g_RenderVar1" => vec4(self.extra[1]),
            "g_ViewUp" | "g_OrientationUp" => List([0.0, 1.0, 0.0, 0.0]),
            "g_ViewRight" | "g_OrientationRight" => List([1.0, 0.0, 0.0, 0.0]),
            "g_OrientationForward" => List([0.0, 0.0, 1.0, 0.0]),
            "g_Frametime" => Number(self.frame_time),
            _ => return None,
        })
    }
}

fn put(values: &mut [u8], offset: u32, list: &[f32]) {
    let values = values.get_mut(offset as usize..).unwrap_or_default();
    for (to, n) in values.as_chunks_mut::<4>().0.iter_mut().zip(list) {
        to.copy_from_slice(&n.to_le_bytes());
    }
}

/// How a shader's values, pictures and results are bound.
pub struct Setup {
    layout: wgpu::BindGroupLayout,
    textures: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    moves: bool,
}

/// Shaders that were already prepared for one way of drawing.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Kind {
    /// The program, by its address. It lives as long as the pass shaders.
    pub program: usize,
    pub format: TextureFormat,
    pub blend: Blend,
    /// Leave the opacity of what is there alone.
    pub keep_alpha: bool,
    pub shape: Shape,
}

/// What a round draws.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shape {
    Rectangle,
    /// One rectangle for each particle.
    Particles,
    Ribbon,
    Mesh,
}

fn vertex_format(ty: UniformType) -> wgpu::VertexFormat {
    use wgpu::VertexFormat::*;
    match ty {
        UniformType::Scalar(ScalarKind::Float) => Float32,
        UniformType::Vector(ScalarKind::Float, 2) => Float32x2,
        UniformType::Vector(ScalarKind::Float, 3) => Float32x3,
        UniformType::Scalar(ScalarKind::Int) => Sint32,
        UniformType::Vector(ScalarKind::Int, 2) => Sint32x2,
        UniformType::Vector(ScalarKind::Int, 3) => Sint32x3,
        UniformType::Vector(ScalarKind::Int, _) => Sint32x4,
        UniformType::Scalar(_) => Uint32,
        UniformType::Vector(ScalarKind::Uint, 2) => Uint32x2,
        UniformType::Vector(ScalarKind::Uint, 3) => Uint32x3,
        UniformType::Vector(ScalarKind::Uint, _) => Uint32x4,
        _ => Float32x4,
    }
}

impl Setup {
    pub fn new(device: &wgpu::Device, shader: &PassShader, kind: Kind) -> Self {
        let reflection = shader.reflection();
        let values = |binding, size| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: NonZeroU64::new(size),
            },
            count: None,
        };
        let mut entries = Vec::new();
        if let Some(block) = &reflection.uniform_block {
            entries.push(values(0, u64::from(block.size)));
        }
        if reflection.uses_frame_block() {
            entries.push(values(1, super::FRAME_BLOCK));
        }
        let group = |entries: &[wgpu::BindGroupLayoutEntry]| {
            let about = wgpu::BindGroupLayoutDescriptor { label: None, entries };
            device.create_bind_group_layout(&about)
        };
        let layout = group(&entries);
        let mut entries = Vec::new();
        for texture in &reflection.textures {
            let view_dimension = match is_volume(shader, texture.texture_binding) {
                true => wgpu::TextureViewDimension::D3,
                false => wgpu::TextureViewDimension::D2,
            };
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: texture.texture_binding,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension,
                    multisampled: false,
                },
                count: None,
            });
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: texture.sampler_binding,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            });
        }
        let textures = group(&entries);
        let attributes: Vec<_> = reflection
            .attributes
            .iter()
            .map(|attribute| wgpu::VertexAttribute {
                format: vertex_format(attribute.ty),
                offset: match attribute.name.as_str() {
                    name if matches!(kind.shape, Shape::Particles | Shape::Ribbon) => {
                        particles::offset(name)
                    }
                    "a_Position" | "a_PositionVec4" | "a_PositionC1" => 0,
                    "a_TexCoord" => 3 * 4,
                    "a_Color" => 5 * 4,
                    name => {
                        mesh::offset(name).filter(|_| kind.shape == Shape::Mesh).unwrap_or(9 * 4)
                    }
                },
                shader_location: attribute.location,
            })
            .collect();
        let mut module = shader.program.module.clone();
        if kind.shape == Shape::Particles
            && let Some(place) = reflection.attribute("a_TexCoordVec4")
        {
            find_corners(&mut module, place.location);
        }
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(module)),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout), Some(&textures)],
            immediate_size: 0,
        });
        let part = |src_factor, dst_factor| wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation: wgpu::BlendOperation::Add,
        };
        use wgpu::BlendFactor::{One, OneMinusSrcAlpha, SrcAlpha};
        let blend = match kind.blend {
            Blend::Replace => None,
            Blend::Over => Some(wgpu::BlendState {
                color: part(SrcAlpha, OneMinusSrcAlpha),
                alpha: part(One, OneMinusSrcAlpha),
            }),
            Blend::Add => {
                Some(wgpu::BlendState { color: part(SrcAlpha, One), alpha: part(One, One) })
            }
        };
        let write_mask =
            if kind.keep_alpha { wgpu::ColorWrites::COLOR } else { wgpu::ColorWrites::ALL };
        let compilation_options = wgpu::PipelineCompilationOptions::default();
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some(&reflection.vertex_entry),
                compilation_options: compilation_options.clone(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: match kind.shape {
                        Shape::Rectangle => CORNER,
                        Shape::Mesh => mesh::VERTEX,
                        Shape::Particles | Shape::Ribbon => particles::VERTEX,
                    },
                    step_mode: match kind.shape {
                        Shape::Particles => wgpu::VertexStepMode::Instance,
                        _ => wgpu::VertexStepMode::Vertex,
                    },
                    attributes: &attributes,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: match kind.shape {
                    Shape::Mesh => wgpu::PrimitiveTopology::TriangleList,
                    _ => wgpu::PrimitiveTopology::TriangleStrip,
                },
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(&reflection.fragment_entry),
                compilation_options,
                targets: &[Some(wgpu::ColorTargetState { format: kind.format, blend, write_mask })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Setup { layout, textures, pipeline, moves: reads_time(shader) }
    }
}

/// Makes a shader read a particle only once: the first two numbers of the input at `location` say
/// which of its four corners it is, which the GPU knows by itself.
fn find_corners(module: &mut naga::Module, location: u32) {
    use naga::{BinaryOperator, Expression as E, Literal, Scalar, Span, Statement, TypeInner};
    let mut add = |inner| module.types.insert(naga::Type { name: None, inner }, Span::UNDEFINED);
    let whole = add(TypeInner::Scalar(Scalar::U32));
    let vec4 = add(TypeInner::Vector { size: naga::VectorSize::Quad, scalar: Scalar::F32 });
    let mut entries = module.entry_points.iter_mut();
    let Some(entry) = entries.find(|entry| entry.stage == naga::ShaderStage::Vertex) else {
        return;
    };
    let main = &mut entry.function;
    let is_place = |argument: &naga::FunctionArgument| {
        let binding = argument.binding.as_ref();
        matches!(binding, Some(naga::Binding::Location { location: l, .. }) if *l == location)
    };
    let Some(place) = main.arguments.iter().position(is_place) else { return };
    main.arguments.push(naga::FunctionArgument {
        name: None,
        ty: whole,
        binding: Some(naga::Binding::BuiltIn(naga::BuiltIn::VertexIndex)),
    });
    // Each input is first put where the rest of the shader looks for it.
    let (all, body) = (&mut main.expressions, &mut main.body);
    let from_place = |statement: &Statement| match statement {
        Statement::Store { value, .. } => {
            matches!(all[*value], E::FunctionArgument(i) if i as usize == place)
        }
        _ => false,
    };
    let Some(at) = body.iter().position(from_place) else { return };
    let Statement::Store { pointer, value } = body[at] else { return };
    let mut add = |expression| all.append(expression, Span::UNDEFINED);
    let corner = add(E::FunctionArgument(main.arguments.len() as u32 - 1));
    let one = add(E::Literal(Literal::U32(1)));
    let start = all.len();
    let mut add = |expression| all.append(expression, Span::UNDEFINED);
    let parts = [BinaryOperator::And, BinaryOperator::ShiftRight].map(|op| {
        let part = add(E::Binary { op, left: corner, right: one });
        add(E::As { expr: part, target: Scalar::F32 })
    });
    let rest = [2, 3].map(|index| add(E::AccessIndex { base: value, index }));
    let components = [parts, rest].concat();
    let value = add(E::Compose { ty: vec4, components });
    let mut block = naga::Block::new();
    block.push(Statement::Emit(all.range_from(start)), Span::UNDEFINED);
    block.push(Statement::Store { pointer, value }, Span::UNDEFINED);
    body.splice(at..=at, block);
}

/// Whether a shader makes something of the time that passes.
fn reads_time(shader: &PassShader) -> bool {
    use naga::Expression::{AccessIndex, GlobalVariable};
    let module = &shader.program.module;
    let is_frame = |handle: naga::Handle<naga::GlobalVariable>| {
        let binding = module.global_variables[handle].binding.as_ref();
        binding.is_some_and(|b| (b.group, b.binding) == (0, FRAME_BLOCK_BINDING))
    };
    let parts = module.entry_points.iter().map(|entry| &entry.function);
    let mut parts = parts.chain(module.functions.iter().map(|(_, function)| function));
    // The first two values are the seconds and the time of the day.
    let in_frame = parts.any(|function| {
        function.expressions.iter().any(|(_, expression)| match expression {
            AccessIndex { base, index: 0 | 1 } => {
                matches!(function.expressions[*base], GlobalVariable(handle) if is_frame(handle))
            }
            _ => false,
        })
    });
    in_frame || shader.reflection().uniform("g_Frametime").is_some()
}

pub fn is_volume(shader: &PassShader, binding: u32) -> bool {
    let module = &shader.program.module;
    module.global_variables.iter().any(|(_, variable)| {
        let here = variable.binding.as_ref().is_some_and(|b| (b.group, b.binding) == (1, binding));
        let inner = &module.types[variable.ty].inner;
        here && matches!(inner, naga::TypeInner::Image { dim: naga::ImageDimension::D3, .. })
    })
}

/// A shader with its values, ready to draw.
pub struct Round {
    pipeline: wgpu::RenderPipeline,
    moves: bool,
    values: Vec<u8>,
    sent: Vec<u8>,
    buffer: Option<wgpu::Buffer>,
    group: wgpu::BindGroup,
    /// One set of pictures for each image of an animation.
    pictures: Vec<wgpu::BindGroup>,
    /// Values that come from Walltone, not from the wallpaper.
    own: Vec<UniformMember>,
    /// What moves the bones, and how visible they are.
    bones: [Option<UniformMember>; 2],
}

/// Gives the GPU something.
pub fn buffer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    content: &[u8],
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: content.len().next_multiple_of(4).max(4) as u64,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buffer, 0, content);
    buffer
}

/// A picture as a shader reads it.
#[derive(Clone)]
pub struct Bound {
    pub view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
}

impl Round {
    pub fn new(
        device: &wgpu::Device,
        shader: &PassShader,
        setup: &Setup,
        frame: &wgpu::Buffer,
        constants: &[(String, Vec<f32>)],
        pictures: &[Vec<(u32, Bound)>],
    ) -> Self {
        let reflection = shader.reflection();
        let mut values = shader.initial_uniforms();
        let mut set = Vec::new();
        for (key, numbers) in constants {
            let Some((param, member)) = shader.constant(key) else { continue };
            let value = match numbers[..] {
                [] => continue,
                [x] => ConstantValue::Float(x),
                [x, y] => ConstantValue::Vec2([x, y]),
                [x, y, z] => ConstantValue::Vec3([x, y, z]),
                [x, y, z, w, ..] => ConstantValue::Vec4([x, y, z, w]),
            };
            if let Some(value) = value.to_uniform(param.ty) {
                value.write(member, &mut values);
                set.push(member.name.clone());
            }
        }
        let buffer = reflection.uniform_block.as_ref().map(|block| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(block.size),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let mut entries = Vec::new();
        if let Some(buffer) = &buffer {
            entries.push(wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() });
        }
        if reflection.uses_frame_block() {
            entries.push(wgpu::BindGroupEntry { binding: 1, resource: frame.as_entire_binding() });
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &setup.layout,
            entries: &entries,
        });
        let pictures = pictures.iter().map(|pictures| {
            let entries = pictures.iter().flat_map(|(slot, bound)| {
                let view = wgpu::BindingResource::TextureView(&bound.view);
                let sampler = wgpu::BindingResource::Sampler(&bound.sampler);
                [
                    wgpu::BindGroupEntry { binding: slot * 2, resource: view },
                    wgpu::BindGroupEntry { binding: slot * 2 + 1, resource: sampler },
                ]
            });
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &setup.textures,
                entries: &entries.collect::<Vec<_>>(),
            })
        });
        // A value the wallpaper can set is the wallpaper's.
        let params = shader.vertex_params.uniforms.iter().chain(&shader.fragment_params.uniforms);
        let theirs: Vec<_> =
            params.filter(|p| p.material_key.is_some()).map(|p| &p.uniform).collect();
        let members = reflection.uniform_block.iter().flat_map(|block| &block.members);
        let own = members.filter(|m| !theirs.contains(&&m.name) && m.array_len == 0).cloned();
        Round {
            pipeline: setup.pipeline.clone(),
            moves: setup.moves,
            sent: Vec::new(),
            buffer,
            group,
            pictures: pictures.collect(),
            own: own.collect(),
            bones: ["g_Bones", "g_BonesAlpha"].map(|name| reflection.uniform(name).cloned()),
            values,
        }
    }

    pub fn moves(&self) -> bool {
        self.moves
    }

    /// Moves the bones of a character.
    pub fn move_bones(&mut self, bones: &Bones) {
        let [moved, opacity] = &self.bones;
        if let Some(member) = moved
            && let UniformType::Matrix { columns, rows } = member.ty
        {
            for (matrix, i) in bones.moved.iter().zip(0..member.array_len) {
                for column in 0..columns.min(4) {
                    let list = matrix.col(column.into()).to_array();
                    let offset = member.offset + i * member.array_stride + 16 * u32::from(column);
                    put(&mut self.values, offset, &list[..usize::from(rows).min(4)]);
                }
            }
        }
        if let Some(member) = opacity {
            for (opacity, i) in bones.opacity.iter().zip(0..member.array_len) {
                put(&mut self.values, member.offset + i * member.array_stride, &[*opacity]);
            }
        }
    }

    /// Brings the values up to date.
    pub fn update(&mut self, queue: &wgpu::Queue, values: &Values) {
        let Some(buffer) = &self.buffer else { return };
        for member in &self.own {
            let Some(value) = values.get(&member.name) else { continue };
            match (value, member.ty) {
                (Value::Number(n), UniformType::FLOAT) => {
                    put(&mut self.values, member.offset, &[n]);
                }
                (Value::List(list), UniformType::Vector(ScalarKind::Float, n)) => {
                    put(&mut self.values, member.offset, &list[..usize::from(n).min(4)]);
                }
                (Value::Matrix(matrix), UniformType::Matrix { columns, rows }) => {
                    for column in 0..columns.min(4) {
                        let list = matrix.col(column.into()).to_array();
                        let offset = member.offset + 16 * u32::from(column);
                        put(&mut self.values, offset, &list[..usize::from(rows).min(4)]);
                    }
                }
                _ => {}
            }
        }
        if self.sent != self.values {
            queue.write_buffer(buffer, 0, &self.values);
            self.sent.clone_from(&self.values);
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass, corners: &wgpu::Buffer, image: usize) {
        self.set(pass, image);
        pass.set_vertex_buffer(0, corners.slice(..));
        pass.draw(0..4, 0..1);
    }

    /// Gets everything ready except for what is drawn.
    pub fn set(&self, pass: &mut wgpu::RenderPass, image: usize) {
        let pictures = self.pictures.get(image).unwrap_or(&self.pictures[0]);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.set_bind_group(1, pictures, &[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_come_from_the_gpu() {
        let text = "#version 450
            layout(location = 1) in vec3 a_Position;
            layout(location = 4) in vec4 a_TexCoordVec4;
            layout(location = 0) out vec2 place;
            void main() { place = a_TexCoordVec4.xy; gl_Position = vec4(a_Position, 1.0); }";
        let mut front = naga::front::glsl::Frontend::default();
        let options = naga::front::glsl::Options::from(naga::ShaderStage::Vertex);
        let mut module = front.parse(&options, text).unwrap();
        find_corners(&mut module, 4);
        let [entry] = &module.entry_points[..] else { panic!("not one shader") };
        let last = entry.function.arguments.last().unwrap();
        let corner = naga::Binding::BuiltIn(naga::BuiltIn::VertexIndex);
        assert_eq!((entry.function.arguments.len(), &last.binding), (3, &Some(corner)));
        let all = naga::valid::ValidationFlags::all();
        let mut validator = naga::valid::Validator::new(all, Default::default());
        validator.validate(&module).unwrap();
    }
}

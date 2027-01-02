//! Turns the meshes of characters into something the GPU can draw.

use glam::{Mat4, Vec2};

use super::pass::{CORNER, buffer};
use crate::model::VertexLayout;
use crate::puppet::Puppet;

/// Bytes of a vertex: what the corner of a rectangle has, then direction, the direction to the
/// right, the bones it follows, and how much it follows each of them.
pub const VERTEX: u64 = CORNER + 15 * 4;

/// Where a shader finds what only meshes have.
pub fn offset(name: &str) -> Option<u64> {
    let numbers = match name {
        "a_Normal" => 0,
        "a_Tangent4" => 3,
        "a_BlendIndices" => 7,
        "a_BlendWeights" => 11,
        _ => return None,
    };
    Some(CORNER + numbers * 4)
}

/// What is drawn instead of a rectangle.
pub struct Mesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
}

/// All meshes of a model as one: vertices and corners of triangles. `middle` is where the middle
/// of the picture belongs, and `used` how much of the file the picture takes up.
fn join(puppet: &Puppet, middle: Vec2, used: Vec2) -> (Vec<u8>, Vec<u32>) {
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    for mesh in puppet.meshes() {
        let start = (vertices.len() as u64 / VERTEX) as u32;
        indices.extend(mesh.indices.iter().map(|i| i + start));
        for vertex in mesh.vertices.chunks_exact(mesh.layout.stride() as usize) {
            let value = |kind, size| {
                let start = mesh.layout.offset(kind)? as usize;
                vertex.get(start..start + size)
            };
            let numbers = |kind, standard: [f32; 4], count: usize| {
                let Some(bytes) = value(kind, count * 4) else { return standard };
                let mut numbers = [0.0; 4];
                let bytes = bytes.as_chunks().0.iter();
                numbers.iter_mut().zip(bytes).for_each(|(n, b)| *n = f32::from_le_bytes(*b));
                numbers
            };
            let [x, y, z, _] = numbers(VertexLayout::POSITION, [0.0; 4], 3);
            let [u, v, ..] = numbers(VertexLayout::TEXCOORD, [0.0; 4], 2);
            let mut add = |numbers: &[f32]| {
                vertices.extend(numbers.iter().flat_map(|n| n.to_le_bytes()));
            };
            add(&[x + middle.x, y + middle.y, z, u * used.x, v * used.y]);
            add(&[1.0; 4]);
            add(&[0.0; 4]);
            add(&numbers(VertexLayout::NORMAL, [0.0, 0.0, 1.0, 0.0], 3)[..3]);
            add(&numbers(VertexLayout::TANGENT, [1.0, 0.0, 0.0, 1.0], 4));
            vertices.extend(value(VertexLayout::BONES, 16).unwrap_or(&[0; 16]));
            let weights = numbers(VertexLayout::WEIGHTS, [1.0, 0.0, 0.0, 0.0], 4);
            vertices.extend(weights.iter().flat_map(|n| n.to_le_bytes()));
        }
    }
    (vertices, indices)
}

impl Mesh {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        puppet: &Puppet,
        middle: Vec2,
        used: Vec2,
    ) -> Self {
        let (vertices, indices) = join(puppet, middle, used);
        Mesh {
            vertices: buffer(device, queue, &vertices, wgpu::BufferUsages::VERTEX),
            count: indices.len() as u32,
            indices: {
                let bytes = bytemuck::cast_slice(&indices);
                buffer(device, queue, bytes, wgpu::BufferUsages::INDEX)
            },
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.count, 0, 0..1);
    }
}

/// What the bones of a character do at a moment.
pub struct Bones {
    pub moved: Vec<Mat4>,
    pub opacity: Vec<f32>,
}

impl Bones {
    pub fn new(puppet: &Puppet, time: f64) -> Self {
        Bones { moved: puppet.moved(time), opacity: puppet.opacity(time) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{self, Model};

    #[test]
    fn meshes_are_joined_and_moved() {
        let layout = VertexLayout(VertexLayout::POSITION | VertexLayout::TEXCOORD);
        let vertex = |x: f32| [x, 0.0, 0.0, 0.5, 1.0].map(f32::to_le_bytes).concat();
        let mesh = |x| model::Mesh {
            layout,
            vertices: [vertex(x), vertex(x + 1.0), vertex(x + 2.0)].concat(),
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        // Without a place in the picture, there is nothing to see of it.
        let other = model::Mesh { layout: VertexLayout(VertexLayout::POSITION), ..mesh(0.0) };
        let meshes = vec![mesh(0.0), other, mesh(5.0)];
        let puppet = Puppet::new(Model { meshes, ..Default::default() }, &[]);
        let (vertices, indices) = join(&puppet, Vec2::new(10.0, 20.0), Vec2::new(0.5, 0.25));
        assert_eq!(indices, [0, 1, 2, 3, 4, 5]);
        let numbers: Vec<f32> = crate::bytes::f32s(&vertices);
        let (vertices, rest) = numbers.as_chunks::<{ VERTEX as usize / 4 }>();
        assert!(rest.is_empty());
        let starts: Vec<_> = vertices.iter().map(|v| [v[0], v[1], v[3], v[4]]).collect();
        let start = |x| [x, 20.0, 0.25, 0.25];
        assert_eq!(starts, [10.0, 11.0, 12.0, 15.0, 16.0, 17.0].map(start));
        assert_eq!(vertices[0][13..], [0., 0., 1., 1., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0.]);
    }
}

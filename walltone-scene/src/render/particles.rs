//! Turns particles into something the GPU can draw.

use glam::{Mat4, Vec2, Vec3, Vec4};
use rayon::prelude::*;

use crate::files::Files;
use crate::material::Pass;
use crate::particles::{Particle, Renderer, Simulation, Surroundings, System};
use crate::scene::Scene;
use crate::tex::{Texture, format_and_parts};

/// Bytes of a particle, or of a corner of a ribbon: position, place in the picture with turn and
/// size, colour, velocity with the time in the animation, and the turns around the other axes.
pub const VERTEX: u64 = NUMBERS as u64 * 4;
const NUMBERS: usize = 17;

/// Where a shader finds what it asks for.
pub fn offset(name: &str) -> u64 {
    let numbers = match name {
        "a_Position" => 0,
        "a_TexCoordVec4" => 3,
        "a_Color" => 7,
        "a_TexCoordVec4C1" => 11,
        _ => 15,
    };
    numbers * 4
}

/// Particles that are nearer look larger, as through a lens that shows 95 degrees.
const LENS: f32 = 0.9163;

/// From flat to seen from a point in front of the middle of the scene.
pub fn perspective(size: Vec2) -> Mat4 {
    let middle = Mat4::from_translation((size / 2.0).extend(0.0));
    let mut lens = Mat4::IDENTITY;
    lens.z_axis.w = -1.0 / eye(size).z;
    middle * lens * middle.inverse()
}

/// Where that point is.
pub fn eye(size: Vec2) -> Vec3 {
    (size / 2.0).extend(LENS * size.y / 2.0)
}

/// How particles of a system are drawn.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    renderer: Renderer,
    pub in_scene: bool,
    pub perspective: bool,
    /// Every particle shows one frame.
    random_frame: bool,
    repeat: f32,
    /// Width and height of a frame in the picture, how many there are, and how much higher
    /// than wide they are.
    sheet: Option<Vec4>,
}

fn is_ribbon(renderer: &Renderer) -> bool {
    matches!(renderer, Renderer::Rope { .. } | Renderer::Trail { .. })
}

impl Look {
    /// Also gives the shader the options it needs.
    pub fn new(files: &dyn Files, system: &System, pass: &mut Pass) -> Self {
        let renderer = system.renderer;
        let ribbon = is_ribbon(&renderer);
        let streak = matches!(renderer, Renderer::Streak { .. });
        // Ribbons are drawn with the shader for the rest: the corners are already right.
        let sheet = pass.textures.get(&0).filter(|_| !ribbon).and_then(|name| {
            let file = files.read(&format!("materials/{name}.tex"))?;
            let texture = Texture::read(&file).ok()?;
            let animation = texture.animation.as_ref()?;
            let frame = animation.frames.first()?;
            let size = Vec2::new(texture.width as f32, texture.height as f32);
            let [width, height] = [Vec2::from(frame.across), Vec2::from(frame.down)];
            let (width, height) = (width.length(), height.length());
            let sheet = Vec2::new(width, height) / size;
            let padded = texture.used_width < texture.width;
            let count = animation.frames.len() as f32;
            (width > 0.0).then_some((sheet.extend(count).extend(height / width), padded))
        });
        // Pictures with fewer channels hold brightness and opacity.
        let format = pass.textures.get(&0).and_then(|name| {
            let file = files.read(&format!("materials/{name}.tex"))?;
            Some(format_and_parts(&file).ok()?.0)
        });
        pass.overrides.insert("TEX0FORMAT".into(), format.unwrap_or(0).into());
        let mut set = |name: &str, on: bool| pass.overrides.insert(name.into(), on.into());
        set("SPRITESHEET", sheet.is_some());
        set("SPRITESHEETBLEND", sheet.is_some() && system.frames.blend);
        set("SPRITESHEETBLENDNPOT", sheet.is_some_and(|(_, padded)| padded));
        set("TRAILRENDERER", streak);
        set("THICKFORMAT", streak || sheet.is_some());
        Look {
            renderer,
            in_scene: system.in_scene,
            perspective: system.perspective,
            random_frame: system.frames.random,
            repeat: system.frames.repeat,
            sheet: sheet.map(|(sheet, _)| sheet),
        }
    }

    /// Made of corners. The corners of all others are found by the GPU.
    pub fn is_ribbon(&self) -> bool {
        is_ribbon(&self.renderer)
    }

    /// What shaders know as `g_RenderVar0` and `g_RenderVar1`.
    pub fn extra(&self) -> [Vec4; 2] {
        let streak = match self.renderer {
            Renderer::Streak { length, longest, shortest } => {
                Vec4::new(length, longest, shortest, 0.0)
            }
            _ => Vec4::ZERO,
        };
        [streak, self.sheet.unwrap_or(Vec4::ONE)]
    }

    /// Adds particles, which are at `place`. `phase` is how far the next point of the trails is.
    fn add(&self, out: &mut Vec<f32>, particles: &[Particle], place: &Mat4, phase: f32) {
        // Those that stay where they are in the scene are already in its units.
        let (place, size) = match self.in_scene {
            true => (Mat4::IDENTITY, 1.0),
            false => (*place, place.x_axis.truncate().length()),
        };
        let color = |p: &Particle| p.color.extend(p.alpha);
        match self.renderer {
            Renderer::Sprite | Renderer::Streak { .. } => {
                out.reserve(particles.len() * NUMBERS);
                for p in particles {
                    let time = match self.random_frame {
                        true => p.random,
                        false => p.age / p.lifetime * self.repeat,
                    };
                    let corner = Corner {
                        position: place.transform_point3(p.position),
                        size: p.size * size,
                        rotation: p.rotation,
                        color: color(p),
                        velocity: place.transform_vector3(p.velocity),
                        time,
                    };
                    out.extend_from_slice(&corner.values([0.0; 2]));
                }
            }
            Renderer::Rope { pieces } => {
                let last = particles.len().saturating_sub(1).max(1) as f32;
                let points = particles.iter().enumerate().map(|(i, p)| Knot {
                    at: place.transform_point3(p.position),
                    // To both sides.
                    size: p.size * size,
                    color: color(p),
                    along: 1.0 - i as f32 / last,
                });
                ribbon(out, &points.collect::<Vec<_>>(), pieces);
            }
            Renderer::Trail { segments, pieces, .. } => {
                let mut knots = Vec::new();
                for p in particles {
                    let count = p.trail.len();
                    let growing = if count < segments { phase } else { 0.0 };
                    let length = ((count as f32 - 1.0) + growing).max(1e-3);
                    let knot = |at: Vec3, along| Knot {
                        at: place.transform_point3(at),
                        size: p.size * size,
                        color: color(p),
                        along,
                    };
                    knots.clear();
                    knots.push(knot(p.position, 0.0));
                    let trail = p.trail.iter().enumerate();
                    knots.extend(trail.map(|(i, &at)| knot(at, (i as f32 + phase) / length)));
                    ribbon(out, &knots, pieces);
                }
            }
        }
    }
}

struct Corner {
    position: Vec3,
    size: f32,
    rotation: Vec3,
    color: Vec4,
    velocity: Vec3,
    time: f32,
}

impl Corner {
    fn values(&self, [across, along]: [f32; 2]) -> [f32; NUMBERS] {
        let (at, turned, v) = (self.position, self.rotation, self.velocity);
        let [r, g, b, a] = self.color.to_array();
        [
            at.x, at.y, at.z, across, along, turned.z, self.size, r, g, b, a, v.x, v.y, v.z,
            self.time, turned.x, turned.y,
        ]
    }
}

/// A point of a ribbon.
#[derive(Clone, Copy)]
struct Knot {
    at: Vec3,
    size: f32,
    color: Vec4,
    /// Which part of the picture is there, from 0 to 1.
    along: f32,
}

/// A curved ribbon through some points, with a number of pieces between two of them. All ribbons
/// together are one strip of triangles.
fn ribbon(out: &mut Vec<f32>, knots: &[Knot], pieces: usize) {
    let knot = |i: isize| &knots[i.clamp(0, knots.len() as isize - 1) as usize];
    // To the right of where the ribbon goes, seen from the front.
    let side = |way: Vec3, size: f32| Vec3::new(way.y, -way.x, 0.0).normalize_or_zero() * size;
    let mut starts = true;
    for i in 0..knots.len().saturating_sub(1) as isize {
        let [before, a, b, after] = [knot(i - 1), knot(i), knot(i + 1), knot(i + 2)];
        let (way_a, way_b) = (b.at - before.at, after.at - a.at);
        let (side_a, side_b) = (side(way_a, a.size), side(way_b, b.size));
        let (pull_a, pull_b) = (a.at + way_a * 0.15, b.at - way_b * 0.15);
        for piece in usize::from(!starts)..=pieces {
            let t = piece as f32 / pieces as f32;
            // Like `smoothstep`.
            let t = t * t * (3.0 - 2.0 * t);
            let s = 1.0 - t;
            let at = a.at * (s * s * s)
                + pull_a * (3.0 * t * s * s)
                + pull_b * (3.0 * t * t * s)
                + b.at * (t * t * t);
            let along = a.along + (b.along - a.along) * t;
            let (side, color) = (side_a.lerp(side_b, t), a.color.lerp(b.color, t));
            let corner = |position, across| {
                // Without a size, the shader leaves the corner where it is.
                let (size, rotation, velocity) = (0.0, Vec3::ZERO, Vec3::Y);
                let corner = Corner { position, size, rotation, color, velocity, time: 0.0 };
                corner.values([across, along])
            };
            let edge = [corner(at - side, 0.0), corner(at + side, 1.0)];
            if starts && !out.is_empty() {
                // Nothing is between two ribbons if the corners there are doubled.
                out.extend_from_within(out.len() - NUMBERS..);
                out.extend_from_slice(&edge[0]);
            }
            starts = false;
            out.extend_from_slice(edge.as_flattened());
        }
    }
}

/// The particles of an object.
pub struct Crowd {
    /// Which object of the scene it is.
    object: usize,
    simulation: Simulation,
    /// What is drawn of each of its systems.
    parts: Vec<Option<(Look, Corners)>>,
}

/// All particles of a scene. They are the same on every screen.
#[derive(Default)]
pub struct Crowds {
    time: Option<f64>,
    all: Vec<Crowd>,
}

impl Crowds {
    pub fn new(scene: &Scene, objects: &[usize]) -> Self {
        let crowd = |&index: &usize| {
            let object = &scene.objects[index];
            let system = object.particles.clone()?;
            let parts = system.all().iter().map(|_| None).collect();
            Some(Crowd {
                object: index,
                simulation: Simulation::new(system, object.id as u64),
                parts,
            })
        };
        Crowds { time: None, all: objects.iter().filter_map(crowd).collect() }
    }

    /// Says that a system of a crowd is going to be drawn.
    pub fn show(&mut self, crowd: usize, system: usize, look: Look) {
        self.all[crowd].parts[system].get_or_insert((look, Corners::default()));
    }

    /// Which object each of them belongs to.
    pub fn objects(&self) -> impl Iterator<Item = usize> {
        self.all.iter().map(|crowd| crowd.object)
    }

    pub fn corners(&self, crowd: usize, system: usize) -> Option<&Corners> {
        let (_, corners) = self.all[crowd].parts[system].as_ref()?;
        corners.buffer.as_ref().filter(|_| corners.count > 0)?;
        Some(corners)
    }

    /// Lets time pass, unless another screen already did.
    pub fn advance(
        &mut self,
        time: f64,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        around: impl Fn(usize) -> Surroundings + Sync,
    ) {
        if self.time.replace(time) == Some(time) {
            return;
        }
        self.all.par_iter_mut().for_each(|crowd| {
            crowd.simulation.advance(time, &around(crowd.object));
            let simulation = &crowd.simulation;
            crowd.parts.par_iter_mut().enumerate().for_each(|(system, part)| {
                let Some((look, corners)) = part else { return };
                corners.collect(look, simulation, system);
                corners.send(device, queue);
            });
        });
    }
}

/// What is drawn in one go.
#[derive(Default)]
pub struct Corners {
    buffer: Option<wgpu::Buffer>,
    values: Vec<f32>,
    count: u32,
    ribbon: bool,
}

impl Corners {
    /// Collects the particles of one of the systems of an object.
    fn collect(&mut self, look: &Look, simulation: &Simulation, system: usize) {
        self.values.clear();
        simulation.visit(|number, place, particles, phase| {
            if number == system {
                look.add(&mut self.values, particles, place, phase);
            }
        });
        self.count = (self.values.len() / NUMBERS) as u32;
        self.ribbon = look.is_ribbon();
    }

    fn send(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let bytes: &[u8] = bytemuck::cast_slice(&self.values);
        let size = bytes.len() as u64;
        if size > 0 && self.buffer.as_ref().is_none_or(|buffer| buffer.size() < size) {
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: size.next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        if let Some(buffer) = self.buffer.as_ref().filter(|_| size > 0) {
            queue.write_buffer(buffer, 0, bytes);
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        let Some(buffer) = &self.buffer else { return };
        pass.set_vertex_buffer(0, buffer.slice(..));
        match self.ribbon {
            true => pass.draw(0..self.count, 0..1),
            false => pass.draw(0..4, 0..self.count),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corners(values: &[f32]) -> Vec<(Vec2, [f32; 2])> {
        let corners = values.as_chunks::<NUMBERS>().0.iter();
        corners.map(|c| (Vec2::new(c[0], c[1]), [c[3], c[4]])).collect()
    }

    #[test]
    fn a_ribbon_is_as_wide_as_its_points_to_both_sides() {
        let knot = |x: f32, along| Knot { at: Vec3::X * x, size: 2.0, color: Vec4::ONE, along };
        let mut out = Vec::new();
        ribbon(&mut out, &[knot(0.0, 0.0)], 3);
        assert!(out.is_empty());
        let knots = [knot(0.0, 0.0), knot(10.0, 0.5), knot(20.0, 1.0)];
        ribbon(&mut out, &knots, 3);
        let one = corners(&out);
        assert_eq!(one.len(), 2 * (2 * 3 + 1));
        for (i, &(at, [across, along])) in one.iter().enumerate() {
            assert_eq!(across, (i % 2) as f32);
            assert!((at.y - if across == 0.0 { 2.0 } else { -2.0 }).abs() < 1e-4, "{at}");
            assert!(i < 2 || at.x > one[i - 2].0.x && along > one[i - 2].1[1]);
        }
        let ends = (one[0], one[one.len() - 1]);
        assert_eq!(ends, ((Vec2::new(0.0, 2.0), [0.0; 2]), (Vec2::new(20.0, -2.0), [1.0; 2])));

        // Another one starts without anything to see in between.
        ribbon(&mut out, &knots, 3);
        let two = corners(&out);
        assert_eq!(two[..one.len()], one);
        assert_eq!(two[one.len()..][..2], [one[one.len() - 1], one[0]]);
        assert_eq!(two[one.len() + 2..], one);
    }

    #[test]
    fn what_is_nearer_looks_larger() {
        let size = Vec2::new(200.0, 100.0);
        let seen = |x, y, z| perspective(size).project_point3(Vec3::new(x, y, z)).truncate();
        assert_eq!(seen(30.0, 20.0, 0.0), Vec2::new(30.0, 20.0));
        assert_eq!(seen(100.0, 50.0, 10.0), Vec2::new(100.0, 50.0));
        let near = seen(150.0, 50.0, eye(size).z / 2.0);
        assert!((near - Vec2::new(200.0, 50.0)).length() < 1e-3, "{near}");
    }
}

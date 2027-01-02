//! Lets particles appear, move and disappear.

use std::f32::consts::{PI, TAU};

use glam::{Mat4, Quat, Vec2, Vec3};

use super::noise::{Random, noise1, noise3};
use super::{
    Change, Emitter, Follows, Initializer, Operator, POINTS, Range, Renderer, Shape, Starts,
    System, Wave,
};

/// The longest time that passes in one go. What moves in curves gets less exact with more.
const STEP: f32 = 0.05;
/// How much is made up for when a scene starts later than at its beginning.
const LONGEST_START: f64 = 30.0;

#[derive(Clone, Debug)]
pub struct Particle {
    id: u64,
    pub age: f32,
    pub lifetime: f32,
    pub position: Vec3,
    pub velocity: Vec3,
    pub rotation: Vec3,
    spin: Vec3,
    pub size: f32,
    pub color: Vec3,
    pub alpha: f32,
    /// Size, colour and opacity that the operators start from.
    first: (f32, Vec3, f32),
    /// From 0 to 1, and the same as long as it lives.
    pub random: f32,
    /// Where it was, the latest first.
    pub trail: Vec<Vec3>,
}

/// What is the same for all particles of an object at a moment.
#[derive(Clone, Copy, Debug)]
pub struct Surroundings {
    /// From the object to the scene.
    pub object: Mat4,
    /// Where the mouse is in the scene, if that's known.
    pub mouse: Option<Vec2>,
}

/// How far an emitter is.
#[derive(Clone, Debug, Default)]
struct Progress {
    age: f32,
    /// Parts of particles that are still to come.
    owed: f32,
    burst: bool,
    /// Whether it works or rests at the moment, and for how long.
    turn: Option<(bool, f32)>,
    made: u32,
}

/// A system at work.
#[derive(Clone, Debug)]
struct Instance {
    particles: Vec<Particle>,
    progress: Vec<Progress>,
    /// From this system to the object.
    place: Mat4,
    /// The particle it moves with.
    host: Option<u64>,
    /// Makes no more particles.
    stopped: bool,
    /// How many particles there were.
    count: u64,
    /// Time since where particles are was last written down.
    noted: f32,
    children: Vec<Vec<Instance>>,
}

/// All particles of an object.
pub struct Simulation {
    system: System,
    root: Instance,
    random: Random,
    clock: f32,
    time: Option<f64>,
}

struct World<'a> {
    random: &'a mut Random,
    object: Mat4,
    back: Mat4,
    mouse: Option<Vec3>,
    clock: f32,
}

/// What happened to the particles of a system that can start others.
#[derive(Default)]
struct Events {
    born: Vec<(u64, Vec3)>,
    died: Vec<Vec3>,
}

impl Simulation {
    pub fn new(system: System, seed: u64) -> Self {
        Simulation {
            root: Instance::new(&system, Mat4::IDENTITY, None),
            system,
            random: Random::new(seed),
            clock: 0.0,
            time: None,
        }
    }

    pub fn system(&self) -> &System {
        &self.system
    }

    /// Goes on to a time, in seconds since the scene started.
    pub fn advance(&mut self, time: f64, around: &Surroundings) {
        let back = around.object.inverse();
        let mut world = World {
            random: &mut self.random,
            object: around.object,
            back: if back.is_finite() { back } else { Mat4::IDENTITY },
            mouse: around.mouse.map(|at| at.extend(0.0)),
            clock: self.clock,
        };
        let mut left = match self.time {
            Some(last) => (time - last).clamp(0.0, 1.0) as f32,
            None => {
                self.root.warm_up(&self.system, &mut world);
                time.clamp(0.0, LONGEST_START) as f32
            }
        };
        self.time = Some(time);
        left *= self.system.pace;
        while left > 1e-6 {
            let passed = left.min(STEP);
            world.clock += passed;
            self.root.tick(&self.system, &mut world, passed, true);
            left -= passed;
        }
        self.clock = world.clock;
    }

    /// Goes through everything there is to see. Gets the number of the system in
    /// [`System::all`], where it is in the object, its particles, and how much of the time until
    /// the next point of their trails has passed.
    pub fn visit<'a>(&'a self, mut visit: impl FnMut(usize, &Mat4, &'a [Particle], f32)) {
        self.root.visit(&self.system, 0, &mut visit);
    }
}

fn pick(range: &Range<f32>, random: &mut Random) -> f32 {
    range.min + random.next().powf(range.exponent) * (range.max - range.min)
}

/// Every axis on its own.
fn pick3(range: &Range<Vec3>, random: &mut Random) -> Vec3 {
    let parts = Vec3::from_array(std::array::from_fn(|_| random.next().powf(range.exponent)));
    range.min + parts * (range.max - range.min)
}

fn mix([a, b]: [f32; 2], t: f32) -> f32 {
    a + (b - a) * t
}

fn progress(time: [f32; 2], age: f32) -> f32 {
    let [start, end] = time;
    if end > start {
        ((age - start) / (end - start)).clamp(0.0, 1.0)
    } else {
        f32::from(age >= end)
    }
}

impl Change<f32> {
    fn at(&self, age: f32) -> f32 {
        mix(self.value, progress(self.time, age))
    }
}

impl Wave {
    fn frequency(&self, random: f32) -> f32 {
        mix(self.frequency, random)
    }

    fn phase(&self, random: f32) -> f32 {
        mix(self.phase, random)
    }

    fn at(&self, p: &Particle) -> f32 {
        let wave = ((p.age + self.phase(p.random)) * self.frequency(p.random)).sin();
        let [low, high] = self.scale;
        low + p.random * (high - low) * (wave + 1.0) / 2.0
    }
}

impl Emitter {
    fn can_go_on(&self, progress: &Progress) -> bool {
        let over = self.duration > 0.0 && progress.age > self.delay + self.duration;
        !over && (self.rate > 0.0 || (self.burst > 0 && !progress.burst))
    }

    /// How many particles appear now.
    fn count(&self, progress: &mut Progress, random: &mut Random, passed: f32) -> usize {
        progress.age += passed;
        if progress.age < self.delay || !self.can_go_on(progress) {
            return 0;
        }
        if let Some(turns) = &self.turns {
            let (works, left) = progress.turn.unwrap_or((false, 0.0));
            let (mut works, mut left) = (works, left - passed);
            if left <= 0.0 {
                works = !works || progress.turn.is_none();
                left = random.between(if works { turns.work } else { turns.rest });
                progress.made = 0;
            }
            progress.turn = Some((works, left));
            if !works {
                return 0;
            }
        }
        progress.owed += self.rate * passed;
        let mut count = progress.owed.floor();
        progress.owed -= count;
        if !progress.burst {
            progress.burst = true;
            count += self.burst as f32;
        }
        let mut count = count as u32;
        if self.single {
            count = count.min(1);
        }
        if let Some(turns) = self.turns.filter(|turns| turns.most > 0) {
            count = count.min(turns.most - progress.made.min(turns.most));
            progress.made += count;
        }
        count as usize
    }

    /// Where a particle appears, and where it goes.
    fn place(&self, random: &mut Random) -> (Vec3, Vec3) {
        let [near, far] = self.distance;
        let (at, way) = match self.shape {
            Shape::Ball { sign } => {
                let mut way = random.ball();
                for i in 0..3 {
                    if sign[i] != 0.0 {
                        way[i] = way[i].abs() * sign[i].signum();
                    }
                }
                let length = way.length();
                let way = way.normalize_or(Vec3::X) * self.directions;
                (way * (near + length * (far - near)), way)
            }
            Shape::Box => {
                let way = random.cube() * self.directions;
                let side = Vec3::select(way.cmplt(Vec3::ZERO), Vec3::NEG_ONE, Vec3::ONE);
                let at = side * (near + way.abs() * (far - near));
                // An axis that isn't used stays where it is.
                (Vec3::select(self.directions.cmpeq(Vec3::ZERO), Vec3::ZERO, at), way)
            }
        };
        let way = match way.try_normalize() {
            Some(way) => way,
            None => random.ball().normalize_or(Vec3::X),
        };
        (self.origin + at, way * random.between(self.speed))
    }
}

impl Instance {
    fn new(system: &System, place: Mat4, host: Option<u64>) -> Self {
        Instance {
            particles: Vec::new(),
            progress: vec![Progress::default(); system.emitters.len()],
            place,
            host,
            stopped: false,
            count: 0,
            noted: 0.0,
            children: vec![Vec::new(); system.children.len()],
        }
    }

    fn warm_up(&mut self, system: &System, world: &mut World) {
        // Coarser where there is a lot to do.
        let step = if system.most < 500 { STEP } else { 0.2 };
        for _ in 0..(system.start_time / step).ceil() as usize {
            self.tick(system, world, step, false);
        }
    }

    /// From this system to where its particles are.
    fn space(&self, system: &System, world: &World) -> Mat4 {
        if system.in_scene { world.object * self.place } else { Mat4::IDENTITY }
    }

    /// The points of a system, in the space of its particles. There is none for a mouse that
    /// isn't there.
    fn points(&self, system: &System, world: &World) -> [Option<Vec3>; POINTS] {
        let space = self.space(system, world);
        let back = std::cell::LazyCell::new(|| match system.in_scene {
            true => Mat4::IDENTITY,
            false => self.place.inverse() * world.back,
        });
        system.points.map(|point| match point.follows {
            Follows::Object => Some(space.transform_point3(point.at)),
            Follows::Scene => Some(back.transform_point3(point.at)),
            Follows::Mouse => world.mouse.map(|at| back.transform_point3(at + point.at)),
        })
    }

    /// Lets time pass, for what belongs to it only if `everything` is set.
    fn tick(&mut self, system: &System, world: &mut World, passed: f32, everything: bool) {
        let mut events = Events::default();
        let listens = !system.children.is_empty();
        self.particles.retain_mut(|p| {
            p.age += passed;
            let lives = p.age <= p.lifetime;
            if !lives && listens {
                events.died.push(p.position);
            }
            lives
        });
        let points = self.points(system, world);
        if !self.stopped {
            self.emit(system, world, &points, passed, &mut events);
        }
        for p in &mut self.particles {
            (p.size, p.color, p.alpha) = p.first;
        }
        let turned = match system.in_scene {
            true => Mat4::IDENTITY,
            false => world.object * self.place,
        };
        for operator in &system.operators {
            self.operate(operator, &points, &turned, world.clock, passed);
        }
        if let Renderer::Trail { length, segments, .. } = system.renderer {
            self.noted += passed;
            let pause = length / (segments - 1) as f32;
            if self.noted >= pause {
                self.noted %= pause;
                for p in &mut self.particles {
                    p.trail.truncate(segments - 1);
                    p.trail.insert(0, p.position);
                }
            }
        }
        if listens {
            self.tick_children(system, world, if everything { passed } else { 0.0 }, &events);
        }
    }

    fn emit(
        &mut self,
        system: &System,
        world: &mut World,
        points: &[Option<Vec3>; POINTS],
        passed: f32,
        events: &mut Events,
    ) {
        let space = self.space(system, world);
        for (emitter, progress) in system.emitters.iter().zip(&mut self.progress) {
            let count = emitter.count(progress, world.random, passed);
            let Some(from) = points[emitter.point] else { continue };
            let room = system.most.saturating_sub(self.particles.len());
            for _ in 0..count.min(room) {
                let (at, velocity) = emitter.place(world.random);
                let mut p = Particle {
                    id: self.count,
                    age: 0.0,
                    lifetime: 1.0,
                    position: from + space.transform_vector3(at),
                    velocity,
                    rotation: Vec3::ZERO,
                    spin: Vec3::ZERO,
                    size: 1.0,
                    color: system.color,
                    alpha: system.alpha,
                    first: Default::default(),
                    random: world.random.next(),
                    trail: Vec::new(),
                };
                for initializer in &system.initializers {
                    initialize(initializer, &mut p, points, self.count, world);
                }
                p.velocity = space.transform_vector3(p.velocity);
                p.lifetime = p.lifetime.max(0.001);
                p.first = (p.size, p.color, p.alpha);
                events.born.push((p.id, p.position));
                self.count += 1;
                self.particles.push(p);
            }
        }
    }

    fn operate(
        &mut self,
        operator: &Operator,
        points: &[Option<Vec3>; POINTS],
        turned: &Mat4,
        clock: f32,
        passed: f32,
    ) {
        let all = &mut self.particles;
        let slow = |drag: f32| 1.0 - (drag * passed).min(0.999_999_9);
        match *operator {
            Operator::Move { gravity, drag, in_scene } => {
                let gravity = match in_scene {
                    true => {
                        let back = turned.inverse().transform_vector3(gravity);
                        back.normalize_or_zero() * gravity.length()
                    }
                    false => gravity,
                };
                for p in all {
                    p.velocity += gravity * passed;
                    p.position += p.velocity * passed;
                    p.velocity *= slow(drag);
                }
            }
            Operator::Turn { force, drag } => {
                for p in all {
                    p.spin += force * passed;
                    p.rotation += p.spin * passed;
                    p.spin *= slow(drag);
                }
            }
            Operator::Fade { rise, fall } => {
                for p in all {
                    let age = p.age / p.lifetime;
                    if age < rise {
                        p.alpha *= age / rise;
                    }
                    if age > fall {
                        p.alpha *= 1.0 - progress([fall, 1.0], age);
                    }
                }
            }
            Operator::Size(change) => {
                all.iter_mut().for_each(|p| p.size *= change.at(p.age / p.lifetime));
            }
            Operator::Alpha(change) => {
                all.iter_mut().for_each(|p| p.alpha *= change.at(p.age / p.lifetime));
            }
            Operator::Color(Change { time, value: [from, to] }) => {
                for p in all {
                    p.color *= from.lerp(to, progress(time, p.age / p.lifetime));
                }
            }
            Operator::WaveAlpha(wave) => all.iter_mut().for_each(|p| p.alpha *= wave.at(p)),
            Operator::WaveSize(wave) => all.iter_mut().for_each(|p| p.size *= wave.at(p)),
            Operator::WavePosition { wave, mask } => {
                for p in all {
                    let frequency = wave.frequency(p.random);
                    let now = p.age + wave.phase(p.random);
                    let moved = |axis: f32| {
                        let now = now + axis * TAU * p.random;
                        (now * frequency).sin() - ((now - passed) * frequency).sin()
                    };
                    let moved = Vec3::new(moved(0.0), moved(1.0), moved(2.0));
                    p.position += moved * mask * mix(wave.scale, p.random);
                }
            }
            Operator::Pull { point, origin, strength, reach, gentle, delete } => {
                let Some(to) = points[point] else { return };
                for p in all {
                    let way = to + origin - p.position;
                    let distance = way.length();
                    if distance < 1e-30 || distance >= reach {
                        continue;
                    }
                    let mut push = (1.0 - distance / reach) * strength * passed;
                    if gentle {
                        push = push.min(distance);
                    }
                    p.velocity += way / distance * push;
                    if distance < delete {
                        p.lifetime = p.lifetime.min(p.age);
                    }
                }
            }
            Operator::Turbulence { scale, pace, speed, phase, mask } => {
                for p in all {
                    let at = p.position * scale + mix(phase, p.random) + clock * pace * scale;
                    // Far enough apart to have nothing to do with each other.
                    let push = [0.0, 101.3, 211.7].map(|n| noise3(at + n));
                    p.velocity += Vec3::from(push) * mask * mix(speed, p.random) * passed;
                }
            }
            Operator::Vortex { point, offset, axis, distance, speed } => {
                let Some(middle) = points[point] else { return };
                for p in all {
                    let way = p.position - middle - offset;
                    let way = way - axis * way.dot(axis);
                    let far = way.length();
                    let push = mix(speed, progress(distance, far));
                    p.velocity += way.normalize_or_zero().cross(axis) * push * passed;
                }
            }
        }
    }

    fn tick_children(&mut self, system: &System, world: &mut World, passed: f32, events: &Events) {
        // Where a child is that belongs to a place among the particles.
        let (place, back) = (self.place, world.back);
        let around = |at: Vec3| match system.in_scene {
            true => Mat4::from_translation(back.transform_point3(at)),
            false => place * Mat4::from_translation(at),
        };
        for (child, instances) in system.children.iter().zip(&mut self.children) {
            for instance in instances.iter_mut() {
                let Some(host) = instance.host else { continue };
                // Particles are in the order in which they appeared.
                match self.particles.binary_search_by_key(&host, |p| p.id) {
                    Ok(i) => instance.place = around(self.particles[i].position) * child.place,
                    Err(_) => (instance.host, instance.stopped) = (None, true),
                }
            }
            let mut start = |place, host, world: &mut World| {
                if instances.len() < child.most && world.random.next() < child.probability {
                    let mut instance = Instance::new(&child.system, place, host);
                    instance.warm_up(&child.system, world);
                    instances.push(instance);
                }
            };
            match child.starts {
                Starts::Always => {
                    if instances.is_empty() {
                        let mut instance = Instance::new(&child.system, place * child.place, None);
                        instance.warm_up(&child.system, world);
                        instances.push(instance);
                    }
                }
                Starts::WithParticle => {
                    for &(id, at) in &events.born {
                        start(around(at) * child.place, Some(id), world);
                    }
                }
                Starts::AtBirth => {
                    for &(_, at) in &events.born {
                        start(around(at) * child.place, None, world);
                    }
                }
                Starts::AtDeath => {
                    for &at in &events.died {
                        start(around(at) * child.place, None, world);
                    }
                }
            }
            if passed == 0.0 {
                continue;
            }
            for instance in instances.iter_mut() {
                instance.tick(&child.system, world, passed, true);
            }
            if child.starts != Starts::Always {
                instances.retain(|instance| instance.goes_on(&child.system));
            }
        }
    }

    /// Whether there is or will be something to see.
    fn goes_on(&self, system: &System) -> bool {
        let mut emitters = system.emitters.iter().zip(&self.progress);
        !self.particles.is_empty()
            || (!self.stopped && emitters.any(|(emitter, progress)| emitter.can_go_on(progress)))
            || self
                .children
                .iter()
                .zip(&system.children)
                .any(|(instances, child)| child.starts != Starts::Always && !instances.is_empty())
    }

    fn visit<'a>(
        &'a self,
        system: &System,
        index: usize,
        visit: &mut impl FnMut(usize, &Mat4, &'a [Particle], f32),
    ) {
        let phase = match system.renderer {
            Renderer::Trail { length, segments, .. } => {
                (self.noted * (segments - 1) as f32 / length).clamp(0.0, 1.0)
            }
            _ => 0.0,
        };
        visit(index, &self.place, &self.particles, phase);
        let mut next = index + 1;
        for (child, instances) in system.children.iter().zip(&self.children) {
            for instance in instances {
                instance.visit(&child.system, next, visit);
            }
            next += child.system.all().len();
        }
    }
}

fn initialize(
    initializer: &Initializer,
    p: &mut Particle,
    points: &[Option<Vec3>; POINTS],
    number: u64,
    world: &mut World,
) {
    let random = &mut *world.random;
    match initializer {
        Initializer::Lifetime(range) => p.lifetime *= pick(range, random),
        Initializer::Size(range) => p.size *= pick(range, random),
        Initializer::Alpha(range) => p.alpha *= pick(range, random),
        Initializer::Color(range) => {
            p.color *= range.min.lerp(range.max, random.next().powf(range.exponent));
        }
        Initializer::Velocity(range) => p.velocity += pick3(range, random),
        Initializer::Rotation(range) => p.rotation += pick3(range, random),
        Initializer::Spin(range) => p.spin += pick3(range, random),
        &Initializer::Wind { speed, forward, axis, scale, offset, pace, phase } => {
            let when = (random.between(phase) + world.clock) * pace;
            let turn = noise1(when) * PI * scale + offset;
            p.velocity += Quat::from_axis_angle(axis, turn) * forward * random.between(speed);
        }
        &Initializer::Between { points: [from, to], count, mirror } => {
            let (Some(from), Some(to)) = (points[from], points[to]) else { return };
            let last = (count - 1.0).max(1.0);
            let step = number as f32;
            let at = match mirror {
                true => last - ((step % (2.0 * last)) - last).abs(),
                false => step % (last + 1.0),
            };
            p.position += (to - from) * (at / last);
        }
        &Initializer::Around { point, axis, count } => {
            let Some(middle) = points[point] else { return };
            let turn = Quat::from_axis_angle(axis, TAU * (number as f32 / count).fract());
            p.position = middle + turn * (p.position - middle);
            p.velocity = turn * p.velocity;
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::files::Memory;
    use crate::scene::{Fields, Settings};

    const STILL: Surroundings = Surroundings { object: Mat4::IDENTITY, mouse: None };

    fn system(json: Value, more: &[(&str, Value)]) -> System {
        let mut files = Memory::default();
        files.insert("p.json", json.to_string());
        more.iter().for_each(|(name, json)| files.insert(*name, json.to_string()));
        let (json, settings) = (json!({}), Settings::default());
        System::read(&files, "p.json", Fields { json: &json, settings: &settings }, 5).unwrap()
    }

    /// The ages and places of particles of one of the systems.
    fn seen(simulation: &Simulation, system: usize) -> Vec<(f32, Vec3)> {
        let mut all = Vec::new();
        simulation.visit(|number, place, particles, _| {
            if number == system {
                let at = |p: &Particle| (p.age, place.transform_point3(p.position));
                all.extend(particles.iter().map(at));
            }
        });
        all
    }

    fn at(place: Vec3) -> Surroundings {
        Surroundings { object: Mat4::from_translation(place), mouse: Some(place.truncate()) }
    }

    /// Ten a second from one place, which live for two seconds and go to the right.
    fn stream() -> Value {
        json!({
            "material": "m.json", "maxcount": 1000,
            "emitter": [{"name": "sphererandom", "rate": 10, "distancemax": 0}],
            "initializer": [
                {"name": "lifetimerandom", "min": 2, "max": 2},
                {"name": "velocityrandom", "min": "100 0 0", "max": "100 0 0"}],
            "operator": [{"name": "movement"}],
        })
    }

    #[test]
    fn particles_come_move_and_go() {
        let mut simulation = Simulation::new(system(stream(), &[]), 1);
        simulation.advance(0.0, &STILL);
        assert_eq!(seen(&simulation, 0), []);
        for frame in 1..=300 {
            simulation.advance(f64::from(frame) / 60.0, &STILL);
        }
        let all = seen(&simulation, 0);
        assert!((19..=21).contains(&all.len()), "{}", all.len());
        for (age, at) in all {
            // They also move in the moment in which they appear.
            assert!(age <= 2.0 && (at.x - age * 100.0).abs() < 3.0, "{age} {at}");
        }
    }

    #[test]
    fn there_are_never_too_many() {
        let mut json = stream();
        json["maxcount"] = 7.into();
        json["starttime"] = 3.into();
        let mut simulation = Simulation::new(system(json, &[]), 1);
        simulation.advance(0.0, &STILL);
        assert_eq!(seen(&simulation, 0).len(), 7);
    }

    #[test]
    fn particles_stay_in_the_scene_only_if_they_should() {
        for (flags, left_behind) in [(0, false), (1, true)] {
            let mut json = stream();
            json["flags"] = flags.into();
            json["operator"] = json!([]);
            let mut simulation = Simulation::new(system(json, &[]), 1);
            simulation.advance(0.0, &at(Vec3::ZERO));
            simulation.advance(0.5, &at(Vec3::ZERO));
            simulation.advance(0.5, &at(Vec3::new(0.0, 50.0, 0.0)));
            let all = seen(&simulation, 0);
            assert!(!all.is_empty() && all.iter().all(|p| p.1 == Vec3::ZERO));
            simulation.advance(0.9, &at(Vec3::new(0.0, 50.0, 0.0)));
            let new = seen(&simulation, 0).iter().filter(|p| p.1.y == 50.0).count();
            assert_eq!(new > 0, left_behind);
        }
    }

    #[test]
    fn particles_can_follow_the_mouse() {
        let mut json = stream();
        json["operator"] = json!([]);
        json["controlpoint"] = json!([{"id": 0, "flags": 1}]);
        let mut simulation = Simulation::new(system(json, &[]), 1);
        simulation.advance(0.0, &STILL);
        simulation.advance(1.0, &STILL);
        assert_eq!(seen(&simulation, 0), []);
        let mouse = Surroundings { mouse: Some(Vec2::new(3.0, 4.0)), ..STILL };
        simulation.advance(2.0, &mouse);
        let all = seen(&simulation, 0);
        assert!(!all.is_empty() && all.iter().all(|p| p.1 == Vec3::new(3.0, 4.0, 0.0)));
    }

    #[test]
    fn particles_start_other_systems() {
        let mut json = stream();
        json["emitter"] = json!([{"name": "boxrandom", "rate": 0, "instantaneous": 1,
                                  "distancemax": 0}]);
        json["children"] = json!([
            {"name": "follow.json", "type": "eventfollow"},
            {"name": "death.json", "type": "eventdeath"}]);
        let mut child = json["emitter"].clone();
        child[0]["instantaneous"] = 3.into();
        let still = json!({"material": "m.json", "emitter": child, "initializer": [
            {"name": "lifetimerandom", "min": 1.2, "max": 1.2}]});
        let more = [("follow.json", still.clone()), ("death.json", still)];
        let mut simulation = Simulation::new(system(json, &more), 1);
        let mut counts = Vec::new();
        for step in 0..=40 {
            simulation.advance(f64::from(step) / 10.0, &STILL);
            let all = [0, 1, 2].map(|system| seen(&simulation, system));
            if step == 10 {
                let host = all[0][0].1;
                assert!(host.x > 90.0 && all[1].iter().all(|p| (p.1 - host).length() < 11.0));
            }
            if let Some(p) = all[2].first() {
                assert!((p.1.x - 200.0).abs() < 11.0);
            }
            if step % 10 == 5 {
                counts.push(all.map(|all| all.len()));
            }
        }
        assert_eq!(counts, [[1, 3, 0], [1, 0, 0], [0, 0, 3], [0, 0, 0]]);
    }
}

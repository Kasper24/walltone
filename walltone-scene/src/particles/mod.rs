//! Reads particle systems: snow, rain, dust, sparks and the like.

mod noise;
mod simulation;

use glam::{EulerRot, Mat4, Quat, Vec3};
use serde_json::Value;

use crate::files::Files;
use crate::scene::{Fields, Settings, numbers};
use crate::{Error, Result};
pub use simulation::{Particle, Simulation, Surroundings};

/// Systems can start others, which can start others. Broken ones never end.
const DEEPEST: usize = 4;
/// What a scene can ask for at most.
const MOST: f32 = 100_000.0;
const POINTS: usize = 8;

/// Something random: `min + random ^ exponent * (max - min)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range<T> {
    pub min: T,
    pub max: T,
    pub exponent: f32,
}

/// A kind of particle, and how it behaves.
#[derive(Clone, Debug)]
pub struct System {
    pub material: String,
    /// How many there can be at a time.
    pub most: usize,
    /// How fast time passes for it.
    pub pace: f32,
    /// How many seconds have already passed when it's first seen.
    pub start_time: f32,
    /// Where particles are is where they stay, even if what makes them moves.
    pub in_scene: bool,
    /// What is nearer looks larger.
    pub perspective: bool,
    pub frames: Frames,
    pub emitters: Vec<Emitter>,
    pub initializers: Vec<Initializer>,
    pub operators: Vec<Operator>,
    pub renderer: Renderer,
    pub points: [Point; POINTS],
    pub color: Vec3,
    pub alpha: f32,
    pub children: Vec<Child>,
}

/// How a picture with several frames is used.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frames {
    /// Every particle shows one frame, instead of all of them while it lives.
    pub random: bool,
    /// How often they are shown in a lifetime.
    pub repeat: f32,
    /// Whether one turns into the next softly.
    pub blend: bool,
}

/// Where particles appear.
#[derive(Clone, Debug)]
pub struct Emitter {
    pub shape: Shape,
    pub origin: Vec3,
    pub directions: Vec3,
    pub distance: [Vec3; 2],
    pub speed: [f32; 2],
    /// Particles a second.
    pub rate: f32,
    /// Particles that are there at once.
    pub burst: u32,
    pub delay: f32,
    /// Seconds until it stops. 0 is never.
    pub duration: f32,
    /// At most one in a frame.
    pub single: bool,
    /// Works in turns.
    pub turns: Option<Turns>,
    pub point: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// Only on one side of an axis where the sign isn't 0.
    Ball {
        sign: Vec3,
    },
    Box,
}

/// An emitter that works for a while, then rests for a while.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turns {
    pub work: [f32; 2],
    pub rest: [f32; 2],
    /// How many particles it makes in a turn. 0 is as many as it can.
    pub most: u32,
}

/// What a particle is like when it appears.
#[derive(Clone, Debug)]
pub enum Initializer {
    Lifetime(Range<f32>),
    Size(Range<f32>),
    Alpha(Range<f32>),
    Color(Range<Vec3>),
    Velocity(Range<Vec3>),
    Rotation(Range<Vec3>),
    Spin(Range<Vec3>),
    /// Blown in a direction that changes smoothly.
    Wind {
        speed: [f32; 2],
        forward: Vec3,
        axis: Vec3,
        scale: f32,
        offset: f32,
        pace: f32,
        phase: [f32; 2],
    },
    /// One after the other from one point to another.
    Between {
        points: [usize; 2],
        count: f32,
        mirror: bool,
    },
    /// One after the other around a point.
    Around {
        point: usize,
        axis: Vec3,
        count: f32,
    },
}

/// What happens to particles while they live.
#[derive(Clone, Debug)]
pub enum Operator {
    Move { gravity: Vec3, drag: f32, in_scene: bool },
    Turn { force: Vec3, drag: f32 },
    Fade { rise: f32, fall: f32 },
    Size(Change<f32>),
    Alpha(Change<f32>),
    Color(Change<Vec3>),
    WaveAlpha(Wave),
    WaveSize(Wave),
    WavePosition { wave: Wave, mask: Vec3 },
    Pull { point: usize, origin: Vec3, strength: f32, reach: f32, gentle: bool, delete: f32 },
    Turbulence { scale: f32, pace: f32, speed: [f32; 2], phase: [f32; 2], mask: Vec3 },
    Vortex { point: usize, offset: Vec3, axis: Vec3, distance: [f32; 2], speed: [f32; 2] },
}

/// Goes from one value to another while a particle gets older, from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change<T> {
    pub time: [f32; 2],
    pub value: [T; 2],
}

/// Goes up and down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wave {
    pub frequency: [f32; 2],
    pub scale: [f32; 2],
    pub phase: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Renderer {
    Sprite,
    /// Longer the faster it is.
    Streak {
        length: f32,
        longest: f32,
        shortest: f32,
    },
    /// A ribbon through all particles.
    Rope {
        pieces: usize,
    },
    /// A ribbon behind each particle.
    Trail {
        length: f32,
        segments: usize,
        pieces: usize,
    },
}

/// A place other things refer to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub at: Vec3,
    pub follows: Follows,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Follows {
    #[default]
    Object,
    Scene,
    Mouse,
}

/// A system that belongs to another.
#[derive(Clone, Debug)]
pub struct Child {
    pub system: System,
    pub starts: Starts,
    pub place: Mat4,
    pub probability: f32,
    /// How many there can be at a time.
    pub most: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Starts {
    /// Together with the system it belongs to.
    Always,
    /// With each particle, and moves with it.
    WithParticle,
    AtBirth,
    AtDeath,
}

/// What a scene changes about a system.
#[derive(Clone, Copy, Debug)]
struct Changes {
    count: f32,
    size: f32,
    lifetime: f32,
    speed: f32,
    alpha: f32,
    rate: f32,
    brightness: f32,
    color: Option<Vec3>,
    /// Older scenes get the colour twice.
    twice: bool,
    points: [Option<Vec3>; POINTS],
}

impl Changes {
    fn read(f: Fields, version: i64) -> Self {
        let json = f.json.get("instanceoverride").unwrap_or(&Value::Null);
        let f = Fields { json, settings: f.settings };
        let color = f.get("colorn").map(|_| f.vec3("colorn", Vec3::ONE));
        let old = || f.get("color").map(|_| f.vec3("color", Vec3::splat(255.0)) / 255.0);
        Changes {
            count: f.number("count", 1.0).max(0.0),
            size: f.number("size", 1.0),
            lifetime: f.number("lifetime", 1.0),
            speed: f.number("speed", 1.0),
            alpha: f.number("alpha", 1.0),
            rate: f.number("rate", 1.0),
            brightness: f.number("brightness", 1.0),
            color: color.or_else(old),
            twice: version < 5,
            points: std::array::from_fn(|i| {
                let key = format!("controlpoint{i}");
                f.get(&key).map(|_| f.vec3(&key, Vec3::ZERO))
            }),
        }
    }
}

fn pair(f: &Fields, keys: [&str; 2], standard: [f32; 2]) -> [f32; 2] {
    [f.number(keys[0], standard[0]), f.number(keys[1], standard[1])]
}

fn range(f: &Fields, min: f32, max: f32, by: f32) -> Range<f32> {
    let [min, max] = pair(f, ["min", "max"], [min, max]);
    Range { min: min * by, max: max * by, exponent: f.number("exponent", 1.0) }
}

fn range3(f: &Fields, min: Vec3, max: Vec3, by: f32) -> Range<Vec3> {
    let (min, max) = (f.vec3("min", min) * by, f.vec3("max", max) * by);
    Range { min, max, exponent: f.number("exponent", 1.0) }
}

/// A single number is how far something is turned on the screen.
fn angles(f: &Fields, key: &str, standard: Vec3) -> Vec3 {
    match f.get(key).map(|v| numbers(&v)).as_deref() {
        Some(&[z]) => Vec3::new(0.0, 0.0, z),
        _ => f.vec3(key, standard),
    }
}

fn point(f: &Fields, key: &str, standard: usize) -> usize {
    (f.number(key, standard as f32) as usize).min(POINTS - 1)
}

/// What needs sound stays silent without it.
fn needs_sound(f: &Fields) -> bool {
    f.number("audioprocessingmode", 0.0) != 0.0
}

fn emitter(f: &Fields, changes: &Changes) -> Option<Emitter> {
    let flags = f.number("flags", 0.0) as u32;
    let far = f.vec3("distancemax", Vec3::splat(256.0));
    let shape = match f.text("name")?.as_str() {
        "sphererandom" => Shape::Ball { sign: f.vec3("sign", Vec3::ZERO) },
        "boxrandom" => Shape::Box,
        _ => return None,
    };
    let rate = if needs_sound(f) { 0.0 } else { f.number("rate", 5.0) };
    let burst = if needs_sound(f) { 0.0 } else { f.number("instantaneous", 0.0) };
    let most = f.number("maxtoemitperperiod", 0.0) * changes.count;
    let turns = (flags & 4 != 0).then(|| Turns {
        work: pair(f, ["minperiodicduration", "maxperiodicduration"], [1.0; 2]),
        rest: pair(f, ["minperiodicdelay", "maxperiodicdelay"], [1.0; 2]),
        most: most.clamp(0.0, MOST) as u32,
    });
    let speed = pair(f, ["speedmin", "speedmax"], [0.0; 2]);
    Some(Emitter {
        shape,
        origin: f.vec3("origin", Vec3::ZERO),
        directions: f.vec3("directions", Vec3::new(1.0, 1.0, 0.0)),
        distance: [f.vec3("distancemin", Vec3::ZERO), far],
        speed: speed.map(|n| n * changes.speed),
        rate: (rate * changes.count).clamp(0.0, 1e6),
        burst: burst.clamp(0.0, MOST) as u32,
        delay: f.number("delay", 0.0),
        duration: f.number("duration", 0.0),
        single: flags & 2 != 0,
        turns,
        point: point(f, "controlpoint", 0),
    })
}

fn initializer(f: &Fields, changes: &Changes) -> Option<Initializer> {
    use Initializer::*;
    let whole = Vec3::splat(255.0);
    let turn = Vec3::new(0.0, 0.0, std::f32::consts::TAU);
    let exponent = f.number("exponent", 1.0);
    Some(match f.text("name")?.as_str() {
        "lifetimerandom" => Lifetime(range(f, 0.0, 1.0, changes.lifetime)),
        // A picture is drawn half as large as the editor says.
        "sizerandom" => Size(range(f, 5.0, 50.0, changes.size * 0.5)),
        "alpharandom" => Alpha(range(f, 0.05, 1.0, 1.0)),
        "colorrandom" => Color(range3(f, Vec3::ZERO, whole, 1.0 / 255.0)),
        "velocityrandom" => {
            let most = Vec3::new(32.0, 32.0, 0.0);
            Velocity(range3(f, -most, most, changes.speed))
        }
        "rotationrandom" => {
            let (min, max) = (angles(f, "min", Vec3::ZERO), angles(f, "max", turn));
            Rotation(Range { min, max, exponent })
        }
        "angularvelocityrandom" => {
            let most = Vec3::new(0.0, 0.0, 5.0);
            let (min, max) = (angles(f, "min", -most), angles(f, "max", most));
            Spin(Range { min: min * changes.speed, max: max * changes.speed, exponent })
        }
        "turbulentvelocityrandom" => Wind {
            speed: pair(f, ["speedmin", "speedmax"], [100.0, 250.0]).map(|n| n * changes.speed),
            forward: f.vec3("forward", Vec3::Y).normalize_or(Vec3::Y),
            axis: f.vec3("right", Vec3::Z).normalize_or(Vec3::Z),
            scale: f.number("scale", 1.0),
            offset: f.number("offset", 0.0),
            pace: f.number("timescale", 1.0),
            phase: pair(f, ["phasemin", "phasemax"], [0.0, 0.1]),
        },
        "mapsequencebetweencontrolpoints" => Between {
            points: [point(f, "controlpointstart", 0), point(f, "controlpointend", 1)],
            count: f.number("count", 32.0).max(1.0),
            mirror: f.text("limitbehavior").is_some_and(|name| name == "mirror"),
        },
        "mapsequencearoundcontrolpoint" => Around {
            point: point(f, "controlpoint", 0),
            axis: f.vec3("axis", Vec3::Z).normalize_or(Vec3::Z),
            count: f.number("count", 32.0).max(0.01),
        },
        _ => return None,
    })
}

fn operator(f: &Fields, changes: &Changes) -> Option<Operator> {
    use Operator::*;
    if needs_sound(f) {
        return None;
    }
    let speed = changes.speed;
    let flags = f.number("flags", 0.0) as u32;
    let flat = Vec3::new(1.0, 1.0, 0.0);
    let time = pair(f, ["starttime", "endtime"], [0.0, 1.0]);
    let change = || Change { time, value: pair(f, ["startvalue", "endvalue"], [1.0, 0.0]) };
    let wave = |fastest, scale| Wave {
        frequency: pair(f, ["frequencymin", "frequencymax"], [1.0, fastest]),
        scale: pair(f, ["scalemin", "scalemax"], scale),
        phase: pair(f, ["phasemin", "phasemax"], [0.0, std::f32::consts::TAU]),
    };
    Some(match f.text("name")?.as_str() {
        "movement" => Move {
            gravity: f.vec3("gravity", Vec3::ZERO) * speed,
            drag: f.number("drag", 0.0),
            in_scene: flags & 1 != 0,
        },
        "angularmovement" => {
            Turn { force: angles(f, "force", Vec3::ZERO) * speed, drag: f.number("drag", 0.0) }
        }
        "alphafade" => {
            Fade { rise: f.number("fadeintime", 0.5), fall: f.number("fadeouttime", 0.5) }
        }
        "sizechange" => Size(change()),
        "alphachange" => Alpha(change()),
        "colorchange" => {
            let value = [f.vec3("startvalue", Vec3::ONE), f.vec3("endvalue", Vec3::ZERO)];
            Color(Change { time, value })
        }
        "oscillatealpha" => WaveAlpha(wave(10.0, [0.0, 1.0])),
        "oscillatesize" => WaveSize(wave(10.0, [0.8, 1.2])),
        "oscillateposition" => {
            let mut wave = wave(5.0, [0.0, 10.0]);
            wave.frequency = wave.frequency.map(|n| n * speed);
            WavePosition { wave, mask: f.vec3("mask", flat) }
        }
        "controlpointattract" => Pull {
            point: point(f, "controlpoint", 0),
            origin: f.vec3("origin", f.vec3("offset", Vec3::ZERO)),
            strength: f.number("scale", 512.0) * speed,
            reach: f.number("threshold", 512.0),
            gentle: flags & 2 != 0,
            delete: if flags & 1 != 0 { f.number("deletethreshold", 0.0) } else { 0.0 },
        },
        "turbulence" => Turbulence {
            scale: f.number("scale", 0.01),
            pace: f.number("timescale", 20.0),
            speed: pair(f, ["speedmin", "speedmax"], [0.0, 1000.0]).map(|n| n * speed),
            phase: pair(f, ["phasemin", "phasemax"], [0.0; 2]),
            mask: f.vec3("mask", flat),
        },
        "vortex" => Vortex {
            point: point(f, "controlpoint", 0),
            offset: f.vec3("offset", Vec3::ZERO),
            axis: f.vec3("axis", Vec3::Z).normalize_or(Vec3::Z),
            distance: pair(f, ["distanceinner", "distanceouter"], [500.0, 650.0]),
            speed: pair(f, ["speedinner", "speedouter"], [2500.0, 0.0]).map(|n| n * speed),
        },
        _ => return None,
    })
}

fn renderer(f: &Fields) -> Renderer {
    let whole = |key, standard, most| f.number(key, standard).clamp(0.0, most) as usize;
    match f.text("name").as_deref() {
        Some("spritetrail") => Renderer::Streak {
            length: f.number("length", 0.05),
            longest: f.number("maxlength", 10.0),
            shortest: f.number("minlength", 0.0),
        },
        Some("rope") => Renderer::Rope { pieces: whole("subdivision", 0.0, 15.0) + 1 },
        Some("ropetrail") => Renderer::Trail {
            length: f.number("length", 1.0).max(0.001),
            segments: whole("segments", 4.0, 64.0).max(2),
            pieces: whole("subdivision", 1.0, 15.0) + 1,
        },
        _ => Renderer::Sprite,
    }
}

/// Hue, saturation and brightness, each from 0 to 1.
fn hsv(color: Vec3) -> Vec3 {
    let (most, least) = (color.max_element(), color.min_element());
    let range = most - least;
    if range < 1e-5 || most <= 0.0 {
        return Vec3::new(0.0, 0.0, most);
    }
    let hue = match color {
        c if c.x >= most => (c.y - c.z) / range,
        c if c.y >= most => (c.z - c.x) / range + 2.0,
        c => (c.x - c.y) / range + 4.0,
    };
    Vec3::new((hue / 6.0).rem_euclid(1.0), range / most, most)
}

fn rgb(hsv: Vec3) -> Vec3 {
    let part = |n: f32| {
        let k = (n + hsv.x * 6.0).rem_euclid(6.0);
        hsv.z - hsv.z * hsv.y * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    Vec3::new(part(5.0), part(3.0), part(1.0))
}

/// Gives a range of colours another middle, but keeps how much they differ.
fn recolor(range: &mut Range<Vec3>, wanted: Vec3) {
    let middle = (range.min + range.max) / 2.0;
    if (middle - wanted).abs().max_element() < 0.9 / 255.0 {
        return;
    }
    let (middle, wanted) = (hsv(middle), hsv(wanted));
    for color in [&mut range.min, &mut range.max] {
        let own = hsv(*color);
        let hue = if own.y >= 0.01 { own.x + wanted.x - middle.x } else { wanted.x };
        let rest = (own + wanted - middle).clamp(Vec3::ZERO, Vec3::ONE);
        *color = rgb(Vec3::new(hue.rem_euclid(1.0), rest.y, rest.z));
    }
}

impl System {
    /// Reads the system of an object, with what the scene changes about it.
    pub(crate) fn read(
        files: &dyn Files,
        path: &str,
        object: Fields,
        version: i64,
    ) -> Result<Self> {
        Self::load(files, path, object.settings, &Changes::read(object, version), 0)
    }

    fn load(
        files: &dyn Files,
        path: &str,
        settings: &Settings,
        changes: &Changes,
        depth: usize,
    ) -> Result<Self> {
        let json = files.json(path)?;
        let f = Fields { json: &json, settings };
        let list = |key| {
            let list = json.get(key).and_then(Value::as_array).into_iter().flatten();
            list.map(move |json| Fields { json, settings })
        };
        let flags = f.number("flags", 0.0) as u32;
        let mut points = [Point::default(); POINTS];
        for (i, f) in list("controlpoint").enumerate() {
            let Some(point) = points.get_mut(f.number("id", i as f32) as usize) else { continue };
            let flags = f.number("flags", 0.0) as u32;
            let mouse = flags & 1 != 0 || f.flag("locktopointer", false);
            point.at = f.vec3("offset", Vec3::ZERO);
            point.follows = match () {
                _ if mouse => Follows::Mouse,
                _ if flags & 2 != 0 => Follows::Scene,
                _ => Follows::Object,
            };
        }
        for (point, at) in points.iter_mut().zip(changes.points) {
            point.at = at.unwrap_or(point.at);
        }

        let recolored = flags & 8 == 0;
        let color = changes.color.filter(|_| recolored);
        let mut initializers: Vec<_> =
            list("initializer").filter_map(|f| initializer(&f, changes)).collect();
        for initializer in &mut initializers {
            if let (Initializer::Color(range), Some(color)) = (initializer, color) {
                recolor(range, color);
            }
        }
        let random = f.text("animationmode").is_some_and(|mode| mode == "randomframe");
        let children = list("children").filter(|_| depth < DEEPEST).filter_map(|f| {
            let inner = Changes { points: [None; POINTS], ..*changes };
            let system = Self::load(files, &f.text("name")?, settings, &inner, depth + 1).ok()?;
            let angles = f.vec3("angles", Vec3::ZERO);
            let turned = Quat::from_euler(EulerRot::ZYX, angles.z, angles.y, angles.x);
            let (scale, origin) = (f.vec3("scale", Vec3::ONE), f.vec3("origin", Vec3::ZERO));
            Some(Child {
                system,
                starts: match f.text("type").as_deref() {
                    Some("eventfollow") => Starts::WithParticle,
                    Some("eventspawn") => Starts::AtBirth,
                    Some("eventdeath") => Starts::AtDeath,
                    _ => Starts::Always,
                },
                place: Mat4::from_scale_rotation_translation(scale, turned, origin),
                probability: f.number("probability", 1.0),
                most: f.number("maxcount", 10.0).clamp(0.0, 1000.0) as usize,
            })
        });
        let no_material = || Error::new(format!("{path}: no material"));
        Ok(System {
            material: f.text("material").ok_or_else(no_material)?,
            most: f.number("maxcount", 100.0).clamp(0.0, MOST) as usize,
            pace: changes.rate.clamp(0.0, 100.0),
            start_time: f.number("starttime", 0.0).clamp(0.0, 600.0),
            in_scene: flags & 1 != 0,
            perspective: flags & 4 != 0,
            frames: Frames {
                random,
                repeat: f.number("sequencemultiplier", 1.0),
                blend: flags & 2 == 0 && !random,
            },
            emitters: list("emitter").filter_map(|f| emitter(&f, changes)).collect(),
            initializers,
            operators: list("operator").filter_map(|f| operator(&f, changes)).collect(),
            renderer: list("renderer").next().map_or(Renderer::Sprite, |f| renderer(&f)),
            points,
            color: color.filter(|_| changes.twice).unwrap_or(Vec3::ONE) * changes.brightness,
            alpha: changes.alpha,
            children: children.collect(),
        })
    }

    /// This system and all that belong to it, each before its children. This is also the order
    /// they are drawn in.
    pub fn all(&self) -> Vec<&System> {
        let mut all = vec![self];
        for child in &self.children {
            all.extend(child.system.all());
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::files::Memory;

    fn read(system: Value, changes: Value, version: i64) -> System {
        let mut files = Memory::default();
        files.insert("p.json", system.to_string());
        let (json, settings) = (json!({"instanceoverride": changes}), Settings::default());
        System::read(&files, "p.json", Fields { json: &json, settings: &settings }, version)
            .unwrap()
    }

    #[test]
    fn scenes_change_systems() {
        let json = json!({
            "material": "m.json", "flags": 4, "starttime": 2, "animationmode": "randomframe",
            "emitter": [{"name": "sphererandom", "rate": 10, "speedmin": 1, "speedmax": 2},
                        {"name": "boxrandom", "rate": 10, "audioprocessingmode": 1},
                        {"name": "something new"}],
            "initializer": [{"name": "sizerandom", "min": 10, "max": 20}],
            "controlpoint": [{"id": 1, "flags": 1}, {"id": 2, "flags": 2, "offset": "1 2 3"},
                             {"id": 99}]});
        let changes = json!({"count": 0.5, "size": 2, "speed": 3, "rate": 0.25, "alpha": 0.5,
                             "controlpoint1": "4 5 6"});
        let system = read(json, changes, 5);
        let [ball, silent] = &system.emitters[..] else { panic!("{:?}", system.emitters) };
        assert_eq!((ball.rate, ball.speed, silent.rate), (5.0, [3.0, 6.0], 0.0));
        assert_eq!((system.pace, system.alpha, system.start_time), (0.25, 0.5, 2.0));
        assert!(system.perspective && !system.in_scene && system.frames.random);
        let Initializer::Size(size) = &system.initializers[0] else { panic!("no size") };
        assert_eq!((size.min, size.max), (10.0, 20.0));
        let [_, a, b, ..] = system.points;
        assert_eq!(a, Point { at: Vec3::new(4.0, 5.0, 6.0), follows: Follows::Mouse });
        assert_eq!(b, Point { at: Vec3::new(1.0, 2.0, 3.0), follows: Follows::Scene });
    }

    #[test]
    fn a_new_colour_keeps_the_differences() {
        let json = json!({"material": "m.json", "initializer": [
            {"name": "colorrandom", "min": "200 0 0", "max": "100 0 0"}]});
        for (version, again) in [(4, Vec3::new(0.0, 0.0, 0.6)), (5, Vec3::ONE)] {
            let system = read(json.clone(), json!({"colorn": "0 0 0.6"}), version);
            let Initializer::Color(range) = &system.initializers[0] else { panic!("no colour") };
            let [more, less] = [range.min * 255.0, range.max * 255.0];
            assert!((more - Vec3::new(0.0, 0.0, 203.0)).abs().max_element() < 0.1, "{more}");
            assert!((less - Vec3::new(0.0, 0.0, 103.0)).abs().max_element() < 0.1, "{less}");
            assert_eq!(system.color, again);
        }
    }

    #[test]
    fn colours_survive_the_way_through_hues() {
        for color in [[0.2, 0.5, 0.9], [1.0, 0.1, 0.3], [0.4, 0.4, 0.4], [0.0, 1.0, 0.9]] {
            let color = Vec3::from(color);
            assert!((rgb(hsv(color)) - color).abs().max_element() < 1e-5);
        }
    }

    #[test]
    fn a_system_that_starts_itself_ends() {
        let json = json!({"material": "m.json", "children": [{"name": "p.json"}]});
        assert_eq!(read(json, Value::Null, 5).all().len(), DEEPEST + 1);
    }
}

//! Moves the bones of characters, which move the meshes around them.

use glam::{EulerRot, Mat4, Quat, Vec3};

use crate::model::{Mesh, Model, Pose};

/// How an object uses one of the animations of its model.
#[derive(Clone, Copy, Debug)]
pub struct Play {
    pub animation: u64,
    /// How fast it is.
    pub rate: f32,
    /// How much of it there is to see, from 0 to 1.
    pub blend: f32,
    /// On top of the others, instead of in their place.
    pub additive: bool,
}

/// A model with the animations that play.
#[derive(Debug)]
pub struct Puppet {
    pub model: Model,
    /// For each bone, the way back from where it rests.
    back: Vec<Mat4>,
    rest: Vec<Step>,
    playing: Vec<Playing>,
}

#[derive(Debug)]
struct Playing {
    play: Play,
    index: usize,
    /// The poses of each bone.
    bones: Vec<Vec<Step>>,
}

/// Where a bone is, seen from the one it belongs to.
#[derive(Clone, Copy, Debug)]
struct Step {
    position: Vec3,
    rotation: Quat,
    scale: Vec3,
}

impl Step {
    fn new(pose: &Pose) -> Self {
        let [x, y, z] = pose.rotation;
        Step {
            position: pose.position.into(),
            rotation: Quat::from_euler(EulerRot::ZYX, z, y, x),
            scale: pose.scale.into(),
        }
    }

    fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.position)
    }

    fn mix(&self, other: &Step, t: f32) -> Self {
        Step {
            position: self.position.lerp(other.position, t),
            rotation: self.rotation.slerp(other.rotation, t),
            scale: self.scale.lerp(other.scale, t),
        }
    }

    /// Adds a part of the way from one pose to another.
    fn add(&self, from: &Step, to: &Step, part: f32) -> Self {
        let turn = Quat::IDENTITY.slerp(from.rotation.inverse() * to.rotation, part);
        Step {
            position: self.position + (to.position - from.position) * part,
            rotation: self.rotation * turn,
            scale: self.scale + (to.scale - from.scale) * part,
        }
    }
}

/// Which frames are next to a time, and how far it is from the first to the second.
fn frames(mode: &str, length: u32, frame: f64) -> (usize, usize, f32) {
    let length = f64::from(length);
    if length < 1.0 || !frame.is_finite() {
        return (0, 0, 0.0);
    }
    let frame = match mode {
        "mirror" => length - (frame.rem_euclid(2.0 * length) - length).abs(),
        "single" => frame.clamp(0.0, length),
        _ => frame.rem_euclid(length),
    };
    let first = frame.floor();
    (first as usize, (first + 1.0).min(length) as usize, (frame - first) as f32)
}

impl Puppet {
    pub fn new(model: Model, plays: &[Play]) -> Self {
        let places: Vec<_> = model.bones.iter().map(|b| Mat4::from_cols_array(&b.place)).collect();
        let rest = places.iter().map(|place| {
            let (scale, rotation, position) = place.to_scale_rotation_translation();
            Step { position, rotation, scale }
        });
        let playing = plays.iter().filter_map(|play| {
            let index = model.animations.iter().position(|a| a.id == play.animation)?;
            let bones = model.animations[index].bones.iter();
            let bones = bones.map(|poses| poses.iter().map(Step::new).collect()).collect();
            Some(Playing { play: *play, index, bones })
        });
        Puppet {
            rest: rest.collect(),
            playing: playing.collect(),
            back: world(&model, &places).iter().map(Mat4::inverse).collect(),
            model,
        }
    }

    /// Those that show the picture of the layer.
    pub fn meshes(&self) -> impl Iterator<Item = &Mesh> {
        self.model.meshes.iter().filter(|mesh| mesh.has_picture())
    }

    /// How many bones move its meshes.
    pub fn bone_count(&self) -> usize {
        if self.meshes().all(Mesh::has_bones) { self.model.bones.len() } else { 0 }
    }

    pub fn moves(&self) -> bool {
        self.playing.iter().any(|p| p.play.rate != 0.0 && self.model.animations[p.index].length > 0)
    }

    /// Whether some of its parts can disappear.
    pub fn fades(&self) -> bool {
        self.playing.iter().any(|p| !self.model.animations[p.index].opacity.is_empty())
    }

    fn frames(&self, playing: &Playing, time: f64) -> (usize, usize, f32) {
        let about = &self.model.animations[playing.index];
        let frame = time * f64::from(playing.play.rate) * f64::from(about.fps);
        frames(&about.mode, about.length, frame)
    }

    /// Where the bones are at a time, in seconds since the scene started.
    fn bones(&self, time: f64) -> Vec<Mat4> {
        let mut steps = self.rest.clone();
        // What is added needs something to start from, which is the beginning of the first one.
        if let Some(first) = self.playing.first().filter(|first| first.play.additive) {
            for (step, poses) in steps.iter_mut().zip(&first.bones) {
                *step = poses.first().copied().unwrap_or(*step);
            }
        }
        for playing in &self.playing {
            let (a, b, t) = self.frames(playing, time);
            for (step, poses) in steps.iter_mut().zip(&playing.bones) {
                let (Some(from), Some(to)) = (poses.get(a), poses.get(b)) else { continue };
                let pose = from.mix(to, t);
                *step = match playing.play.additive {
                    true => step.add(&poses[0], &pose, playing.play.blend),
                    false => step.mix(&pose, playing.play.blend),
                };
            }
        }
        world(&self.model, &steps.iter().map(Step::matrix).collect::<Vec<_>>())
    }

    /// How far each bone has moved everything around it from where it rests.
    pub fn moved(&self, time: f64) -> Vec<Mat4> {
        self.bones(time).iter().zip(&self.back).map(|(bone, back)| *bone * *back).collect()
    }

    /// How visible what belongs to each bone is.
    pub fn opacity(&self, time: f64) -> Vec<f32> {
        let mut opacity = vec![1.0; self.model.bones.len()];
        for playing in &self.playing {
            let (a, b, t) = self.frames(playing, time);
            let tracks = &self.model.animations[playing.index].opacity;
            for (opacity, track) in opacity.iter_mut().zip(tracks) {
                let (Some(from), Some(to)) = (track.get(a), track.get(b)) else { continue };
                let wanted = from + (to - from) * t;
                *opacity *= 1.0 + (wanted - 1.0) * playing.play.blend;
            }
        }
        opacity
    }

    /// Where something is that is fixed to one of its places.
    pub fn attachment(&self, name: &str, time: f64) -> Option<Mat4> {
        let attachment = self.model.attachments.iter().find(|a| a.name == name)?;
        Some(self.bones(time)[attachment.bone] * Mat4::from_cols_array(&attachment.place))
    }
}

/// From places relative to other bones to places in the model. Bones come after the one they
/// belong to.
fn world(model: &Model, places: &[Mat4]) -> Vec<Mat4> {
    let mut all: Vec<Mat4> = Vec::with_capacity(places.len());
    for (bone, place) in model.bones.iter().zip(places) {
        all.push(bone.parent.map_or(*place, |parent| all[parent] * *place));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Animation, Attachment, Bone};

    fn at(x: f32, turn: f32) -> Pose {
        Pose { position: [x, 0.0, 0.0], rotation: [0.0, 0.0, turn], scale: [1.0; 3] }
    }

    /// An arm of two bones, each 10 long, with an animation that moves the first one and another
    /// one that turns it.
    fn puppet(plays: &[Play]) -> Puppet {
        let bone = |parent| Bone {
            name: String::new(),
            parent,
            place: Step::new(&at(10.0, 0.0)).matrix().to_cols_array(),
            physics: String::new(),
        };
        let animation = |id, first: [Pose; 3]| Animation {
            id,
            name: String::new(),
            mode: "loop".into(),
            fps: 2.0,
            length: 2,
            bones: vec![first.to_vec(), vec![at(10.0, 0.0); 3]],
            opacity: Vec::new(),
            events: Vec::new(),
        };
        let quarter = std::f32::consts::FRAC_PI_2;
        let model = Model {
            meshes: Vec::new(),
            bones: vec![bone(None), bone(Some(0))],
            attachments: vec![Attachment {
                name: "hand".into(),
                bone: 1,
                place: Mat4::from_translation(Vec3::X).to_cols_array(),
            }],
            animations: vec![
                animation(1, [at(10.0, 0.0), at(30.0, 0.0), at(10.0, 0.0)]),
                animation(2, [at(10.0, 0.0), at(10.0, quarter), at(10.0, 0.0)]),
            ],
        };
        Puppet::new(model, plays)
    }

    fn play(animation: u64) -> Play {
        Play { animation, rate: 1.0, blend: 1.0, additive: false }
    }

    fn hand(puppet: &Puppet, time: f64) -> Vec3 {
        (puppet.attachment("hand", time).unwrap().w_axis.truncate() * 1000.0).round() / 1000.0
    }

    #[test]
    fn bones_take_others_with_them() {
        let still = puppet(&[]);
        assert!(!still.moves());
        assert_eq!(still.moved(1.0), [Mat4::IDENTITY; 2]);
        assert_eq!(hand(&still, 1.0), Vec3::new(21.0, 0.0, 0.0));
        let turned = puppet(&[play(2)]);
        assert!(turned.moves());
        assert_eq!(hand(&turned, 0.5), Vec3::new(10.0, 11.0, 0.0));
        assert_eq!(hand(&turned, 1.0), hand(&turned, 0.0));
        let moved = turned.moved(0.5)[1].transform_point3(Vec3::new(21.0, 0.0, 0.0));
        assert!((moved - Vec3::new(10.0, 11.0, 0.0)).length() < 1e-4);
    }

    #[test]
    fn animations_add_up_or_replace_each_other() {
        let both = |additive, blend| puppet(&[play(1), Play { additive, blend, ..play(2) }]);
        assert_eq!(hand(&both(true, 1.0), 0.5), Vec3::new(30.0, 11.0, 0.0));
        assert_eq!(hand(&both(false, 1.0), 0.5), Vec3::new(10.0, 11.0, 0.0));
        assert_eq!(hand(&both(true, 0.0), 0.5), Vec3::new(41.0, 0.0, 0.0));
        let alone = puppet(&[Play { additive: true, ..play(1) }]);
        assert_eq!(hand(&alone, 0.5), Vec3::new(41.0, 0.0, 0.0));
        let slow = puppet(&[Play { rate: 0.5, ..play(1) }]);
        assert_eq!(hand(&slow, 0.5), Vec3::new(31.0, 0.0, 0.0));
    }

    #[test]
    fn animations_start_again_or_turn_around() {
        assert_eq!(frames("loop", 10, 12.25), (2, 3, 0.25));
        assert_eq!(frames("loop", 10, 9.5), (9, 10, 0.5));
        assert_eq!(frames("mirror", 10, 12.25), (7, 8, 0.75));
        assert_eq!(frames("single", 10, 99.0), (10, 10, 0.0));
        assert_eq!(frames("loop", 0, 5.0), (0, 0, 0.0));
    }
}

//! Works out how a scene is drawn: which picture goes where, in which order.
//!
//! A layer without effects is drawn straight into the scene. With effects it is first drawn into
//! a picture of its own, each effect then turns one picture into the next, and the last one
//! draws into the scene.

use std::collections::{BTreeMap, HashMap, HashSet};

use glam::{Mat4, Vec2, Vec3, Vec4};

use super::particles::Look;
use crate::files::Files;
use crate::material::{self, Action, Effect, Pass};
use crate::particles::System;
use crate::puppet::Puppet;
use crate::scene::{Layer, Scene};

/// Index into [`Plan::targets`].
pub type TargetId = usize;
/// The picture the scene is drawn into.
pub const SCENE: TargetId = 0;
/// What the scene looked like a moment ago, for what reworks what is behind it.
pub const BEHIND: TargetId = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    Rgba8,
    Rg8,
    R8,
    Rgba16Float,
    Rg16Float,
    R16Float,
}

impl PixelFormat {
    fn new(name: &str) -> Self {
        match name {
            "rg88" => PixelFormat::Rg8,
            "r8" => PixelFormat::R8,
            "rgba16161616f" => PixelFormat::Rgba16Float,
            "rg1616f" => PixelFormat::Rg16Float,
            "r16f" => PixelFormat::R16Float,
            _ => PixelFormat::Rgba8,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub size: [u32; 2],
    pub format: PixelFormat,
}

/// How a result is put over what is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Blend {
    Replace,
    Over,
    Add,
}

impl Blend {
    fn new(name: &str) -> Self {
        match name {
            "translucent" => Blend::Over,
            "additive" => Blend::Add,
            _ => Blend::Replace,
        }
    }
}

/// What a shader's positions are turned into.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum View {
    /// The layer fills the picture that is drawn into.
    Fill,
    /// The layer at its place in the scene.
    Place,
    /// Particles, which are where they are.
    Particles,
}

/// One round of drawing.
#[derive(Clone, Debug)]
pub struct Draw {
    pub pass: Pass,
    pub target: TargetId,
    pub blend: Blend,
    pub view: View,
    /// The result of the step before, and the picture for slot 0 if nothing else is said.
    pub previous: Option<TargetId>,
    /// Pictures by name that only make sense here.
    pub names: HashMap<String, TargetId>,
    /// Pictures by slot, which win over those of the pass.
    pub inputs: BTreeMap<u32, String>,
    /// The layer it belongs to.
    pub layer: Option<usize>,
    /// Shows the mesh of the layer instead of a rectangle.
    pub mesh: bool,
    /// The particles it shows.
    pub particles: Option<Particles>,
    /// Colour and opacity of the layer, where they apply.
    pub color: Vec4,
    /// Start from an empty picture.
    pub clear: bool,
}

#[derive(Clone, Debug)]
pub enum Step {
    Draw(Box<Draw>),
    Copy { from: TargetId, to: TargetId },
    Swap(TargetId, TargetId),
}

/// A layer that is drawn.
#[derive(Clone, Debug)]
pub struct Placed {
    /// Index into [`Scene::objects`].
    pub object: usize,
    pub size: Vec2,
    pub anchor: Vec2,
    pub fullscreen: bool,
    pub no_padding: bool,
}

/// Particles of one kind.
#[derive(Clone, Copy, Debug)]
pub struct Particles {
    /// Index into [`Plan::crowds`].
    pub crowd: usize,
    /// Which of the systems of the crowd it is.
    pub system: usize,
    pub look: Look,
}

#[derive(Debug, Default)]
pub struct Plan {
    pub targets: Vec<Target>,
    pub layers: Vec<Placed>,
    /// Objects made of particles.
    pub crowds: Vec<usize>,
    pub steps: Vec<Step>,
    pub problems: Vec<String>,
}

struct Planner<'a> {
    files: &'a dyn Files,
    scene: &'a Scene,
    screen: Vec2,
    largest: u32,
    plan: Plan,
    /// Pictures that layers can share, because each writes them before it reads them.
    shared: HashMap<(String, [u32; 2], PixelFormat), TargetId>,
    /// Layers whose picture other layers use.
    wanted: HashSet<i64>,
    /// Where those pictures are.
    results: HashMap<i64, TargetId>,
    /// The last round of layers that are ready before it's their turn.
    waiting: HashMap<usize, Step>,
    started: HashSet<usize>,
}

/// The layer in a name like `_rt_imageLayerComposite_12_a`.
fn layer_of(name: &str) -> Option<i64> {
    name.strip_prefix("_rt_imageLayerComposite_")?.split('_').next()?.parse().ok()
}

/// The size of a picture file.
pub type SizeOf<'a> = &'a dyn Fn(&str) -> Option<Vec2>;

pub fn plan(files: &dyn Files, scene: &Scene, screen: Vec2, largest: u32, size_of: SizeOf) -> Plan {
    let size = [screen.x as u32, screen.y as u32];
    let whole = Target { size, format: PixelFormat::Rgba8 };
    let mut wanted = HashSet::new();
    for object in &scene.objects {
        let changes = object.layer.iter().flat_map(|l| &l.effects).flat_map(|(_, c)| c);
        let textures = changes.filter_map(|c| c.get("textures")?.as_array()).flatten();
        let ids = textures.filter_map(|t| layer_of(t.as_str()?));
        wanted.extend(ids.filter(|&id| id != object.id));
    }
    let mut p = Planner {
        files,
        scene,
        screen,
        largest,
        plan: Plan { targets: vec![whole, whole], ..Plan::default() },
        shared: HashMap::new(),
        wanted,
        results: HashMap::new(),
        waiting: HashMap::new(),
        started: HashSet::new(),
    };
    for index in 0..scene.objects.len() {
        p.object(index, size_of);
        p.plan.steps.extend(p.waiting.remove(&index));
    }
    p.glow();
    p.plan
}

impl Planner<'_> {
    fn add_target(&mut self, size: [u32; 2], format: PixelFormat) -> TargetId {
        self.plan.targets.push(Target { size, format });
        self.plan.targets.len() - 1
    }

    fn shared_target(&mut self, name: &str, size: [u32; 2], format: PixelFormat) -> TargetId {
        let key = (name.to_owned(), size, format);
        if let Some(&id) = self.shared.get(&key) {
            return id;
        }
        let id = self.add_target(size, format);
        self.shared.insert(key, id);
        id
    }

    fn pixels(&self, size: Vec2) -> [u32; 2] {
        let largest = self.largest as f32;
        let fit = (largest / size.max_element()).min(1.0);
        let size = (size * fit).round().clamp(Vec2::ONE, Vec2::splat(largest));
        [size.x as u32, size.y as u32]
    }

    fn object(&mut self, index: usize, size_of: SizeOf) {
        if !self.started.insert(index) {
            return;
        }
        let object = &self.scene.objects[index];
        let shown = self.scene.shown(object);
        if let Some(system) = object.particles.as_ref().filter(|_| shown) {
            self.particles(index, system);
        }
        let Some(layer) = &object.layer else { return };
        if !shown && !self.wanted.contains(&object.id) {
            return;
        }
        // Pictures of other layers have to be there first.
        for id in &object.dependencies {
            if let Some(other) = self.scene.objects.iter().position(|o| o.id == *id) {
                self.object(other, size_of);
            }
        }
        if let Err(e) = self.layer(index, layer, shown, size_of) {
            self.plan.problems.push(format!("layer {} ({}): {e}", object.id, object.name));
        }
    }

    fn particles(&mut self, index: usize, system: &System) {
        self.plan.crowds.push(index);
        let crowd = self.plan.crowds.len() - 1;
        for (number, system) in system.all().into_iter().enumerate() {
            let pass = match material::read(self.files, &system.material) {
                Ok(passes) => passes.into_iter().next(),
                Err(e) => {
                    self.plan
                        .problems
                        .push(format!("particles {}: {e}", self.scene.objects[index].id));
                    None
                }
            };
            let Some(mut pass) = pass else { continue };
            let look = Look::new(self.files, system, &mut pass);
            self.plan.steps.push(Step::Draw(Box::new(Draw {
                blend: Blend::new(&pass.blending),
                pass,
                target: SCENE,
                view: View::Particles,
                previous: None,
                names: HashMap::new(),
                inputs: BTreeMap::new(),
                layer: None,
                mesh: false,
                particles: Some(Particles { crowd, system: number, look }),
                color: Vec4::ONE,
                clear: false,
            })));
        }
    }

    fn layer(
        &mut self,
        index: usize,
        layer: &Layer,
        shown: bool,
        size_of: SizeOf,
    ) -> crate::Result<()> {
        let object = &self.scene.objects[index];
        let model = &layer.model;
        let mut passes = material::read(self.files, &model.material)?;
        if passes.is_empty() {
            return Ok(());
        }
        let mut base = passes.swap_remove(0);
        base.customize(&layer.instance);
        let picture = base.textures.get(&0).filter(|_| !model.passthrough);
        let own = picture.and_then(|name| size_of(name));
        let size = match own.filter(|_| model.autosize).or(layer.size).or(model.size).or(own) {
            Some(size) if !model.fullscreen => size,
            _ => self.screen,
        };
        let placed = Placed {
            object: index,
            size,
            anchor: layer.anchor,
            fullscreen: model.fullscreen,
            no_padding: model.no_padding || model.passthrough,
        };
        self.plan.layers.push(placed);
        let layer_index = self.plan.layers.len() - 1;

        let color = layer.color.extend(layer.alpha);
        let over = Blend::new(&base.blending);
        let wanted = self.wanted.contains(&object.id);
        // Some shaders, like those of plain colours, can't mix in other ways themselves.
        let can_mix = || {
            let code = self.files.read(&format!("shaders/{}.frag", base.shader));
            let code = code.unwrap_or_default();
            !model.passthrough && code.windows(9).any(|word| word == b"BLENDMODE")
        };
        let mixed_later = layer.blend_mode != 0 && !can_mix();
        let mut effects = Vec::new();
        for (path, changes) in &layer.effects {
            match Effect::read(self.files, path, changes) {
                Ok(effect) => effects.push(effect),
                Err(e) => self.plan.problems.push(format!("layer {}: {e}", object.id)),
            }
        }
        let is_main =
            |step: &material::Step| step.target.is_none() && matches!(step.action, Action::Draw(_));
        let puppet = layer.puppet.as_ref().filter(|_| !model.passthrough && !model.fullscreen);
        if layer.puppet.is_none() && model.puppet.is_some() {
            self.plan.problems.push(format!("layer {}: its mesh can't be read", object.id));
        }
        let mesh = puppet.is_some();
        let mains = effects.iter().flat_map(|e| &e.steps).filter(|s| is_main(s)).count();
        let draw = |pass, target, view| Draw {
            pass,
            target,
            blend: Blend::Replace,
            view,
            previous: None,
            names: HashMap::new(),
            inputs: BTreeMap::new(),
            layer: Some(layer_index),
            mesh: false,
            particles: None,
            color: Vec4::ONE,
            clear: false,
        };

        if mains == 0 && !wanted && !mixed_later {
            // Showing what is behind unchanged would do nothing.
            if !model.passthrough {
                set_blend_mode(&mut base, layer.blend_mode);
                puppet.iter().for_each(|puppet| add_bones(&mut base, puppet));
                let draw = Draw { blend: over, color, mesh, ..draw(base, SCENE, View::Place) };
                self.plan.steps.push(Step::Draw(Box::new(draw)));
            }
            return Ok(());
        }

        let pixels = self.pixels(size);
        let mut buffers = [0; 2];
        for (buffer, name) in buffers.iter_mut().zip(["a", "b"]) {
            *buffer = match wanted {
                true => self.add_target(pixels, PixelFormat::Rgba8),
                false => self.shared_target(name, pixels, PixelFormat::Rgba8),
            };
        }
        // A layer that reworks what is behind it finds that with its place in the scene.
        let view = if model.passthrough { View::Place } else { View::Fill };
        if !model.passthrough {
            // Light it as if it was in the scene already.
            base.overrides.insert("PRELIGHTING".into(), 1);
        }
        if model.passthrough && !layer.copy_background {
            base.overrides.insert("CLEARALPHA".into(), 1);
        }
        let first = Draw { color, clear: true, ..draw(base, buffers[0], view) };
        self.plan.steps.push(Step::Draw(Box::new(first)));
        let mut current = 0;
        // Mixing colours needs a round of its own, and so does a picture that others use. Effects
        // work on flat pictures, so what is drawn on a mesh has to be finished too.
        let extra = layer.blend_mode != 0 || wanted || mesh;
        let mut left = mains;
        for effect in &effects {
            let mut names = HashMap::new();
            for buffer in &effect.buffers {
                let whole = Vec2::new(pixels[0] as f32, pixels[1] as f32);
                let scale = buffer.fit.map_or(buffer.scale, |fit| whole.max_element() / fit);
                let size = self.pixels(whole / scale);
                let format = PixelFormat::new(&buffer.format);
                let id = match buffer.unique {
                    true => self.add_target(size, format),
                    false => self.shared_target(&buffer.name, size, format),
                };
                names.insert(buffer.name.clone(), id);
            }
            for step in &effect.steps {
                let target = step.target.as_ref().map(|name| names.get(name).copied());
                let pass = match &step.action {
                    Action::Draw(pass) => pass.clone(),
                    Action::Command { name, source } => {
                        if let (Some(Some(to)), Some(&from)) = (target, names.get(source)) {
                            self.plan.steps.push(match name.as_str() {
                                "swap" => Step::Swap(from, to),
                                _ => Step::Copy { from, to },
                            });
                        }
                        continue;
                    }
                };
                let mut names = names.clone();
                for name in pass.textures.values() {
                    let Some(id) = layer_of(name) else { continue };
                    // The layer's own picture goes by such a name too.
                    let own = (id == object.id).then_some(buffers[current]);
                    if let Some(picture) = own.or(self.results.get(&id).copied()) {
                        names.insert(name.clone(), picture);
                    }
                }
                let mut draw = Draw {
                    previous: Some(buffers[current]),
                    names,
                    inputs: step.inputs.clone(),
                    ..draw(pass, SCENE, View::Fill)
                };
                match target {
                    Some(Some(id)) => draw.target = id,
                    // A picture that doesn't exist.
                    Some(None) => continue,
                    None => {
                        left -= 1;
                        if left == 0 && !extra {
                            if !shown {
                                return Ok(());
                            }
                            (draw.view, draw.blend) = (View::Place, over);
                        } else {
                            current = 1 - current;
                            draw.target = buffers[current];
                        }
                    }
                }
                self.plan.steps.push(Step::Draw(Box::new(draw)));
            }
        }
        if extra {
            self.results.insert(object.id, buffers[current]);
            if shown {
                let mut pass = material::read(self.files, "materials/util/effectpassthrough.json")?
                    .into_iter()
                    .next()
                    .ok_or_else(|| crate::Error::new("effectpassthrough.json is empty"))?;
                set_blend_mode(&mut pass, layer.blend_mode);
                puppet.iter().for_each(|puppet| add_bones(&mut pass, puppet));
                let previous = Some(buffers[current]);
                let blend = if layer.blend_mode == 0 { over } else { Blend::Replace };
                let draw = Draw { previous, blend, mesh, ..draw(pass, SCENE, View::Place) };
                self.waiting.insert(index, Step::Draw(Box::new(draw)));
            }
        }
        Ok(())
    }

    /// Lets bright parts of the finished scene glow. Scenes made for HDR glow like this too,
    /// as they do in Wallpaper Engine unless its post-processing is set to "Ultra".
    fn glow(&mut self) {
        let Some(bloom) = self.scene.bloom else { return };
        let small = |by| self.pixels(self.screen / by);
        let (quarter, eighth) = (small(4.0), small(8.0));
        let steps = [
            ("downsample_quarter_bloom", quarter, "_rt_4FrameBuffer"),
            ("downsample_eighth_blur_v", eighth, "_rt_8FrameBuffer"),
            ("blur_h_bloom", eighth, "_rt_Bloom"),
            ("combine_ldr", [0; 2], ""),
        ];
        let mut names = HashMap::new();
        for (name, size, target) in steps {
            let passes = material::read(self.files, &format!("materials/util/{name}.json"));
            let Some(mut pass) = passes.ok().and_then(|p| p.into_iter().next()) else { return };
            let tint: Vec3 = bloom.tint;
            pass.constants.insert("bloomstrength".into(), bloom.strength.into());
            pass.constants.insert("bloomthreshold".into(), bloom.threshold.into());
            let tint = format!("{} {} {}", tint.x, tint.y, tint.z);
            pass.constants.insert("bloomtint".into(), tint.into());
            let id = match target {
                "" => SCENE,
                _ => self.add_target(size, PixelFormat::Rgba8),
            };
            self.plan.steps.push(Step::Draw(Box::new(Draw {
                pass,
                target: id,
                blend: Blend::Replace,
                view: View::Fill,
                previous: None,
                names: names.clone(),
                inputs: BTreeMap::new(),
                layer: None,
                mesh: false,
                particles: None,
                color: Vec4::ONE,
                clear: false,
            })));
            names.insert(target.to_owned(), id);
        }
    }
}

fn set_blend_mode(pass: &mut Pass, mode: i64) {
    if mode != 0 {
        pass.overrides.insert("BLENDMODE".into(), mode);
    }
}

/// Says which bones move what the pass draws.
fn add_bones(pass: &mut Pass, puppet: &Puppet) {
    let bones = puppet.bone_count() as i64;
    if bones > 0 {
        pass.overrides.insert("SKINNING".into(), 1);
        pass.overrides.insert("BONECOUNT".into(), bones);
        if puppet.fades() {
            pass.overrides.insert("SKINNING_ALPHA".into(), 1);
        }
    }
}

impl Placed {
    /// From the corners of the layer, -1 to 1, to its own units. Layers that cover the screen
    /// have no other units.
    pub fn corners(&self) -> Mat4 {
        if self.fullscreen {
            return Mat4::IDENTITY;
        }
        let middle = -self.anchor * self.size;
        let half = (self.size / 2.0).extend(1.0);
        Mat4::from_translation(middle.extend(0.0)) * Mat4::from_scale(half)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::files::Memory;
    use crate::scene::Settings;

    fn plan_of(objects: Value) -> Plan {
        let mut files = Memory::default();
        let mut add = |name: &str, json: Value| files.insert(name, json.to_string());
        add("scene.json", json!({"objects": objects}));
        add("models/a.json", json!({"material": "materials/a.json"}));
        add("models/behind.json", json!({"material": "materials/a.json", "passthrough": true}));
        for (name, blending) in [("a", "translucent"), ("e", "normal")] {
            let pass = json!({"shader": name, "blending": blending, "textures": [name]});
            add(&format!("materials/{name}.json"), json!({"passes": [pass]}));
        }
        add("child.json", json!({"material": "materials/e.json"}));
        let children = json!([{"name": "child.json"}]);
        add("snow.json", json!({"material": "materials/a.json", "children": children}));
        add("e.json", json!({"passes": [{"material": "materials/e.json"}]}));
        let pass = json!({"shader": "last", "blending": "normal"});
        add("materials/util/effectpassthrough.json", json!({"passes": [pass]}));
        let scene = Scene::read(&files, &Settings::default()).unwrap();
        plan(&files, &scene, Vec2::new(200.0, 100.0), 4096, &|_| None)
    }

    /// Shader, target and view of each round.
    fn rounds(plan: &Plan) -> Vec<(&str, TargetId, View)> {
        assert_eq!(plan.problems, [""; 0]);
        let draws = plan.steps.iter().filter_map(|step| match step {
            Step::Draw(draw) => Some((draw.pass.shader.as_str(), draw.target, draw.view)),
            _ => None,
        });
        draws.collect()
    }

    #[test]
    fn the_last_effect_draws_into_the_scene() {
        let plan = plan_of(json!([
            {"id": 1, "image": "models/a.json", "size": "10 20"},
            {"id": 2, "image": "models/a.json", "size": "10 20",
             "effects": [{"file": "e.json"}, {"file": "e.json"}]}]));
        let [a, b] = [2, 3];
        assert_eq!(
            rounds(&plan),
            [
                ("a", SCENE, View::Place),
                ("a", a, View::Fill),
                ("e", b, View::Fill),
                ("e", SCENE, View::Place),
            ]
        );
        assert_eq!(plan.targets[a].size, [10, 20]);
        assert_eq!(plan.targets.len(), 4);
    }

    #[test]
    fn layers_behind_which_nothing_changes_are_left_out() {
        let plan = plan_of(json!([
            {"id": 1, "image": "models/behind.json", "size": "10 20"},
            {"id": 2, "image": "models/a.json", "visible": false}]));
        assert!(plan.steps.is_empty());
    }

    #[test]
    fn a_picture_others_use_is_ready_first_but_shown_in_its_turn() {
        let plan = plan_of(json!([
            {"id": 1, "image": "models/a.json", "size": "10 20", "dependencies": [2],
             "effects": [{"file": "e.json",
                          "passes": [{"textures": [null, "_rt_imageLayerComposite_2_a"]}]}]},
            {"id": 2, "image": "models/a.json", "size": "30 30"}]));
        let rounds = rounds(&plan);
        let shaders: Vec<_> = rounds.iter().map(|r| r.0).collect();
        assert_eq!(shaders, ["a", "a", "e", "last"]);
        let Step::Draw(effect) = &plan.steps[2] else { panic!("not a round") };
        assert_eq!(effect.names["_rt_imageLayerComposite_2_a"], rounds[0].1);
    }

    #[test]
    fn particles_are_drawn_in_their_turn() {
        let plan = plan_of(json!([
            {"id": 1, "particle": "snow.json"},
            {"id": 2, "image": "models/a.json", "size": "10 20"},
            {"id": 3, "particle": "snow.json"}]));
        let particles = [("a", SCENE, View::Particles), ("e", SCENE, View::Particles)];
        let picture = [("a", SCENE, View::Place)];
        assert_eq!(rounds(&plan), [&particles[..], &picture, &particles].concat());
        assert_eq!(plan.crowds, [0, 2]);
    }
}

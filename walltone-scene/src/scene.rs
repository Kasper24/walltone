//! Reads `scene.json`: what is in a scene, where it is and how it's drawn.

use std::sync::Arc;

use glam::{EulerRot, Mat4, Quat, Vec2, Vec3};
use serde_json::{Map, Value};

use crate::files::Files;
use crate::particles::System;
use crate::puppet::{Play, Puppet};
use crate::{Error, Result};

/// The settings a wallpaper offers, with what the user picked.
#[derive(Clone, Debug, Default)]
pub struct Settings(pub Map<String, Value>);

impl Settings {
    /// The standard values, from the wallpaper's `project.json`.
    pub fn from_project(project: &Value) -> Self {
        let properties = project.pointer("/general/properties").and_then(Value::as_object);
        let values = properties.into_iter().flatten().filter_map(|(name, property)| {
            Some((name.clone(), property.get("value").filter(|v| !v.is_null())?.clone()))
        });
        Settings(values.collect())
    }

    /// Changes one of them, given as text. What the wallpaper doesn't have is ignored.
    pub fn change(&mut self, name: &str, text: &str) {
        let Some(value) = self.0.get_mut(name) else { return };
        *value = match value {
            Value::Bool(_) => Value::Bool(text == "true" || text == "1"),
            _ => Value::String(text.to_owned()),
        };
    }

    /// The value behind something that can be tied to a setting.
    pub fn resolve<'a>(&'a self, v: &'a Value) -> Value {
        let Some(own) = v.get("value") else { return v.clone() };
        let user = v.get("user");
        let name = user.and_then(|user| user.as_str().or_else(|| user.get("name")?.as_str()));
        let Some(picked) = name.and_then(|name| self.0.get(name)) else { return own.clone() };
        match user.and_then(|user| user.get("condition")) {
            // On when the setting has exactly this value.
            Some(wanted) => Value::Bool(plain(wanted) == plain(picked)),
            None => picked.clone(),
        }
    }
}

fn plain(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

/// Reads values of an object, tied to settings or not.
#[derive(Clone, Copy)]
pub(crate) struct Fields<'a> {
    pub json: &'a Value,
    pub settings: &'a Settings,
}

impl Fields<'_> {
    pub fn get(&self, key: &str) -> Option<Value> {
        let value = self.settings.resolve(self.json.get(key)?);
        (!value.is_null()).then_some(value)
    }

    pub fn number(&self, key: &str, standard: f32) -> f32 {
        self.get(key).and_then(|v| numbers(&v).first().copied()).unwrap_or(standard)
    }

    pub fn flag(&self, key: &str, standard: bool) -> bool {
        match self.get(key) {
            Some(Value::Bool(b)) => b,
            Some(Value::String(s)) if s == "true" => true,
            Some(Value::String(s)) if s == "false" => false,
            Some(v) => numbers(&v).first().map_or(standard, |&n| n != 0.0),
            None => standard,
        }
    }

    pub fn text(&self, key: &str) -> Option<String> {
        self.get(key)?.as_str().map(str::to_owned)
    }

    pub fn vec3(&self, key: &str, standard: Vec3) -> Vec3 {
        match self.get(key).map(|v| numbers(&v)).as_deref() {
            Some(&[x, y, z, ..]) => Vec3::new(x, y, z),
            Some(&[x, y]) => Vec3::new(x, y, standard.z),
            Some(&[x]) => Vec3::splat(x),
            _ => standard,
        }
    }

    pub fn vec2(&self, key: &str) -> Option<Vec2> {
        match numbers(&self.get(key)?)[..] {
            [x, y, ..] => Some(Vec2::new(x, y)),
            _ => None,
        }
    }
}

/// The numbers in a value: one, a list, or a text such as `1.0 0.5 0`.
pub(crate) fn numbers(v: &Value) -> Vec<f32> {
    let one = |v: &Value| v.as_f64().or(v.as_bool().map(f64::from)).map(|n| n as f32);
    match v {
        Value::String(s) => s.split_whitespace().map_while(|part| part.parse().ok()).collect(),
        Value::Array(list) => list.iter().map_while(one).collect(),
        other => one(other).into_iter().collect(),
    }
}

#[derive(Clone, Debug)]
pub struct Scene {
    /// Size in the units of the scene. `None` is the size of the first layer.
    pub size: Option<Vec2>,
    /// What shows where nothing is drawn.
    pub clear: Vec3,
    pub zoom: f32,
    pub bloom: Option<Bloom>,
    pub parallax: Option<Parallax>,
    pub ambient: Vec3,
    pub skylight: Vec3,
    pub objects: Vec<Object>,
}

/// Lets bright parts glow.
#[derive(Clone, Copy, Debug)]
pub struct Bloom {
    pub strength: f32,
    pub threshold: f32,
    pub tint: Vec3,
}

/// Lets layers move against each other when the mouse moves.
#[derive(Clone, Copy, Debug)]
pub struct Parallax {
    pub amount: f32,
    pub delay: f32,
    pub mouse: f32,
}

#[derive(Clone, Debug)]
pub struct Object {
    pub id: i64,
    pub name: String,
    pub parent: Option<i64>,
    /// The part of the parent it is fixed to, if that is a character.
    pub attachment: Option<String>,
    pub place: Place,
    pub visible: bool,
    pub parallax_depth: Vec2,
    /// Objects whose pictures this one needs.
    pub dependencies: Vec<i64>,
    /// `None` for what isn't drawn yet, and for objects that only hold others.
    pub layer: Option<Layer>,
    /// Snow, sparks and the like.
    pub particles: Option<System>,
}

/// Where something is, relative to what it belongs to. The y axis points up.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub origin: Vec3,
    /// In radians.
    pub angles: Vec3,
    pub scale: Vec3,
}

impl Place {
    pub fn matrix(&self) -> Mat4 {
        let a = self.angles;
        let rotation = Quat::from_euler(EulerRot::ZYX, a.z, a.y, a.x);
        Mat4::from_scale_rotation_translation(self.scale, rotation, self.origin)
    }
}

/// A flat picture.
#[derive(Clone, Debug)]
pub struct Layer {
    pub model: Model,
    pub size: Option<Vec2>,
    /// Which point of the picture sits at the origin, from -0.5 to 0.5 in both directions.
    pub anchor: Vec2,
    pub color: Vec3,
    pub alpha: f32,
    /// How colours mix with what is behind, as in paint programs. 0 is the usual way.
    pub blend_mode: i64,
    /// Whether a layer that reworks what is behind it starts with that as its background.
    pub copy_background: bool,
    /// The mesh that is drawn instead of a rectangle.
    pub puppet: Option<Arc<Puppet>>,
    /// Changes to the model's material.
    pub instance: Value,
    /// Effects that are on, with what the scene changes about them.
    pub effects: Vec<(String, Vec<Value>)>,
}

/// The model file of a flat picture.
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub material: String,
    pub size: Option<Vec2>,
    /// As large as its picture, whatever the scene says.
    pub autosize: bool,
    /// Shows the picture up to its very edge.
    pub no_padding: bool,
    /// The file of a mesh to draw instead of a rectangle.
    pub puppet: Option<String>,
    /// Works on what is behind it.
    pub passthrough: bool,
    /// Covers the screen, wherever it is.
    pub fullscreen: bool,
    pub solid: bool,
}

impl Model {
    fn read(files: &dyn Files, path: &str) -> Result<Self> {
        let json = files.json(path)?;
        let flag = |key| json.get(key).and_then(Value::as_bool).unwrap_or(false);
        let text = |key| json.get(key).and_then(Value::as_str).map(str::to_owned);
        let number = |key| json.get(key).and_then(Value::as_f64).map(|n| n as f32);
        Ok(Model {
            material: text("material").ok_or_else(|| Error::new(format!("{path}: no material")))?,
            size: number("width").zip(number("height")).map(|(w, h)| Vec2::new(w, h)),
            autosize: flag("autosize"),
            no_padding: flag("nopadding"),
            puppet: text("puppet"),
            passthrough: flag("passthrough"),
            fullscreen: flag("fullscreen"),
            solid: flag("solidlayer"),
        })
    }
}

impl Scene {
    pub fn read(files: &dyn Files, settings: &Settings) -> Result<Self> {
        // Scenes made from a GIF have their own name for it.
        let names = ["scene.json", "gifscene.json"];
        let name = names.into_iter().find(|name| files.read(name).is_some());
        let json = files.json(name.unwrap_or(names[0]))?;
        let general = Fields { json: json.get("general").unwrap_or(&Value::Null), settings };
        let view = general.json.get("orthogonalprojection").unwrap_or(&Value::Null);
        let side = |key| view.get(key).and_then(Value::as_f64).filter(|&n| n >= 1.0);
        let parallax = general.flag("cameraparallax", false).then(|| Parallax {
            amount: general.number("cameraparallaxamount", 0.5),
            delay: general.number("cameraparallaxdelay", 0.1),
            mouse: general.number("cameraparallaxmouseinfluence", 0.5),
        });
        let bloom = general.flag("bloom", false).then(|| Bloom {
            strength: general.number("bloomstrength", 2.0),
            threshold: general.number("bloomthreshold", 0.65),
            tint: general.vec3("bloomtint", Vec3::ONE),
        });
        let version = json.get("version").and_then(Value::as_i64).unwrap_or(0);
        let objects = json.get("objects").and_then(Value::as_array).into_iter().flatten();
        Ok(Scene {
            size: side("width").zip(side("height")).map(|(w, h)| Vec2::new(w as f32, h as f32)),
            clear: general.vec3("clearcolor", Vec3::ZERO),
            zoom: general.number("zoom", 1.0),
            bloom,
            parallax,
            ambient: general.vec3("ambientcolor", Vec3::ZERO),
            skylight: general.vec3("skylightcolor", Vec3::ZERO),
            objects: objects
                .map(|json| Object::read(files, Fields { json, settings }, version))
                .collect(),
        })
    }

    pub fn object(&self, id: i64) -> Option<&Object> {
        self.objects.iter().find(|o| o.id == id)
    }

    /// Where an object is in the scene at a time, together with everything it belongs to.
    pub fn matrix(&self, object: &Object, time: f64) -> Mat4 {
        let mut matrix = object.place.matrix();
        let (mut parent, mut attachment) = (object.parent, &object.attachment);
        // Limited, because a broken scene can have objects that belong to each other.
        for _ in 0..64 {
            let Some(next) = parent.and_then(|id| self.object(id)) else { break };
            let puppet = next.layer.as_ref().and_then(|layer| layer.puppet.as_ref());
            if let (Some(puppet), Some(name)) = (puppet, attachment)
                && let Some(place) = puppet.attachment(name, time)
            {
                matrix = place * matrix;
            }
            matrix = next.place.matrix() * matrix;
            (parent, attachment) = (next.parent, &next.attachment);
        }
        matrix
    }

    /// Whether an object and everything it belongs to is shown.
    pub fn shown(&self, object: &Object) -> bool {
        let mut object = object;
        for _ in 0..64 {
            if !object.visible {
                return false;
            }
            let Some(parent) = object.parent.and_then(|id| self.object(id)) else { break };
            object = parent;
        }
        true
    }
}

impl Object {
    fn read(files: &dyn Files, f: Fields, version: i64) -> Self {
        let whole = |key| f.json.get(key).and_then(Value::as_i64);
        let needed = f.json.get("dependencies").and_then(Value::as_array).into_iter().flatten();
        Object {
            id: whole("id").unwrap_or(-1),
            name: f.text("name").unwrap_or_default(),
            parent: whole("parent"),
            attachment: f.text("attachment"),
            place: Place {
                origin: f.vec3("origin", Vec3::ZERO),
                angles: f.vec3("angles", Vec3::ZERO),
                scale: f.vec3("scale", Vec3::ONE),
            },
            visible: f.flag("visible", true),
            parallax_depth: f.vec2("parallaxDepth").unwrap_or(Vec2::ONE),
            dependencies: needed.filter_map(Value::as_i64).collect(),
            layer: f.text("image").and_then(|path| Layer::read(files, &path, f).ok()),
            particles: f
                .text("particle")
                .and_then(|path| System::read(files, &path, f, version).ok()),
        }
    }
}

impl Layer {
    fn read(files: &dyn Files, path: &str, f: Fields) -> Result<Self> {
        let model = Model::read(files, path)?;
        let effects = f.json.get("effects").and_then(Value::as_array).into_iter().flatten();
        let effects = effects.filter_map(|json| {
            let effect = Fields { json, settings: f.settings };
            if !effect.flag("visible", true) {
                return None;
            }
            let passes = json.get("passes").and_then(Value::as_array).cloned();
            Some((effect.text("file")?, passes.unwrap_or_default()))
        });
        let puppet = model.puppet.as_ref().and_then(|path| {
            let mesh = crate::model::Model::read(&files.read(path)?).ok()?;
            let plays = f.json.get("animationlayers").and_then(Value::as_array);
            let plays = plays.into_iter().flatten().filter_map(|json| {
                let f = Fields { json, settings: f.settings };
                f.flag("visible", true).then(|| Play {
                    animation: json.get("animation").and_then(Value::as_u64).unwrap_or(0),
                    rate: f.number("rate", 1.0),
                    blend: f.number("blend", 1.0),
                    additive: f.flag("additive", false),
                })
            });
            Some(Arc::new(Puppet::new(mesh, &plays.collect::<Vec<_>>())))
        });
        let alignment = f.text("alignment").unwrap_or_default();
        let side = |less, more| match () {
            _ if alignment.contains(less) => -0.5,
            _ if alignment.contains(more) => 0.5,
            _ => 0.0,
        };
        Ok(Layer {
            size: f.vec2("size").filter(|s| s.min_element() > 0.0),
            anchor: Vec2::new(side("left", "right"), side("bottom", "top")),
            color: f.vec3("color", Vec3::ONE),
            alpha: f.number("alpha", 1.0),
            blend_mode: f.number("colorBlendMode", 0.0) as i64,
            copy_background: f.flag("copybackground", true),
            instance: f.json.get("instance").cloned().unwrap_or_default(),
            effects: effects.collect(),
            puppet,
            model,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::files::Memory;

    #[test]
    fn settings_decide() {
        let project = json!({"general": {"properties": {
            "look": {"type": "combo", "value": "2"}, "strength": {"value": 0.25}, "gone": {}}}});
        let settings = Settings::from_project(&project);
        let json = json!({
            "a": {"user": "strength", "value": 1},
            "b": {"user": {"name": "look", "condition": "2"}, "value": false},
            "c": {"user": {"name": "look", "condition": "1"}, "value": true},
            "d": {"user": "unknown", "value": "0.5 1 2"},
            "e": "3",
        });
        let f = Fields { json: &json, settings: &settings };
        assert_eq!(f.number("a", 0.0), 0.25);
        assert!(f.flag("b", false) && !f.flag("c", true));
        assert_eq!(f.vec3("d", Vec3::ZERO), Vec3::new(0.5, 1.0, 2.0));
        assert_eq!((f.vec3("e", Vec3::ZERO), f.vec2("e")), (Vec3::splat(3.0), None));

        let mut settings = settings.clone();
        for (name, text) in [("look", "1"), ("strength", "0.75"), ("unknown", "9")] {
            settings.change(name, text);
        }
        let f = Fields { json: &json, settings: &settings };
        assert_eq!(f.number("a", 0.0), 0.75);
        assert!(!f.flag("b", false) && f.flag("c", true));
        assert_eq!(f.vec3("d", Vec3::ZERO), Vec3::new(0.5, 1.0, 2.0));
    }

    #[test]
    fn objects_follow_their_parents() {
        let mut files = Memory::default();
        files.insert("models/a.json", r#"{"material": "materials/a.json", "autosize": true}"#);
        files.insert(
            "scene.json",
            r#"{"general": {"orthogonalprojection": {"width": 200, "height": 100}, "bloom": true},
                "objects": [
                {"id": 1, "origin": "100 50 0", "scale": "2 2 1", "visible": false},
                {"id": 2, "parent": 1, "origin": "10 0 0", "image": "models/a.json",
                 "alignment": "topleft", "size": "20 10",
                 "effects": [{"file": "a.json", "visible": false}, {"file": "b.json"}]},
                {"id": 3, "parent": 4}, {"id": 4, "parent": 3}]}"#,
        );
        let scene = Scene::read(&files, &Settings::default()).unwrap();
        assert_eq!(scene.size, Some(Vec2::new(200.0, 100.0)));
        assert_eq!((scene.bloom.unwrap().strength, scene.parallax.is_none()), (2.0, true));
        let object = scene.object(2).unwrap();
        let at = scene.matrix(object, 0.0).transform_point3(Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(at, Vec3::new(122.0, 50.0, 0.0));
        assert!(!scene.shown(object));
        let layer = object.layer.as_ref().unwrap();
        assert_eq!((layer.anchor, layer.effects.len()), (Vec2::new(-0.5, 0.5), 1));
        scene.matrix(scene.object(3).unwrap(), 0.0);
    }
}

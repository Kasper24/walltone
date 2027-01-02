//! Reads materials and effects: which shaders draw something, and with which settings.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::files::Files;
use crate::shader::{Combos, PassCombos, PassRequest, Translator};
use crate::{Error, Result};

/// One round of drawing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pass {
    pub shader: String,
    pub combos: Combos,
    /// Options set where the material is used, which win over its own.
    pub overrides: Combos,
    /// Names by slot. Those that start with `_rt_` are pictures drawn while the scene runs.
    pub textures: BTreeMap<u32, String>,
    /// Settings of the wallpaper in which the user can pick a picture, by slot.
    pub user_textures: BTreeMap<u32, String>,
    /// Values for the shader's settings.
    pub constants: Map<String, Value>,
    /// How the result is put over what is there, for example `translucent` or `additive`.
    pub blending: String,
}

impl Pass {
    fn read(json: &Value) -> Option<Self> {
        let text = |key| json.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        let mut pass = Pass {
            shader: json.get("shader")?.as_str()?.to_owned(),
            combos: combos(json),
            blending: text("blending"),
            ..Pass::default()
        };
        pass.set_textures(json);
        pass.set_constants(json);
        Some(pass)
    }

    /// Changes what a scene changes about a pass of an effect.
    pub fn customize(&mut self, json: &Value) {
        self.overrides.extend(combos(json));
        self.set_textures(json);
        self.set_constants(json);
    }

    fn set_textures(&mut self, json: &Value) {
        let kinds = [(&mut self.textures, "textures"), (&mut self.user_textures, "usertextures")];
        for (textures, key) in kinds {
            let list = json.get(key).and_then(Value::as_array).into_iter().flatten();
            for (slot, texture) in (0..).zip(list) {
                let name = texture.as_str().or_else(|| texture.get("name")?.as_str());
                if let Some(name) = name.filter(|name| !name.is_empty()) {
                    textures.insert(slot, name.to_owned());
                }
            }
        }
    }

    fn set_constants(&mut self, json: &Value) {
        if let Some(Value::Object(constants)) = json.get("constantshadervalues") {
            self.constants.extend(constants.clone());
        }
    }

    /// What to ask the translator for.
    pub fn request(&self, translator: &Translator) -> PassRequest {
        // Pictures drawn while the scene runs have ordinary pixels, like the standard value.
        let texture = |name: &String| translator.texture(name).unwrap_or_default();
        let textures = self.textures.iter().map(|(&slot, name)| (slot, texture(name)));
        PassRequest {
            shader: self.shader.clone(),
            combos: PassCombos {
                overrides: self.overrides.clone(),
                material: self.combos.clone(),
                textures: textures.collect(),
            },
        }
    }
}

fn combos(json: &Value) -> Combos {
    let number = |v: &Value| v.as_f64().or(v.as_bool().map(f64::from));
    let combos = json.get("combos").and_then(Value::as_object).into_iter().flatten();
    combos.filter_map(|(name, v)| Some((name.clone(), number(v)? as i64))).collect()
}

/// The passes of a material.
pub fn read(files: &dyn Files, path: &str) -> Result<Vec<Pass>> {
    let json = files.json(path)?;
    let passes = json.get("passes").and_then(Value::as_array);
    let passes = passes.ok_or_else(|| Error::new(format!("{path} has no passes")))?;
    Ok(passes.iter().filter_map(Pass::read).collect())
}

/// An effect put on a layer.
#[derive(Clone, Debug, Default)]
pub struct Effect {
    pub steps: Vec<Step>,
    /// Pictures the steps hand to each other.
    pub buffers: Vec<Buffer>,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub action: Action,
    /// The buffer to draw into. Without one it goes to the next step.
    pub target: Option<String>,
    /// Pictures to read, by slot. `previous` is the result of the step before.
    pub inputs: BTreeMap<u32, String>,
}

#[derive(Clone, Debug)]
pub enum Action {
    Draw(Pass),
    /// Copy or swap buffers.
    Command {
        name: String,
        source: String,
    },
}

#[derive(Clone, Debug)]
pub struct Buffer {
    pub name: String,
    /// How many times smaller than the layer it is.
    pub scale: f32,
    /// The length of its longest side, which wins over the scale.
    pub fit: Option<f32>,
    pub format: String,
    /// Keeps its content from one frame to the next, so nothing else may draw into it.
    pub unique: bool,
}

impl Effect {
    /// Reads an effect with what the scene changes about it.
    pub fn read(files: &dyn Files, path: &str, changes: &[Value]) -> Result<Self> {
        let json = files.json(path)?;
        let list = |key| json.get(key).and_then(Value::as_array).into_iter().flatten();
        let text = |v: &Value, key| v.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        let mut effect = Effect::default();
        for buffer in list("fbos") {
            effect.buffers.push(Buffer {
                name: text(buffer, "name"),
                scale: buffer.get("scale").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                fit: buffer.get("fit").and_then(Value::as_f64).map(|n| n as f32),
                format: text(buffer, "format"),
                unique: buffer.get("unique").and_then(Value::as_bool).unwrap_or(false),
            });
        }
        let mut changes = changes.iter();
        for step in list("passes") {
            let target = step.get("target").and_then(Value::as_str).map(str::to_owned);
            let binds = step.get("bind").and_then(Value::as_array).into_iter().flatten();
            let slot = |bind: &Value| bind.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
            let inputs: BTreeMap<_, _> =
                binds.map(|bind| (slot(bind), text(bind, "name"))).collect();
            let mut add = |action| {
                effect.steps.push(Step { action, target: target.clone(), inputs: inputs.clone() });
            };
            if let Some(material) = step.get("material").and_then(Value::as_str) {
                // One change per step that draws, for all the passes of its material.
                let change = changes.next();
                for mut pass in read(files, material)? {
                    if let Some(change) = change {
                        pass.customize(change);
                    }
                    add(Action::Draw(pass));
                }
            } else if let Some(name) = step.get("command").and_then(Value::as_str) {
                add(Action::Command { name: name.to_owned(), source: text(step, "source") });
            }
        }
        Ok(effect)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::files::Memory;

    #[test]
    fn a_scene_changes_an_effect() {
        let mut files = Memory::default();
        files.insert(
            "materials/blur.json",
            r#"{"passes": [{"shader": "effects/blur", "blending": "normal", "combos": {"A": 1},
                "textures": [null, "util/white"], "usertextures": [{"name": "photo"}],
                "constantshadervalues": {"scale": 1}}]}"#,
        );
        files.insert(
            "effects/blur/effect.json",
            r#"{"fbos": [{"name": "_rt_half", "scale": 2, "format": "rgba8888"}],
                "passes": [{"command": "copy", "source": "a", "target": "b"},
                    {"material": "materials/blur.json", "target": "_rt_half",
                     "bind": [{"name": "previous", "index": 0}]}]}"#,
        );
        let changes = [json!({"textures": [null, null, "mask"], "combos": {"A": 2},
            "constantshadervalues": {"scale": 3}})];
        let effect = Effect::read(&files, "effects/blur/effect.json", &changes).unwrap();
        assert_eq!(effect.buffers[0].scale, 2.0);
        assert!(matches!(&effect.steps[0].action, Action::Command { name, .. } if name == "copy"));
        let step = &effect.steps[1];
        assert_eq!((step.target.as_deref(), &step.inputs[&0][..]), (Some("_rt_half"), "previous"));
        let Action::Draw(pass) = &step.action else { panic!() };
        assert_eq!((pass.combos["A"], pass.overrides["A"]), (1, 2));
        assert_eq!(pass.textures, [(1, "util/white".into()), (2, "mask".into())].into());
        assert_eq!(pass.user_textures[&0], "photo");
        assert_eq!(pass.constants["scale"], json!(3));
        assert!(read(&files, "materials/none.json").is_err());
    }
}

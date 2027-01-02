//! Combos: discovery in a unit and emission of the `#define`s.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

use serde_json::Value;

use super::annotations::SamplerParam;
use super::{RawAnnotation, ScanItem};

pub type Combos = BTreeMap<String, i64>;

/// Combos of a pass as provided by the material/scene layer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PassCombos {
    /// `combos` of the scene pass override, plus engine-imposed ones.
    pub overrides: Combos,
    /// `combos` of the material pass.
    pub material: Combos,
    /// Textures the pass sets itself, by slot. Defaults of the shader don't belong here.
    pub textures: BTreeMap<u32, SlotTexture>,
}

/// What a shader can know about a texture while it's built.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SlotTexture {
    /// Number of its format in the file.
    pub format: u32,
    /// Which of its channels hold something, as bits.
    pub parts: u32,
}

/// Integer value of a `[COMBO]` default. The reference abandons the object for
/// anything but an integer; this truncates numbers and maps booleans to 1/0.
fn combo_default(v: Option<&Value>, warnings: &mut Vec<String>, name: &str) -> i64 {
    match v {
        None => 0,
        Some(Value::Number(n)) => match n.as_i64().or_else(|| n.as_u64().map(|u| u as i64)) {
            Some(i) => i,
            None => {
                warnings.push(format!("combo '{name}': non-integer default {n}, truncated"));
                n.as_f64().unwrap_or(0.0).trunc() as i64
            }
        },
        Some(Value::Bool(b)) => {
            warnings.push(format!("combo '{name}': boolean default"));
            *b as i64
        }
        Some(other) => {
            warnings.push(format!("combo '{name}': invalid default {other}, using 0"));
            0
        }
    }
}

/// Combos discovered in one unit, first declaration wins.
pub fn discover(
    items: &[ScanItem],
    samplers: &[SamplerParam],
    pass: &PassCombos,
    default_format: impl Fn(&str) -> Option<u32>,
    warnings: &mut Vec<String>,
) -> Combos {
    let mut found = Combos::new();
    let mut sampler_iter = samplers.iter();
    for item in items {
        match item {
            ScanItem::Combo(m) => {
                let Some(name) = m.get("combo").and_then(Value::as_str) else {
                    // The reference abandons the object; this ignores the declaration.
                    warnings.push("[COMBO] declaration without \"combo\" key ignored".into());
                    continue;
                };
                if pass.material.contains_key(name) || pass.overrides.contains_key(name) {
                    continue;
                }
                let v = combo_default(m.get("default"), warnings, name);
                found.entry(name.to_string()).or_insert(v);
            }
            ScanItem::Annotation(RawAnnotation { glsl_type, name, .. }) => {
                if glsl_type != "sampler2D" && glsl_type != "sampler2DComparison" {
                    continue;
                }
                let Some(s) = sampler_iter.next() else {
                    continue;
                };
                debug_assert_eq!(&s.uniform, name);
                let Some(slot) = s.slot else { continue };
                let texture = pass.textures.get(&slot);
                if let Some(texture) = texture {
                    let parts = s.part_combos.iter().enumerate();
                    let painted = parts.filter(|(i, _)| texture.parts >> i & 1 != 0);
                    for combo in s.combo.iter().chain(painted.map(|(_, combo)| combo)) {
                        found.entry(combo.clone()).or_insert(1);
                    }
                }
                if s.format_combo {
                    let default = || default_format(s.default_texture.as_deref()?);
                    if let Some(format) = texture.map(|t| t.format).or_else(default) {
                        found.entry(format!("TEX{slot}FORMAT")).or_insert(format.into());
                    }
                }
            }
        }
    }
    found
}

/// `#define`s of one unit. First emitted (upper-cased) name wins.
pub fn defines(pass: &PassCombos, own: &Combos, other: &Combos) -> String {
    let mut out = String::new();
    let mut seen: HashSet<String> = HashSet::new();
    for group in [&pass.overrides, &pass.material, own, &pass.material, other] {
        for (name, v) in group {
            let up = name.to_ascii_uppercase();
            if seen.insert(up.clone()) {
                let _ = writeln!(out, "#define {up} {v}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shader::we::annotations::interpret;
    use crate::shader::we::preprocess_unit;

    fn unit(src: &str) -> (Vec<ScanItem>, Vec<SamplerParam>) {
        let u = preprocess_unit(&crate::files::Memory::default(), src).unwrap();
        let raw: Vec<&RawAnnotation> = u
            .items
            .iter()
            .filter_map(|i| match i {
                ScanItem::Annotation(a) => Some(a),
                _ => None,
            })
            .collect();
        let p = interpret(&raw, &mut Vec::new());
        (u.items.clone(), p.samplers)
    }

    #[test]
    fn spec_example_5_6() {
        // Material MASK=0, override textures slot 1, [COMBO] BLENDMODE, g_Texture1 combo MASK.
        let src = "// [COMBO] {\"combo\":\"BLENDMODE\",\"default\":0}\nuniform sampler2D g_Texture1; // {\"combo\":\"MASK\"}\nvoid main() {}\n";
        let (items, samplers) = unit(src);
        let pass = PassCombos {
            overrides: Combos::new(),
            material: [("MASK".to_string(), 0)].into(),
            textures: [(1, SlotTexture::default())].into(),
        };
        let found = discover(&items, &samplers, &pass, |_| None, &mut Vec::new());
        assert_eq!(found.get("BLENDMODE"), Some(&0));
        assert_eq!(found.get("MASK"), Some(&1));
        let d = defines(&pass, &found, &Combos::new());
        assert_eq!(d, "#define MASK 0\n#define BLENDMODE 0\n");
    }

    #[test]
    fn unused_texture_combo_stays_undefined() {
        let src = "uniform sampler2D g_Texture2; // {\"combo\":\"MASK\",\"default\":\"util/white\"}\nvoid main() {}\n";
        let (items, samplers) = unit(src);
        let found = discover(&items, &samplers, &PassCombos::default(), |_| None, &mut Vec::new());
        assert!(found.is_empty());
    }

    #[test]
    fn options_follow_the_textures() {
        let src = "uniform sampler2D g_Texture1; // {\"combo\":\"N\",\"formatcombo\":true,\"require\":{\"A\":1}}\nuniform sampler2D g_Texture2; // {\"components\":[{\"combo\":\"P\"},{\"combo\":\"Q\"}]}\nuniform sampler2D g_Texture4; // {\"combo\":\"G\",\"default\":\"d\",\"formatcombo\":true}\n";
        let (items, samplers) = unit(src);
        let textures =
            [(1, SlotTexture { format: 8, parts: 0 }), (2, SlotTexture { format: 0, parts: 2 })];
        let pass = PassCombos { textures: textures.into(), ..Default::default() };
        let found =
            discover(&items, &samplers, &pass, |name| (name == "d").then_some(9), &mut vec![]);
        let expected = [("N", 1), ("Q", 1), ("TEX1FORMAT", 8), ("TEX4FORMAT", 9)];
        assert_eq!(found, expected.map(|(k, v)| (k.to_string(), v)).into());
    }

    #[test]
    fn first_declaration_and_case_folding() {
        let src = "// [COMBO] {\"combo\":\"X\",\"default\":1}\n// [COMBO] {\"combo\":\"X\",\"default\":2}\n// [COMBO] {\"combo\":\"y\"}\nvoid main() {}\n";
        let (items, samplers) = unit(src);
        let pass = PassCombos { overrides: [("Y".to_string(), 5)].into(), ..Default::default() };
        let found = discover(&items, &samplers, &pass, |_| None, &mut Vec::new());
        assert_eq!(found.get("X"), Some(&1));
        // "y" is not an exact match of "Y": discovered, but the override's Y is emitted first.
        assert_eq!(found.get("y"), Some(&0));
        let other: Combos = [("Z".to_string(), 7), ("X".to_string(), 9)].into();
        assert_eq!(defines(&pass, &found, &other), "#define Y 5\n#define X 1\n#define Z 7\n");
    }
}

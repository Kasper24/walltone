//! Wallpaper Engine textual preprocessing of a shader unit:
//! includes, `#require`, line scan for combos and annotations, `gl_FragColor`.
//! These are raw substring operations that ignore comments and conditionals,
//! exactly like the reference.

pub mod annotations;
pub mod assemble;
pub mod combos;
pub mod material;

use serde_json::{Map, Value};

use crate::files::Files;
use crate::shader::ShaderError;
use crate::shader::source::{read_shader_file, with_extension};

/// Maximum include nesting (cycles are detected separately).
const MAX_INCLUDE_DEPTH: usize = 64;

/// A `// [COMBO] {…}` declaration or a sampler annotation, in line order.
#[derive(Clone, Debug)]
pub enum ScanItem {
    Combo(Map<String, Value>),
    Annotation(RawAnnotation),
}

/// `uniform <type> <name>; // {json}`.
#[derive(Clone, Debug)]
pub struct RawAnnotation {
    pub glsl_type: String,
    pub name: String,
    pub json: Map<String, Value>,
}

/// One unit after textual preprocessing.
#[derive(Clone, Debug)]
pub struct ScannedUnit {
    pub body: String,
    pub items: Vec<ScanItem>,
    pub warnings: Vec<String>,
}

/// Name between the first `"` after `from` and the next `"` (empty if none).
fn quoted_name(text: &str) -> &str {
    let Some(a) = text.find('"') else { return "" };
    let rest = &text[a + 1..];
    rest.find('"').map_or("", |b| &rest[..b])
}

fn include(
    files: &dyn Files,
    name: &str,
    stack: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Result<String, ShaderError> {
    let path = with_extension(name, "h");
    let Some(content) = read_shader_file(files, &path) else {
        warnings.push(format!("include '{name}' not found"));
        return Ok(format!("// [walltone] include not found: {name}\n"));
    };
    if stack.contains(&path) {
        return Err(ShaderError::Preprocess(format!("include cycle through '{path}'")));
    }
    if stack.len() >= MAX_INCLUDE_DEPTH {
        return Err(ShaderError::Preprocess(format!("includes nested too deeply at '{path}'")));
    }
    stack.push(path);
    let inner = expand(files, &content, stack, warnings)?;
    stack.pop();
    let nl = if inner.ends_with('\n') { "" } else { "\n" };
    Ok(format!("// [walltone] begin include {name}\n{inner}{nl}// [walltone] end include {name}\n"))
}

/// Puts included files where their `#include` is, also those that they include themselves. One
/// inside an `#if` that turns out false disappears with it.
fn expand(
    files: &dyn Files,
    content: &str,
    stack: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Result<String, ShaderError> {
    let mut out = String::with_capacity(content.len());
    for line in content.split_inclusive('\n') {
        match line.trim_start().strip_prefix("#include") {
            Some(rest) => out.push_str(&include(files, quoted_name(rest), stack, warnings)?),
            None => out.push_str(line),
        }
    }
    Ok(out)
}

/// `LightingV1` when `ComputePBRLightShadow` (`common_pbr_2.h`) is not defined before the
/// directive: no light (the reference's module).
const LIGHTING_V1: &str = "vec3 PerformLighting_V1(vec3 worldPos, vec3 albedo, vec3 normal, vec3 viewDir, vec3 specularTint, vec3 baseReflectance, float roughness, float metallic) { return vec3(0.0); }\n";

/// `LightingV1` (point lights): the sum of `ComputePBRLightShadow` over the
/// engine's lights, without shadows. `g_LightV1Position[i]` = (position, exponent),
/// `g_LightV1Color[i]` = (colour × intensity, radius); a light of radius 0 is unused. Passes
/// the engine does not feed read zeros: the sum is 0, as with [`LIGHTING_V1`].
const LIGHTING_V1_PBR: &str = "uniform vec4 g_LightV1Position[4];\nuniform vec4 g_LightV1Color[4];\nvec3 PerformLighting_V1(vec3 worldPos, vec3 albedo, vec3 normal, vec3 viewDir, vec3 specularTint, vec3 baseReflectance, float roughness, float metallic) {\n\tvec3 light = vec3(0.0, 0.0, 0.0);\n\tfor (int i = 0; i < 4; i++) {\n\t\tif (g_LightV1Color[i].w > 0.0) {\n\t\t\tlight += ComputePBRLightShadow(normal, g_LightV1Position[i].xyz - worldPos, viewDir, albedo, g_LightV1Color[i].xyz, g_LightV1Color[i].w, g_LightV1Position[i].w, specularTint, baseReflectance, roughness, metallic, 1.0);\n\t\t}\n\t}\n\treturn light;\n}\n";

/// `#require` modules.
fn apply_requires(text: &mut String, warnings: &mut Vec<String>) {
    let mut from = 0;
    while let Some(off) = text[from..].find("#require") {
        let pos = from + off;
        let after = pos + "#require".len();
        let line_end = text[after..].find('\n').map_or(text.len(), |i| after + i);
        let rest = &text[after..line_end];
        let Some(name) = rest.strip_prefix(' ') else {
            warnings.push("#require without module name".into());
            from = after;
            continue;
        };
        let name = name.trim_end_matches([' ', '\r']).to_string();
        if name.is_empty() {
            warnings.push("#require without module name".into());
            from = after;
            continue;
        }
        text.replace_range(pos..pos + 2, "//");
        if name == "LightingV1" {
            // Real point lights when the PBR helpers are in the text.
            let module = if text[..pos].contains("vec3 ComputePBRLightShadow(") {
                LIGHTING_V1_PBR
            } else {
                LIGHTING_V1
            };
            text.insert_str(pos, module);
            from = pos + module.len() + 2;
        } else {
            warnings.push(format!("unknown #require module '{name}'"));
            from = pos + 2;
        }
    }
}

/// Line scan.
fn scan_lines(text: &str, warnings: &mut Vec<String>) -> Vec<ScanItem> {
    let mut items = Vec::new();
    for line in text.split_inclusive('\n') {
        let Some(l) = line.strip_suffix('\n') else {
            continue;
        };
        if let Some(p) = l.find("// [COMBO] ") {
            match serde_json::from_str::<Value>(&l[p + 11..]) {
                Ok(Value::Object(m)) => items.push(ScanItem::Combo(m)),
                _ => warnings.push(format!("invalid [COMBO] declaration: {}", l.trim())),
            }
            continue;
        }
        if !(l.contains("uniform ") && l.contains("// ") && l.contains(';')) {
            continue;
        }
        let semi = l.find(';').expect("contains ;");
        let cmt = l.find("// ").expect("contains //");
        if semi > cmt {
            continue;
        }
        let before = &l[..semi];
        let Some(last_sp) = before.rfind(' ') else {
            continue;
        };
        let prev = before[..last_sp].rfind(' ').map_or(0, |i| i + 1);
        let name = before[last_sp + 1..].to_string();
        let glsl_type = before[prev..last_sp].to_string();
        let json_txt = &l[l.find("//").expect("contains //") + 2..];
        match serde_json::from_str::<Value>(json_txt) {
            Ok(Value::Object(json)) => {
                items.push(ScanItem::Annotation(RawAnnotation { glsl_type, name, json }))
            }
            _ => warnings.push(format!("invalid uniform annotation: {}", l.trim())),
        }
    }
    items
}

/// Runs all of it on one unit.
pub fn preprocess_unit(files: &dyn Files, source: &str) -> Result<ScannedUnit, ShaderError> {
    let mut warnings = Vec::new();
    let mut text = expand(files, source, &mut Vec::new(), &mut warnings)?;
    apply_requires(&mut text, &mut warnings);
    let items = scan_lines(&text, &mut warnings);
    let body = text.replace("gl_FragColor", "out_FragColor");
    Ok(ScannedUnit { body, items, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Memory;

    #[test]
    fn includes_stay_in_place() {
        let mut fs = Memory::default();
        fs.insert("shaders/common.h", "float common_fn();");
        let src = "uniform float a;\n#if B\n  #include \"common.h\"\n#endif\n// #include \"x.h\"\n";
        let u = preprocess_unit(&fs, src).unwrap();
        let at = |s| u.body.find(s).unwrap();
        assert!(at("float a;") < at("#if B") && at("#if B") < at("float common_fn();\n"));
        assert!(at("common_fn") < at("#endif"));
        assert!(u.warnings.is_empty());
    }

    #[test]
    fn nested_includes_and_cycles() {
        let mut fs = Memory::default();
        fs.insert("shaders/a.h", "// a\n#include \"b.h\"\nfloat afn;\n");
        fs.insert("shaders/b.h", "float bfn;\n");
        let u = preprocess_unit(&fs, "#include \"a.h\"\nvoid main() {}\n").unwrap();
        assert!(u.body.find("bfn").unwrap() < u.body.find("afn").unwrap());
        let mut fs = Memory::default();
        fs.insert("shaders/a.h", "#include \"b.h\"\n");
        fs.insert("shaders/b.h", "#include \"a.h\"\n");
        assert!(preprocess_unit(&fs, "#include \"a.h\"\nvoid main() {}\n").is_err());
    }

    #[test]
    fn missing_include_is_a_comment() {
        let fs = Memory::default();
        let u = preprocess_unit(&fs, "#include \"nope.h\"\nvoid main() {}\n").unwrap();
        assert!(u.body.contains("include not found"));
    }

    #[test]
    fn require_lighting() {
        let fs = Memory::default();
        let u =
            preprocess_unit(&fs, "#require LightingV1\n#require Other\nvoid main() {}\n").unwrap();
        assert!(u.body.contains("vec3 PerformLighting_V1("));
        assert!(u.body.contains("//equire LightingV1"));
        assert!(u.body.contains("//equire Other"));
        let u = preprocess_unit(&fs, "#require\nvoid main() {}\n").unwrap();
        assert!(u.body.contains("#require\n"));
        // With the PBR helpers before it: the light sum
        let u = preprocess_unit(
            &fs,
            "vec3 ComputePBRLightShadow(vec3 N) { return N; }\n#require LightingV1\nvoid main() {}\n",
        )
        .unwrap();
        assert!(u.body.contains("uniform vec4 g_LightV1Color[4];"));
        assert!(u.body.contains("light += ComputePBRLightShadow("));
    }

    #[test]
    fn scan_annotations_and_combos() {
        let fs = Memory::default();
        let src = "// [COMBO] {\"combo\":\"A\",\"default\":2}\nuniform highp float g_X; // {\"material\":\"x\",\"default\":1}\n// uniform float g_Y; // {\"material\":\"y\"}\nuniform float g_Z; // {bad json}\nvoid main() { gl_FragColor = vec4(0); }\n// [COMBO] {\"combo\":\"LAST\"}";
        let u = preprocess_unit(&fs, src).unwrap();
        assert_eq!(u.items.len(), 2);
        match &u.items[1] {
            ScanItem::Annotation(a) => {
                assert_eq!(a.name, "g_X");
                assert_eq!(a.glsl_type, "float");
            }
            _ => panic!(),
        }
        assert!(u.body.contains("out_FragColor = vec4(0)"));
        assert_eq!(u.warnings.len(), 1);
    }
}

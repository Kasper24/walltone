//! Final source of a unit: header with the dialect macros,
//! unit-specific definitions, combo `#define`s, body, varying adaptations.

use std::fmt::Write as _;

use crate::shader::glsl::Stage;

/// The dialect, as macros. On a PC Wallpaper Engine builds its shaders for Direct3D, so they get
/// to see `HLSL` and may use its names. It also fits: wgpu's directions are those of Direct3D.
const DIALECT: &str = "\
precision highp float;
#define HLSL 1
#define HLSL_SM40 1
#define SHADERVERSION 50
#define HINT_LOOP
#define static
#define float2 vec2
#define float3 vec3
#define float4 vec4
#define int2 ivec2
#define int3 ivec3
#define int4 ivec4
#define uint2 uvec2
#define uint3 uvec3
#define uint4 uvec4
#define bool2 bvec2
#define bool3 bvec3
#define bool4 bvec4
#define float2x2 mat2
#define float3x3 mat3
#define float4x4 mat4
#define float4x3 mat4x3
#define CASTI(x) (int(x))
#define CASTU(x) (uint(x))
#define CASTF(x) (float(x))
#define CAST2(x) (vec2(x))
#define CAST3(x) (vec3(x))
#define CAST4(x) (vec4(x))
#define CAST4U(x) (uvec4(x))
#define CAST3X3(x) (mat3(x))
#define mul(a, b) ((b) * (a))
#define max(a, b) max(b, a)
#define lerp mix
#define frac fract
#define saturate(x) clamp(x, 0.0, 1.0)
#define atan2 atan
#define log10(x) (log2(x) * 0.301029995663981)
#define fmod(x, y) ((x) - (y) * trunc((x) / (y)))
#define rsqrt inversesqrt
#define mad(a, b, c) ((a) * (b) + (c))
#define clip(x) if ((x) < 0.0) discard
#define ddx dFdx
#define ddy dFdy
#define sampler2DBackBuffer sampler2D
#define DECLARE_SAMPLER2D_PARAMETER(t) sampler2D t
#define MAKE_SAMPLER2D_ARGUMENT(t) t
#define texSample2D texture
#define texSample2DLod textureLod
#define texSample2DGrad textureGrad
#define texSample2DBackBuffer(s, u, r) texture(s, u)
#define texLoad2D(s, u, r) texelFetch(s, ivec2((u) * (r)), 0)
#define texSample3D texture
#define texSample3DLod textureLod
#define MapTexCoordToFrameBuffer(u) (u)
#define MapNDCToFrameBuffer(n) ((n) * vec2(0.5, -0.5) + 0.5)
#define MapEffectSpaceToFrameBuffer MapNDCToFrameBuffer

";

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Parses `varying <ty> <name> ;` starting at `pos` (which points at "varying").
fn parse_varying_decl(text: &str, pos: usize) -> Option<(&str, &str, usize)> {
    let b = text.as_bytes();
    if pos > 0 && is_ident(b[pos - 1]) {
        return None;
    }
    let mut i = pos + "varying".len();
    let ws = |i: &mut usize| {
        let s = *i;
        while *i < b.len() && matches!(b[*i], b' ' | b'\t' | b'\r' | b'\n') {
            *i += 1;
        }
        *i > s
    };
    let word = |i: &mut usize| {
        let s = *i;
        while *i < b.len() && is_ident(b[*i]) {
            *i += 1;
        }
        &text[s..*i]
    };
    if !ws(&mut i) {
        return None;
    }
    let ty = word(&mut i);
    if !ws(&mut i) {
        return None;
    }
    let name = word(&mut i);
    ws(&mut i);
    if name.is_empty() || b.get(i) != Some(&b';') {
        return None;
    }
    Some((ty, name, i + 1))
}

fn varying_decls(text: &str) -> Vec<(String, String, usize, usize)> {
    let mut v = Vec::new();
    let mut from = 0;
    while let Some(off) = text[from..].find("varying") {
        let pos = from + off;
        if let Some((ty, name, end)) = parse_varying_decl(text, pos) {
            v.push((ty.to_string(), name.to_string(), pos, end));
        }
        from = pos + 7;
    }
    v
}

/// vertex `varying vec2 X` read as `vec4 X` by the fragment unit.
pub fn widen_vertex_varyings(vertex: &str, fragment: &str) -> String {
    let wide: Vec<String> =
        varying_decls(fragment).into_iter().filter(|d| d.0 == "vec4").map(|d| d.1).collect();
    let mut out = vertex.to_string();
    for name in wide {
        let all = varying_decls(&out);
        // A vertex unit that also declares `varying vec4 NAME` (in another
        // conditional branch, e.g. `generic.vert` with `LIGHTMAP`) already matches the fragment
        // in every combo; widening its `vec2` branch would wrap vec4 expressions as
        // `vec4(vec4, 0, 1)`, which no compiler accepts.
        if all.iter().any(|d| d.0 == "vec4" && d.1 == name) {
            continue;
        }
        let decls: Vec<_> = all.into_iter().filter(|d| d.0 == "vec2" && d.1 == name).collect();
        if decls.is_empty() {
            continue;
        }
        for d in decls.iter().rev() {
            out.replace_range(d.2..d.3, &format!("varying vec4 {name};"));
        }
        let mut res = String::with_capacity(out.len() + 64);
        for line in out.split_inclusive('\n') {
            res.push_str(&rewrite_assignment(line, &name).unwrap_or_else(|| line.to_string()));
        }
        out = res;
    }
    out
}

fn rewrite_assignment(line: &str, name: &str) -> Option<String> {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let rest = &line[indent..];
    let after = rest.strip_prefix(name)?;
    if after.as_bytes().first().is_some_and(|&c| is_ident(c)) {
        return None;
    }
    let after_ws = after.trim_start_matches([' ', '\t']);
    let expr_part = after_ws.strip_prefix('=')?;
    if expr_part.starts_with('=') {
        return None;
    }
    let semi = expr_part.find(';')?;
    if expr_part[..semi].contains('\n') {
        return None;
    }
    let expr = expr_part[..semi].trim();
    let tail = &expr_part[semi + 1..];
    Some(format!("{}{name} = vec4({expr}, 0.0, 1.0);{tail}", &line[..indent]))
}

/// `v_TexCoord` (vec3/vec4) combined with `CAST2(…)` becomes `v_TexCoord.xy`.
pub fn adapt_texcoord(fragment: &str) -> String {
    if !varying_decls(fragment)
        .iter()
        .any(|d| d.1 == "v_TexCoord" && (d.0 == "vec3" || d.0 == "vec4"))
    {
        return fragment.to_string();
    }
    let b = fragment.as_bytes();
    let name = "v_TexCoord";
    let mut hits = Vec::new();
    let mut from = 0;
    while let Some(off) = fragment[from..].find(name) {
        let pos = from + off;
        let end = pos + name.len();
        from = end;
        if (pos > 0 && is_ident(b[pos - 1])) || b.get(end).is_some_and(|&c| is_ident(c)) {
            continue;
        }
        // v_TexCoord op CAST2(
        let right = fragment[end..].trim_start_matches([' ', '\t']);
        let right_ok = right.starts_with(['+', '-', '*', '/'])
            && !right[1..].starts_with('=')
            && right[1..].trim_start_matches([' ', '\t']).starts_with("CAST2(");
        // CAST2(...) op v_TexCoord, without ')' inside the argument.
        let left = fragment[..pos].trim_end_matches([' ', '\t']);
        let left_ok = left.ends_with(['+', '-', '*', '/']) && {
            let l2 = left[..left.len() - 1].trim_end_matches([' ', '\t']);
            l2.ends_with(')')
                && l2[..l2.len() - 1]
                    .rfind("CAST2(")
                    .is_some_and(|c| !l2[c + 6..l2.len() - 1].contains(')'))
        };
        if right_ok || left_ok {
            hits.push(end);
        }
    }
    let mut out = fragment.to_string();
    for end in hits.into_iter().rev() {
        out.insert_str(end, ".xy");
    }
    out
}

/// Declares what the vertex stage hands over and the fragment stage uses without saying so.
pub fn add_missing_varyings(vertex: &str, fragment: &str) -> String {
    let declared = varying_decls(fragment);
    let mut out = String::new();
    for (ty, name, ..) in varying_decls(vertex) {
        let used = || fragment.split(|c: char| c != '_' && !c.is_alphanumeric()).any(|w| w == name);
        if !declared.iter().any(|d| d.1 == name) && used() {
            let _ = writeln!(out, "varying {ty} {name};");
        }
    }
    out + fragment
}

/// Dialect macros that some wallpapers also write a function for.
const REPLACEABLE: [&str; 13] = [
    "mul", "max", "lerp", "frac", "saturate", "atan2", "log10", "fmod", "rsqrt", "mad", "clip",
    "ddx", "ddy",
];

/// The macro that a line replaces, if it starts a function of the same name.
fn replaced_macro(line: &str) -> Option<&'static str> {
    let (ty, rest) = line.trim_start().split_once([' ', '\t'])?;
    let (name, params) = rest.split_once('(')?;
    let name = REPLACEABLE.into_iter().find(|&m| m == name.trim())?;
    let first = params.split([' ', '\t', ',', ')']).next()?;
    let types = ["float", "int", "vec", "ivec", "mat", "in", "const"];
    let is_type = |word: &str| types.iter().any(|t| word.starts_with(t));
    (is_type(ty) && is_type(first) && !first.contains('(')).then_some(name)
}

/// Builds the complete source of a unit.
pub fn assemble(stage: Stage, defines: &str, body: &str) -> String {
    let mut s = String::from(DIALECT);
    s.push_str(match stage {
        Stage::Fragment => "out vec4 out_FragColor;\n#define varying in\n",
        Stage::Vertex => "#define attribute in\n#define varying out\n",
    });
    s.push_str(defines);
    for line in body.split_inclusive('\n') {
        if let Some(name) = replaced_macro(line) {
            let _ = writeln!(s, "#undef {name}");
        }
        s.push_str(line);
    }
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widened_vertex_varyings() {
        let vs = "varying vec2 v_TexCoord;\nvoid main() {\n    v_TexCoord = a_TexCoord;\n    v_TexCoord.x += 1.0;\n    v_TexCoord += 1.0;\n}\n";
        let fs = "varying  vec4   v_TexCoord ;\n";
        let out = widen_vertex_varyings(vs, fs);
        assert!(out.contains("varying vec4 v_TexCoord;"));
        assert!(out.contains("    v_TexCoord = vec4(a_TexCoord, 0.0, 1.0);"));
        assert!(out.contains("v_TexCoord.x += 1.0;"));
        assert!(out.contains("    v_TexCoord += 1.0;"));
    }

    #[test]
    fn both_widths_declared_are_left_alone() {
        // generic.vert: vec4 with LIGHTMAP, vec2 otherwise, in both units.
        let vs = "#if LIGHTMAP\nvarying vec4 v_TexCoord;\n#else\nvarying vec2 v_TexCoord;\n#endif\nvoid main() {\n#if LIGHTMAP\n    v_TexCoord = a_TexCoordVec4;\n#else\n    v_TexCoord = a_TexCoord;\n#endif\n}\n";
        let fs =
            "#if LIGHTMAP\nvarying vec4 v_TexCoord;\n#else\nvarying vec2 v_TexCoord;\n#endif\n";
        assert_eq!(widen_vertex_varyings(vs, fs), vs);
    }

    #[test]
    fn texcoord_with_cast2() {
        let fs = "varying vec4 v_TexCoord;\nvoid main() { vec2 a = v_TexCoord + CAST2(1.0); vec2 b = CAST2(g) * v_TexCoord; vec2 c = v_TexCoord.xy * CAST2(2.0); vec2 d = CAST2(f(x)) * v_TexCoord; }\n";
        let out = adapt_texcoord(fs);
        assert!(out.contains("a = v_TexCoord.xy + CAST2(1.0)"));
        assert!(out.contains("b = CAST2(g) * v_TexCoord.xy"));
        assert!(out.contains("c = v_TexCoord.xy * CAST2(2.0)"));
        assert!(out.contains("d = CAST2(f(x)) * v_TexCoord;"));
    }
}

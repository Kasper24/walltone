//! Finds shader files.

use crate::files::Files;

/// Copies a picture. Wallpaper Engine has this one built in, so it isn't among its files.
const COPY_VERT: &str = "in vec3 a_Position;
in vec2 a_TexCoord;
out vec2 v_TexCoord;

void main() {
    gl_Position = vec4(a_Position, 1.0);
    v_TexCoord = a_TexCoord;
}
";
const COPY_FRAG: &str = "uniform sampler2D g_Texture0;
in vec2 v_TexCoord;

void main() {
    out_FragColor = texture(g_Texture0, v_TexCoord);
}
";

/// Replaces the extension of the last path component, or appends one. A leading dot does not
/// start an extension.
pub fn with_extension(path: &str, ext: &str) -> String {
    let start = path.rfind('/').map_or(0, |i| i + 1);
    match path[start..].rfind('.') {
        Some(d) if d > 0 => format!("{}.{ext}", &path[..start + d]),
        _ => format!("{path}.{ext}"),
    }
}

/// Reads `shaders/<path>`. Wallpaper Engine ships repaired versions of some broken workshop
/// shaders, which go first.
pub fn read_shader_file(files: &dyn Files, path: &str) -> Option<String> {
    match path {
        "commands/copy.vert" => return Some(COPY_VERT.into()),
        "commands/copy.frag" => return Some(COPY_FRAG.into()),
        _ => {}
    }
    let parts: Vec<&str> = path.split('/').collect();
    let repaired = match parts[..] {
        ["workshop", id, _, file, ..] => files.read(&format!("zcompat/scene/shaders/{id}/{file}")),
        _ => None,
    };
    let found = repaired.or_else(|| files.read(&format!("shaders/{path}")))?;
    Some(String::from_utf8_lossy(&found).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Memory;

    #[test]
    fn extensions() {
        assert_eq!(with_extension("common", "h"), "common.h");
        assert_eq!(with_extension("foo.inc", "h"), "foo.h");
        assert_eq!(with_extension("a/b.c", "vert"), "a/b.vert");
        assert_eq!(with_extension("a.b/c", "frag"), "a.b/c.frag");
        assert_eq!(with_extension(".hidden", "h"), ".hidden.h");
    }

    #[test]
    fn repaired_shaders_go_first() {
        let mut files = Memory::default();
        files.insert("zcompat/scene/shaders/123/foo.frag", "A");
        files.insert("shaders/workshop/123/effects/foo.frag", "B");
        files.insert("shaders/workshop/123/foo.frag", "C");
        let read = |path| read_shader_file(&files, path);
        assert_eq!(read("workshop/123/effects/foo.frag").as_deref(), Some("A"));
        assert_eq!(read("workshop/123/foo.frag").as_deref(), Some("C"));
        assert!(read("commands/copy.vert").is_some());
    }
}

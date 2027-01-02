//! Turns Wallpaper Engine shaders into modules the GPU library takes as they are.
//!
//! Wallpaper Engine's shaders are written in a dialect of GLSL that real GLSL compilers refuse.
//! They're translated while a scene loads, never while it's shown:
//! 1. [`we`] handles what is special to Wallpaper Engine as plain text: includes, options
//!    ("combos") and the settings written in comments.
//! 2. [`glsl`] reads the result forgivingly and writes it again as strict GLSL 4.50.
//! 3. [`merge`] and [`backend`] make one module out of both stages and check it.
//! 4. [`reflect`] says where the module wants its values and textures.
//!
//! What goes where: group 0 holds the values of the pass (0) and of the frame (1), group 1 the
//! texture (2N) and sampler (2N + 1) of slot N.
//!
//! This is the `lumenwall-shader` crate of <https://github.com/simnJS/lumenwall>, by Simon Gay
//! and Lumen contributors, used under the MIT license in `LICENSE-MIT`. Changed for Walltone:
//! includes inside `#if` stay there, more of what real wallpapers contain is accepted, and the
//! caches are gone.

pub mod backend;
pub mod glsl;
pub mod merge;
pub mod reflect;
mod source;
pub mod we;

use std::collections::HashMap;
use std::fmt;
use std::hash::Hash;
use std::sync::{Arc, Mutex, OnceLock};

use rayon::prelude::*;

use crate::files::Files;
pub use backend::CompiledProgram;
pub use glsl::Stage;
pub use reflect::*;
pub use we::annotations::{ConstantValue, SamplerParam, UniformParam, UniformValue, UnitParams};
pub use we::combos::{Combos, PassCombos, SlotTexture};
pub use we::material::{TextureCandidate, TextureSources, TextureStacks};

#[derive(Clone, Debug)]
pub enum ShaderError {
    NotFound(String),
    Preprocess(String),
    Frontend(String),
    Backend { stage: &'static str, message: String },
}

impl fmt::Display for ShaderError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            ShaderError::NotFound(path) => write!(f, "shaders/{path} is missing"),
            ShaderError::Preprocess(message) => write!(f, "preprocessing: {message}"),
            ShaderError::Frontend(message) => write!(f, "translation: {message}"),
            ShaderError::Backend { stage, message } => write!(f, "{stage}: {message}"),
        }
    }
}

impl std::error::Error for ShaderError {}

impl From<glsl::FrontendError> for ShaderError {
    fn from(e: glsl::FrontendError) -> Self {
        ShaderError::Frontend(e.to_string())
    }
}

/// A shader by its name, without extension (`effects/pulse`), and the options to build it with.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PassRequest {
    pub shader: String,
    pub combos: PassCombos,
}

/// What a shader looks like once its options are applied, before it's translated.
#[derive(Clone, Debug)]
pub struct Sources {
    pub vertex: String,
    pub fragment: String,
    pub vertex_params: UnitParams,
    pub fragment_params: UnitParams,
    /// Options the shader has beyond those asked for, with their values.
    pub vertex_combos: Combos,
    pub fragment_combos: Combos,
    pub warnings: Vec<String>,
}

impl Sources {
    /// The strict GLSL made from both stages.
    pub fn to_glsl(&self) -> Result<(String, String), ShaderError> {
        let t = glsl::translate(&self.vertex, &self.fragment)?;
        Ok((t.vertex, t.fragment))
    }
}

/// A shader that is ready to use. Passes that come down to the same code share the program.
#[derive(Clone, Debug)]
pub struct PassShader {
    pub program: Arc<CompiledProgram>,
    pub vertex_params: UnitParams,
    pub fragment_params: UnitParams,
    pub vertex_combos: Combos,
    pub fragment_combos: Combos,
    pub warnings: Vec<String>,
}

impl PassShader {
    pub fn reflection(&self) -> &ProgramReflection {
        &self.program.reflection
    }

    /// The value behind a `constantshadervalues` key and where it goes. `None` if the shader
    /// doesn't have it or never uses it.
    pub fn constant(&self, key: &str) -> Option<(&UniformParam, &UniformMember)> {
        let (vertex, fragment) = (&self.vertex_params.uniforms, &self.fragment_params.uniforms);
        let param = we::material::find_constant(vertex, fragment, key)?;
        Some((param, self.reflection().uniform(&param.uniform)?))
    }

    pub fn texture_stacks(&self, sources: &TextureSources) -> TextureStacks {
        let (vertex, fragment) = (&self.vertex_params.samplers, &self.fragment_params.samplers);
        we::material::texture_stacks(vertex, fragment, sources)
    }

    /// What the values of the pass start as: zeros, and the defaults of its settings.
    pub fn initial_uniforms(&self) -> Vec<u8> {
        let Some(block) = &self.reflection().uniform_block else { return Vec::new() };
        let mut out = vec![0; block.size as usize];
        // A setting that both stages have starts as the vertex stage says, so that goes last.
        let params = self.vertex_params.uniforms.iter().chain(&self.fragment_params.uniforms);
        for param in params.rev().filter(|p| p.material_key.is_some()) {
            if let Some(member) = self.reflection().uniform(&param.uniform) {
                param.default.write(member, &mut out);
            }
        }
        out
    }
}

/// Results that several threads may want at once: the first one works it out.
struct Once<K, V>(Mutex<HashMap<K, Arc<OnceLock<V>>>>);

impl<K: Eq + Hash, V: Clone> Once<K, V> {
    fn new() -> Self {
        Once(Mutex::new(HashMap::new()))
    }

    fn get(&self, key: K, make: impl FnOnce() -> V) -> V {
        let cell = {
            let mut known = self.0.lock().unwrap_or_else(|e| e.into_inner());
            known.entry(key).or_default().clone()
        };
        cell.get_or_init(make).clone()
    }
}

type Shared<T> = Result<Arc<T>, ShaderError>;

/// Translates the shaders of one scene. Most passes of a scene use the same few shaders, so
/// everything is done once and remembered.
pub struct Translator<'a> {
    files: &'a dyn Files,
    units: Once<String, Shared<we::ScannedUnit>>,
    textures: Once<String, Option<SlotTexture>>,
    programs: Once<(String, String), Shared<CompiledProgram>>,
}

impl<'a> Translator<'a> {
    pub fn new(files: &'a dyn Files) -> Self {
        Translator { files, units: Once::new(), textures: Once::new(), programs: Once::new() }
    }

    fn unit(&self, path: String) -> Shared<we::ScannedUnit> {
        self.units.get(path.clone(), || {
            let text = source::read_shader_file(self.files, &path);
            let text = text.ok_or(ShaderError::NotFound(path))?;
            we::preprocess_unit(self.files, &text).map(Arc::new)
        })
    }

    /// What a shader may ask about a texture, by the texture's name.
    pub fn texture(&self, name: &str) -> Option<SlotTexture> {
        self.textures.get(name.to_owned(), || {
            let file = self.files.read(&format!("materials/{name}.tex"))?;
            let (format, parts) = crate::tex::format_and_parts(&file).ok()?;
            Some(SlotTexture { format, parts })
        })
    }

    /// Everything up to the translation.
    pub fn sources(&self, request: &PassRequest) -> Result<Sources, ShaderError> {
        let vertex = self.unit(source::with_extension(&request.shader, "vert"))?;
        let fragment = self.unit(source::with_extension(&request.shader, "frag"))?;
        let mut warnings = Vec::new();
        for (stage, unit) in [("vertex", &vertex), ("fragment", &fragment)] {
            warnings.extend(unit.warnings.iter().map(|w| format!("{stage}: {w}")));
        }
        let combos = &request.combos;
        let format = |name: &str| self.texture(name).map(|t| t.format);
        let params = |unit: &we::ScannedUnit, warnings: &mut Vec<String>| {
            let annotations = unit.items.iter().filter_map(|item| match item {
                we::ScanItem::Annotation(a) => Some(a),
                we::ScanItem::Combo(_) => None,
            });
            let params = we::annotations::interpret(&annotations.collect::<Vec<_>>(), warnings);
            let found =
                we::combos::discover(&unit.items, &params.samplers, combos, format, warnings);
            (params, found)
        };
        let (vertex_params, vertex_combos) = params(&vertex, &mut warnings);
        let (fragment_params, fragment_combos) = params(&fragment, &mut warnings);
        let vertex_body = we::assemble::widen_vertex_varyings(&vertex.body, &fragment.body);
        let fragment_body = we::assemble::adapt_texcoord(&fragment.body);
        let fragment_body = we::assemble::add_missing_varyings(&vertex_body, &fragment_body);
        let defines = we::combos::defines(combos, &vertex_combos, &fragment_combos);
        let vertex = we::assemble::assemble(Stage::Vertex, &defines, &vertex_body);
        let defines = we::combos::defines(combos, &fragment_combos, &vertex_combos);
        let fragment = we::assemble::assemble(Stage::Fragment, &defines, &fragment_body);
        Ok(Sources {
            vertex,
            fragment,
            vertex_params,
            fragment_params,
            vertex_combos,
            fragment_combos,
            warnings,
        })
    }

    pub fn load(&self, request: &PassRequest) -> Result<PassShader, ShaderError> {
        let s = self.sources(request)?;
        let key = (s.vertex.clone(), s.fragment.clone());
        let program = self.programs.get(key, || {
            let translated = glsl::translate(&s.vertex, &s.fragment)?;
            backend::compile_translated(&translated).map(Arc::new)
        })?;
        Ok(PassShader {
            program,
            vertex_params: s.vertex_params,
            fragment_params: s.fragment_params,
            vertex_combos: s.vertex_combos,
            fragment_combos: s.fragment_combos,
            warnings: s.warnings,
        })
    }

    /// Loads many at once, on all processors. The results are in the same order.
    pub fn load_all(&self, requests: &[PassRequest]) -> Vec<Result<PassShader, ShaderError>> {
        requests.par_iter().map(|request| self.load(request)).collect()
    }
}

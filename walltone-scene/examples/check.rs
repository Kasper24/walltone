//! Reads every scene of a Steam library and translates all of its shaders, to see what doesn't
//! work yet. Draws nothing.
//!
//! `cargo run --release -p walltone-scene --example check -- <steamapps>`

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rayon::prelude::*;
use serde_json::Value;
use walltone_scene::files::{Files, Folder, Layers, Package};
use walltone_scene::material::{self, Action, Effect, Pass};
use walltone_scene::model::Model;
use walltone_scene::shader::{PassShader, Translator};
use walltone_scene::tex::{Content, Texture};

#[derive(Default)]
struct Report {
    /// Kind of thing → how many there are, and what went wrong with each that failed.
    kinds: BTreeMap<&'static str, (usize, Vec<String>)>,
}

impl Report {
    fn add(&mut self, kind: &'static str, place: &str, result: Result<(), String>) {
        let (count, problems) = self.kinds.entry(kind).or_default();
        *count += 1;
        if let Err(e) = result {
            problems.push(format!("{place}: {}", e.replace('\n', " ")));
        }
    }

    fn merge(mut self, other: Report) -> Report {
        for (kind, (count, problems)) in other.kinds {
            let mine = self.kinds.entry(kind).or_default();
            mine.0 += count;
            mine.1.extend(problems);
        }
        self
    }
}

fn main() {
    let steam = PathBuf::from(std::env::args().nth(1).expect("the path of a steamapps folder"));
    let assets = Folder(steam.join("common/wallpaper_engine/assets"));
    let workshop = std::fs::read_dir(steam.join("workshop/content/431960")).expect("workshop");
    let mut packages: Vec<PathBuf> = workshop
        .flatten()
        .flat_map(|entry| ["scene.pkg", "gifscene.pkg"].map(|name| entry.path().join(name)))
        .filter(|path| path.is_file())
        .collect();
    packages.sort();
    let started = Instant::now();
    let report =
        packages.par_iter().map(|path| check(path, &assets)).reduce(Report::default, Report::merge);
    for (kind, (count, problems)) in &report.kinds {
        println!("{kind}: {} of {count} fine", count - problems.len());
        problems.iter().for_each(|p| println!("    {}", p.chars().take(400).collect::<String>()));
    }
    println!("{:.1} s", started.elapsed().as_secs_f32());
}

fn check(path: &Path, assets: &Folder) -> Report {
    let mut report = Report::default();
    let id = path.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy();
    let package = Package::open(path);
    let package = match package {
        Ok(package) => {
            report.add("package", &id, Ok(()));
            package
        }
        Err(e) => {
            report.add("package", &id, Err(e.to_string()));
            return report;
        }
    };
    let text = |e: walltone_scene::Error| e.to_string();
    for name in package.names() {
        let place = format!("{id}/{name}");
        let data = package.read(name).expect("listed files can be read");
        match name.rsplit('.').next() {
            Some("json") => report.add("json", &place, package.json(name).map(drop).map_err(text)),
            Some("mdl") => report.add("model", &place, Model::read(&data).map(drop).map_err(text)),
            Some("tex") => report.add("picture", &place, picture(&data)),
            _ => {}
        }
    }
    let files = Layers(vec![&package, assets]);
    let translator = Translator::new(&files);
    let file = path.with_extension("json");
    let scene = files.json(&file.file_name().unwrap_or_default().to_string_lossy());
    let mut wanted = Vec::new();
    match scene {
        Ok(scene) => passes(&files, &scene, &mut wanted, &mut report),
        Err(e) => report.add("material", &id, Err(e.to_string())),
    }
    for (place, pass) in wanted {
        for name in pass.textures.values().filter(|name| !name.starts_with(['_', '$'])) {
            let found = files.read(&format!("materials/{name}.tex")).is_some();
            report.add("texture", &id, found.then_some(()).ok_or(format!("{name} is missing")));
        }
        let place = format!("{id}: {place}: {}", pass.shader);
        let result = catch_unwind(AssertUnwindSafe(|| {
            let shader = translator.load(&pass.request(&translator)).map_err(|e| e.to_string())?;
            write(&shader)
        }));
        report.add("shader", &place, result.unwrap_or_else(|_| Err("panic".into())));
    }
    report
}

fn picture(data: &[u8]) -> Result<(), String> {
    let texture = Texture::read(data).map_err(|e| e.to_string())?;
    for level in texture.images.iter().flatten() {
        let needed = texture.format.bytes(level.width, level.height) * u64::from(level.depth);
        match texture.content(level) {
            Content::Pixels if (level.data.len() as u64) < needed => {
                return Err(format!("{} bytes instead of {needed}", level.data.len()));
            }
            Content::Image => {
                let image = image::ImageReader::new(std::io::Cursor::new(&level.data));
                let image = image.with_guessed_format().map_err(|e| e.to_string())?;
                let size = image.into_dimensions().map_err(|e| e.to_string())?;
                if size != (level.width, level.height) {
                    return Err(format!("{size:?} instead of {}x{}", level.width, level.height));
                }
            }
            Content::Pixels | Content::Video => {}
        }
    }
    Ok(())
}

/// Every pass the layers and particles of a scene are drawn with.
fn passes(files: &dyn Files, scene: &Value, all: &mut Vec<(String, Pass)>, report: &mut Report) {
    let text = |v: &Value, key| v.get(key).and_then(Value::as_str).map(str::to_owned);
    let list = |v: &Value, key| v.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    // The passes of the material that a model or a particle file names.
    let material = |file: &str, report: &mut Report| {
        let passes = files.json(file).and_then(|json| match text(&json, "material") {
            Some(path) => material::read(files, &path),
            None => Ok(Vec::new()),
        });
        report.add("material", file, passes.as_ref().map(drop).map_err(|e| e.to_string()));
        passes.unwrap_or_default()
    };
    for object in list(scene, "objects") {
        if let Some(image) = text(&object, "image") {
            let passes = material(&image, report);
            all.extend(passes.into_iter().map(|pass| (image.clone(), pass)));
            for effect in list(&object, "effects") {
                let Some(file) = text(&effect, "file") else { continue };
                let read = Effect::read(files, &file, &list(&effect, "passes"));
                report.add("effect", &file, read.as_ref().map(drop).map_err(|e| e.to_string()));
                for step in read.unwrap_or_default().steps {
                    if let Action::Draw(pass) = step.action {
                        all.push((file.clone(), pass));
                    }
                }
            }
        }
        if let Some(particle) = text(&object, "particle") {
            for mut pass in material(&particle, report) {
                pass.overrides.insert("THICKFORMAT".into(), 1);
                let renderers = list(&files.json(&particle).unwrap_or_default(), "renderer");
                for renderer in renderers.iter().filter_map(|r| text(r, "name")) {
                    match &renderer[..] {
                        "rope" => pass.shader = "genericropeparticle".into(),
                        "spritetrail" | "ropetrail" => {
                            pass.overrides.insert("TRAILRENDERER".into(), 1);
                        }
                        _ => {}
                    }
                }
                all.push((particle.clone(), pass));
            }
        }
    }
}

/// Writes the shader the way each system wants it.
fn write(shader: &PassShader) -> Result<(), String> {
    use naga::back::{hlsl, msl, spv};
    let module = &shader.program.module;
    let mut validator = naga::valid::Validator::new(Default::default(), Default::default());
    let info = validator.validate(module).map_err(|e| format!("check: {e}"))?;
    spv::write_vec(module, &info, &spv::Options::default(), None)
        .map_err(|e| format!("Vulkan: {e}"))?;
    hlsl::Writer::new(&mut String::new(), &hlsl::Options::default(), &Default::default())
        .write(module, &info, None)
        .map_err(|e| format!("Direct3D: {e}"))?;
    let options = msl::Options { fake_missing_bindings: true, ..Default::default() };
    msl::write_string(module, &info, &options, &Default::default())
        .map_err(|e| format!("Metal: {e}"))?;
    Ok(())
}

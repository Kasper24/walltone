//! Showing wallpapers and writing themes. All of this takes a while, so it is
//! meant to run on another thread.

use crate::engine;
use crate::library::{Kind, Wallpaper};
use crate::options::Changes;
use crate::settings::{Settings, Template};
use crate::theme::{template, Theme};
use crate::thumbnails::hide_window;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use walltone_protocol::{
    Client, Effect, Output, Preview, Request, Scaling, Scene, Status, Target, Transition,
};

/// How a wallpaper should look. What belongs to the wallpaper itself is
/// remembered for each of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Look {
    /// The ids of outputs. Empty means all.
    #[serde(skip)]
    pub outputs: Vec<String>,
    #[serde(skip)]
    pub transition: Transition,
    pub scaling: Scaling,
    pub effects: Vec<Effect>,
    pub background: String,
    pub mute: bool,
    pub speed: f32,
    pub engine: engine::Options,
    /// What can only be changed about this one.
    pub own: Changes,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            outputs: Vec::new(),
            scaling: Scaling::Fill,
            transition: Transition::default(),
            effects: Vec::new(),
            background: "#000000".into(),
            mute: false,
            speed: 1.0,
            engine: engine::Options::default(),
            own: Changes::new(),
        }
    }
}

/// For playlists, where the daemon does not need us for anything else.
pub fn show_scene(settings: &Settings, folder: &Path, outputs: &[String]) -> Result<(), String> {
    let wallpaper = Wallpaper::from_project(folder)?;
    let look = settings.desktop.looks.get(&wallpaper.key()).cloned().unwrap_or_default();
    let mut screens = engine::remembered(&settings.internal.last_wallpaper, outputs);
    screens.extend(on_outputs(&wallpaper, &look, outputs));
    engine::show(&screens, &settings.wallpaper_sources.wallpaper_engine_assets_folder)
}

/// Only leaves those that belong to other outputs.
pub fn end_scenes(settings: &Settings, outputs: &[String]) -> Result<(), String> {
    let screens = engine::remembered(&settings.internal.last_wallpaper, outputs);
    engine::show(&screens, &settings.wallpaper_sources.wallpaper_engine_assets_folder)
}

fn on_outputs<'a>(
    wallpaper: &'a Wallpaper,
    look: &'a Look,
    outputs: &'a [String],
) -> impl Iterator<Item = engine::Screen> + 'a {
    outputs.iter().map(|output| engine::Screen {
        output: output.clone(),
        project: wallpaper.path.clone(),
        scaling: Some(look.scaling),
        options: look.engine.clone(),
        own: look.own.clone(),
    })
}

/// How to bring a scene back later.
pub fn saved_scene(wallpaper: &Wallpaper, look: &Look, outputs: &[String]) -> Value {
    let mut extra = Map::new();
    extra.insert("wallpaperEngineOptions".into(), to_json(&look.engine));
    extra.insert("wallpaperEngineProperties".into(), to_json(&look.own));
    wallpaper.to_saved(outputs, look.scaling, extra)
}

/// Shows a wallpaper. Returns what to remember for each output.
///
/// The second part has problems that did not prevent it from being shown.
pub fn show(
    wallpaper: &Wallpaper,
    look: &Look,
    settings: &Settings,
) -> Result<(Map<String, Value>, Vec<String>), String> {
    let mut client = Client::connect_or_start().map_err(sentence)?;
    let all: Vec<Output> = client.query(Request::Outputs).map_err(sentence)?;
    let outputs: Vec<String> = if look.outputs.is_empty() {
        all.iter().map(|output| output.id.clone()).collect()
    } else {
        look.outputs.clone()
    };
    // The one that a picture should fit.
    let area = |output: &Output| u64::from(output.pixel_width) * u64::from(output.pixel_height);
    let largest = all.iter().max_by_key(|output| (outputs.contains(&output.id), area(output)));
    let Some(largest) = largest else { return Err("No screen was found.".into()) };
    let picture = std::env::temp_dir().join(format!("walltone-preview-{}.png", std::process::id()));
    let copies = &settings.theme_output.wallpaper_copy_destinations;
    let copies: Vec<_> = copies.iter().filter(|path| !path.trim().is_empty()).collect();
    let last = &settings.internal.last_wallpaper;
    let assets = &settings.wallpaper_sources.wallpaper_engine_assets_folder;
    let mut problems = Vec::new();

    if let Some(source) = wallpaper.source() {
        let mut scene = Scene::new(source);
        let target = |id: &String| Target { id: id.clone(), scaling: None };
        scene.outputs = look.outputs.iter().map(target).collect();
        scene.scaling = look.scaling;
        scene.transition = look.transition.clone();
        scene.effects = look.effects.clone();
        scene.background = Some(look.background.clone());
        scene.mute = Some(look.mute);
        scene.speed = look.speed;
        client.request(Request::Set(scene)).map_err(sentence)?;
        // Its windows would cover the new wallpaper, or be covered by it.
        if engine::is_running() {
            problems.extend(engine::show(&engine::remembered(last, &outputs), assets).err());
        }
    } else {
        let mut screens = engine::remembered(last, &outputs);
        screens.extend(on_outputs(wallpaper, look, &outputs));
        engine::show(&screens, assets)?;
        // Otherwise it would come back the next time the daemon starts.
        // It takes a while to load, and until then there should be something to see.
        let request = Request::Clear { outputs: outputs.clone(), after_ms: 4000 };
        client.request(request).map_err(sentence)?;
        if !copies.is_empty() {
            let mut screen = screens[screens.len() - 1].clone();
            screen.output.clone_from(&largest.id);
            let size = (largest.pixel_width, largest.pixel_height);
            let web = wallpaper.project.as_ref().is_some_and(|project| project.kind == "web");
            if let Err(error) = engine::picture(&screen, size, web, assets, &picture) {
                // What there is may be blank.
                let _ = fs::remove_file(&picture);
                problems.push(match still(&wallpaper.preview, &picture) {
                    Ok(()) => format!("{error} Its small preview was saved instead."),
                    Err(_) => error,
                });
            }
        }
    }

    if !copies.is_empty() {
        let drawn = wallpaper.source().map_or(Ok(()), |source| {
            // An image is worth keeping whole. The rest has no size of its own.
            let image = wallpaper.kind == Kind::Image;
            let own = if image { image_size(&wallpaper.path) } else { None };
            let (width, height) = own.unwrap_or((largest.pixel_width, largest.pixel_height));
            let request = Request::Preview(Preview {
                source,
                scaling: look.scaling,
                effects: look.effects.clone(),
                background: Some(look.background.clone()),
                width,
                height,
                path: picture.to_string_lossy().into_owned(),
            });
            client.request(request).map(drop).map_err(sentence)
        });
        // What went wrong with a picture of a scene has been said already.
        if drawn.is_err() || picture.exists() {
            problems.extend(drawn.and_then(|()| copy(wallpaper, &picture, &copies)).err());
        }
        let _ = fs::remove_file(&picture);
    }
    let saved = match wallpaper.source() {
        Some(_) => wallpaper.to_saved(&outputs, look.scaling, Map::new()),
        None => saved_scene(wallpaper, look, &outputs),
    };
    Ok((outputs.into_iter().map(|output| (output, saved.clone())).collect(), problems))
}

fn to_json(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).unwrap_or_default()
}

pub fn sentence(error: impl std::fmt::Display) -> String {
    let error = error.to_string();
    let mut chars = error.chars();
    let mut text: String =
        chars.next().into_iter().flat_map(char::to_uppercase).chain(chars).collect();
    if !text.ends_with(['.', '!', '?']) {
        text.push('.');
    }
    text
}

/// Puts a picture of the wallpaper everywhere the settings ask for one.
fn copy(wallpaper: &Wallpaper, picture: &Path, destinations: &[&String]) -> Result<(), String> {
    let details = wallpaper.details();
    let context = template::context(&borrowed(&details), None);
    destinations.iter().try_for_each(|destination| {
        let path = crate::library::expand_home(&template::render(destination, &context)?);
        with_folder(&path, || fs::copy(picture, &path).map(drop))
            .map_err(|e| format!("Could not copy the wallpaper to {}: {e}", path.display()))
    })
}

/// How large an image is when it is the right way up. Huge ones get the size
/// that fits into 8K.
fn image_size(path: &Path) -> Option<(u32, u32)> {
    use image::metadata::Orientation;
    use image::ImageDecoder;
    const LIMIT: u32 = 7680;
    let reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let (mut width, mut height) = decoder.dimensions();
    if matches!(
        decoder.orientation().ok()?,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    ) {
        (width, height) = (height, width);
    }
    let longest = width.max(height);
    if longest > LIMIT {
        let scale = |side: u32| {
            let side = u64::from(side) * u64::from(LIMIT) / u64::from(longest);
            u32::try_from(side).unwrap_or(LIMIT).max(1)
        };
        (width, height) = (scale(width), scale(height));
    }
    Some((width, height))
}

/// Saves an image, or the start of an animation, as a PNG.
fn still(from: &Path, to: &Path) -> Result<(), String> {
    let reader = image::ImageReader::open(from).and_then(image::ImageReader::with_guessed_format);
    let picture = reader.map_err(|e| e.to_string())?.decode().map_err(|e| e.to_string())?;
    picture.save(to).map_err(|e| e.to_string())
}

fn with_folder(path: &Path, write: impl FnOnce() -> std::io::Result<()>) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    write()
}

fn borrowed<'a>(details: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    details.iter().map(|(key, value)| (*key, value.as_str())).collect()
}

/// Fills in all templates. Problems with one do not stop the others.
pub fn write_theme(
    wallpaper: &Wallpaper,
    theme: &Theme,
    templates: &[Template],
) -> Result<usize, Vec<String>> {
    let details = wallpaper.details();
    let context = template::context(&borrowed(&details), Some(theme));
    let problems: Vec<_> =
        templates.iter().filter_map(|template| write_template(template, &context).err()).collect();
    if problems.is_empty() {
        Ok(templates.len())
    } else {
        Err(problems)
    }
}

fn write_template(template: &Template, context: &template::Value) -> Result<(), String> {
    if template.src.trim().is_empty() || template.dest.trim().is_empty() {
        return Err("A template needs both a source and a destination.".into());
    }
    let source = crate::library::expand_home(&template.src);
    let at = |e: &dyn std::fmt::Display| format!("{}: {e}", source.display());
    let text = fs::read_to_string(&source).map_err(|e| at(&e))?;
    let rendered = template::render(&text, context).map_err(|e| at(&e))?;
    let destination: PathBuf =
        crate::library::expand_home(&template::render(&template.dest, context)?);
    with_folder(&destination, || fs::write(&destination, rendered))
        .map_err(|e| format!("Could not write {}: {e}", destination.display()))?;
    if !template.post_hook.trim().is_empty() {
        let hook = template::render(&template.post_hook, context)?;
        run_hook(&hook).map_err(|e| format!("The command for {} failed: {e}", source.display()))?;
    }
    Ok(())
}

/// Runs a command in the shell and waits for it.
fn run_hook(hook: &str) -> Result<(), String> {
    #[cfg(windows)]
    let mut command = {
        // It has its own idea of quotes, and takes what is between the outer ones as it is.
        let mut command = Command::new("cmd");
        let line = format!("/S /C \"{hook}\"");
        std::os::windows::process::CommandExt::raw_arg(&mut command, line);
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = Command::new("sh");
        command.args(["-c", hook]);
        command
    };
    hide_window(&mut command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;

    // Programs left running in the background keep this open, so there may
    // never be an end to it.
    let errors = Arc::new(Mutex::new(Vec::new()));
    let reader = child.stderr.take().map(|mut from| {
        let errors = Arc::clone(&errors);
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(count @ 1..) = from.read(&mut buffer) {
                let Ok(mut errors) = errors.lock() else { return };
                errors.extend_from_slice(&buffer[..count]);
                let excess = errors.len().saturating_sub(64 * 1024);
                errors.drain(..excess);
            }
        })
    });
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_millis(300);
    while reader.as_ref().is_some_and(|r| !r.is_finished()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let errors = errors.lock().map(|errors| String::from_utf8_lossy(&errors).into_owned());
    let errors = errors.unwrap_or_default();
    let last = errors.lines().rfind(|line| !line.trim().is_empty()).map(str::trim);
    Err(last.map_or_else(|| status.to_string(), |line| format!("{line} ({status})")))
}

/// Brings back the last wallpaper, for when the user logs in.
pub fn restore(settings: &Settings) -> Result<(), String> {
    // The daemon remembers its own wallpapers and needs no help with those.
    let mut client = Client::connect_or_start().map_err(sentence)?;
    let status: Status = client.query(Request::Status).map_err(sentence)?;
    let current = status.playlist.and_then(|playlist| playlist.current);
    if current.is_some_and(|path| Path::new(&path).is_dir()) {
        // Scenes from a playlist bring back those on other outputs as well.
        return Ok(());
    }
    let screens = engine::remembered(&settings.internal.last_wallpaper, &[]);
    if screens.is_empty() || engine::is_running() {
        return Ok(());
    }
    engine::show(&screens, &settings.wallpaper_sources.wallpaper_engine_assets_folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn theme() -> Theme {
        use crate::theme::{color::Color, Variants};
        let variants = Variants {
            dark: vec![("base00", Color::new(1, 2, 3))],
            light: vec![("base00", Color::new(4, 5, 6))],
        };
        Theme { base16: variants.clone(), material: variants }
    }

    #[cfg(unix)]
    #[test]
    fn templates_are_written_and_commands_run() {
        let root = std::env::temp_dir().join(format!("walltone-apply-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("in"), "${theme.base16.dark.base00} ${wallpaper.name}\n").unwrap();
        let text = |name: &str| root.join(name).to_str().unwrap().to_string();
        let good = Template {
            src: text("in"),
            dest: text("${wallpaper.name}/out"),
            // Leaves something running, which must not be waited for.
            post_hook: format!(
                "sleep 30 & for d in a b; do echo \"$${{d}} ${{wallpaper.id}}\" >> {}; done",
                text("log")
            ),
        };
        let bad =
            Template { post_hook: "echo first >&2; echo oops >&2; exit 3".into(), ..good.clone() };
        let missing = Template { src: text("nothing"), ..good.clone() };
        let wallpaper = Wallpaper::from_file(Path::new("/x/Big Tree.png"));

        let started = Instant::now();
        assert_eq!(write_theme(&wallpaper, &theme(), std::slice::from_ref(&good)), Ok(1));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(fs::read_to_string(root.join("bigtree/out")).unwrap(), "#010203 bigtree\n");
        assert_eq!(fs::read_to_string(root.join("log")).unwrap(), "a bigtree\nb bigtree\n");

        let problems = write_theme(&wallpaper, &theme(), &[missing, bad, good]).unwrap_err();
        assert_eq!(problems.len(), 2);
        assert!(problems[1].contains("oops (exit status: 3)"), "{problems:?}");
        assert_eq!(fs::read_to_string(root.join("log")).unwrap().lines().count(), 4);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn pictures_keep_the_size_of_the_image() {
        let root = std::env::temp_dir().join(format!("walltone-picture-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        // The endings are wrong on purpose. Steam has no names for previews.
        for (width, height, size) in [(30, 20, (30, 20)), (9000, 3, (7680, 2))] {
            let file = root.join("image");
            image::RgbImage::new(width, height)
                .save_with_format(&file, image::ImageFormat::Bmp)
                .unwrap();
            assert_eq!(image_size(&file), Some(size));
        }
        let animation = root.join("preview.jpg");
        image::RgbaImage::new(8, 4).save_with_format(&animation, image::ImageFormat::Gif).unwrap();
        still(&animation, &root.join("still.png")).unwrap();
        assert_eq!(image::image_dimensions(root.join("still.png")).unwrap(), (8, 4));
        assert_eq!(image_size(&root.join("nothing")), None);
        assert!(still(&root.join("nothing"), &root.join("still.png")).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn errors_become_sentences() {
        assert_eq!(sentence("the file is gone"), "The file is gone.");
        assert_eq!(sentence("Done."), "Done.");
    }
}

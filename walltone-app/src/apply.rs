//! Showing wallpapers and writing themes. All of this takes a while, so it is
//! meant to run on another thread.

use crate::engine;
use crate::library::Wallpaper;
use crate::settings::{Settings, Template};
use crate::theme::{template, Theme};
use crate::thumbnails::hide_window;
use serde_json::{Map, Value};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use walltone_protocol::{
    Client, Effect, Output, Preview, Request, Scaling, Scene, Target, Transition,
};

/// How a wallpaper should look.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    /// The ids of outputs. Empty means all.
    pub outputs: Vec<String>,
    pub scaling: Scaling,
    pub transition: Transition,
    pub effects: Vec<Effect>,
    pub background: String,
    pub mute: bool,
    pub speed: f32,
    pub engine: engine::Options,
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
        }
    }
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
        all.into_iter().map(|output| output.id).collect()
    } else {
        look.outputs.clone()
    };
    if outputs.is_empty() {
        return Err("No screen was found.".into());
    }
    let last = &settings.internal.last_wallpaper;
    let assets = &settings.wallpaper_sources.wallpaper_engine_assets_folder;
    let mut problems = Vec::new();
    let mut extra = Map::new();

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
        screens.extend(outputs.iter().map(|output| engine::Screen {
            output: output.clone(),
            project: wallpaper.path.clone(),
            scaling: Some(look.scaling),
            options: look.engine.clone(),
        }));
        engine::show(&screens, assets)?;
        // Otherwise it would come back the next time the daemon starts.
        client.request(Request::Clear { outputs: outputs.clone() }).map_err(sentence)?;
        extra.insert("wallpaperEngineOptions".into(), to_json(&look.engine));
    }

    if let Err(error) = copy(wallpaper, look, settings, &mut client) {
        problems.push(error);
    }
    let saved = wallpaper.to_saved(&outputs, look.scaling, extra);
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
fn copy(
    wallpaper: &Wallpaper,
    look: &Look,
    settings: &Settings,
    client: &mut Client,
) -> Result<(), String> {
    let destinations = &settings.theme_output.wallpaper_copy_destinations;
    let destinations: Vec<_> = destinations.iter().filter(|path| !path.trim().is_empty()).collect();
    if destinations.is_empty() {
        return Ok(());
    }
    let details = wallpaper.details();
    let context = template::context(&borrowed(&details), None);
    let picture = std::env::temp_dir().join(format!("walltone-preview-{}.png", std::process::id()));
    let result = match wallpaper.source() {
        Some(source) => client
            .request(Request::Preview(Preview {
                source,
                scaling: look.scaling,
                effects: look.effects.clone(),
                background: Some(look.background.clone()),
                width: 1280,
                height: 720,
                path: picture.to_string_lossy().into_owned(),
            }))
            .map(drop)
            .map_err(sentence),
        None => engine::preview(
            &wallpaper.path,
            &settings.wallpaper_sources.wallpaper_engine_assets_folder,
            &picture,
        ),
    };
    let result = result.and_then(|()| {
        destinations.iter().try_for_each(|destination| {
            let path = crate::library::expand_home(&template::render(destination, &context)?);
            with_folder(&path, || fs::copy(&picture, &path).map(drop))
                .map_err(|e| format!("Could not copy the wallpaper to {}: {e}", path.display()))
        })
    });
    let _ = fs::remove_file(&picture);
    result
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
    Client::connect_or_start().map_err(sentence)?;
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
    fn errors_become_sentences() {
        assert_eq!(sentence("the file is gone"), "The file is gone.");
        assert_eq!(sentence("Done."), "Done.");
    }
}

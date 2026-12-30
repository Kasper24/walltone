//! Scenes and web pages made for Wallpaper Engine, which only
//! `linux-wallpaperengine` can show.

use crate::library::{Kind, Wallpaper};
use crate::options::{for_engine, Changes};
use crate::settings::Settings;
use crate::steam_here::Steam;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use walltone_protocol::Scaling;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Options {
    pub silent: bool,
    pub volume: u32,
    pub no_automute: bool,
    pub no_audio_processing: bool,
    pub fps: u32,
    pub clamping: Clamping,
    pub disable_mouse: bool,
    pub disable_parallax: bool,
    pub no_fullscreen_pause: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            silent: false,
            volume: 100,
            no_automute: false,
            no_audio_processing: false,
            fps: 24,
            clamping: Clamping::default(),
            disable_mouse: false,
            disable_parallax: false,
            no_fullscreen_pause: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Clamping {
    #[default]
    Clamp,
    Border,
    Repeat,
}

impl Clamping {
    pub const ALL: [Self; 3] = [Self::Clamp, Self::Border, Self::Repeat];

    pub fn name(self) -> &'static str {
        match self {
            Self::Clamp => "clamp",
            Self::Border => "border",
            Self::Repeat => "repeat",
        }
    }
}

/// What one output shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub output: String,
    pub project: PathBuf,
    /// The engine has a default of its own.
    pub scaling: Option<Scaling>,
    pub options: Options,
    /// What only this scene has.
    pub own: Changes,
}

/// The scenes among the remembered wallpapers, except on the outputs in
/// `without`.
pub fn remembered(last: &Map<String, Value>, without: &[String]) -> Vec<Screen> {
    last.iter()
        .filter(|(output, _)| !without.contains(output))
        .filter_map(|(output, saved)| {
            let project = PathBuf::from(saved["applyPath"].as_str()?);
            if saved["type"] != Kind::Project.name()
                || Wallpaper::from_project(&project).ok()?.source().is_some()
            {
                return None;
            }
            let monitors = saved["monitors"].as_array().into_iter().flatten();
            let scaling = monitors
                .filter(|monitor| monitor["id"] == **output)
                .find_map(|monitor| monitor["scalingMethod"].as_str());
            Some(Screen {
                output: output.clone(),
                project,
                scaling: scaling.filter(|name| *name != "default").and_then(Scaling::parse),
                options: serde_json::from_value(saved["wallpaperEngineOptions"].clone())
                    .unwrap_or_default(),
                own: serde_json::from_value(saved["wallpaperEngineProperties"].clone())
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// `WALLTONE_ENGINE_BIN`, or whatever is in `PATH`.
fn binary() -> PathBuf {
    std::env::var_os("WALLTONE_ENGINE_BIN")
        .map_or_else(|| "linux-wallpaperengine".into(), PathBuf::from)
}

fn arguments(screens: &[&Screen], assets: &Path) -> Vec<String> {
    let mut arguments = Vec::new();
    for screen in screens {
        let scaling = screen.scaling.map_or("default", Scaling::name);
        let project = screen.project.to_string_lossy().into_owned();
        for (name, value) in [
            ("--screen-root", screen.output.as_str()),
            ("--bg", &project),
            ("--scaling", scaling),
            ("--clamp", screen.options.clamping.name()),
        ] {
            arguments.extend([name.to_string(), value.to_string()]);
        }
    }
    arguments.extend(["--assets-dir".into(), assets.to_string_lossy().into_owned()]);
    let Some(Screen { options, own, .. }) = screens.first() else { return arguments };
    if options.silent {
        arguments.push("--silent".into());
    } else {
        arguments.extend(["--volume".into(), options.volume.to_string()]);
    }
    arguments.extend(["--fps".into(), options.fps.to_string()]);
    for (enabled, name) in [
        (options.no_automute, "--noautomute"),
        (options.no_audio_processing, "--no-audio-processing"),
        (options.disable_mouse, "--disable-mouse"),
        (options.disable_parallax, "--disable-parallax"),
        (options.no_fullscreen_pause, "--no-fullscreen-pause"),
    ] {
        if enabled {
            arguments.push(name.into());
        }
    }
    // Names come from the wallpaper, and must not turn into something else.
    let usable = |name: &str| !name.starts_with('-') && !name.contains(['=', '\0']);
    for (name, value) in own.iter().filter(|(name, value)| usable(name) && !value.contains('\0')) {
        arguments.extend(["--set-property".into(), format!("{name}={value}")]);
    }
    arguments
}

/// Whether one process can show both. It has the same options for all outputs,
/// and other scenes can have some with the same name.
fn go_together(a: &Screen, b: &Screen) -> bool {
    let own = a.own == b.own && (a.own.is_empty() || a.project == b.project);
    a.options == b.options && own
}

/// What was picked in the settings, or else what Steam has.
fn assets(settings: &Settings) -> Result<PathBuf, String> {
    let picked = &settings.wallpaper_sources.wallpaper_engine_assets_folder;
    let picked = Some(crate::library::expand_home(picked.trim())).filter(|path| path.is_dir());
    let found = || Steam::find(&settings.desktop.steam_folder).assets();
    picked.or_else(found).ok_or_else(|| {
        "Scenes need Wallpaper Engine, which was not found. Install it in Steam, or pick its \
         folder in the settings."
            .into()
    })
}

fn missing(error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        return "This kind of wallpaper needs linux-wallpaperengine, which is not installed or not \
                in the PATH of Walltone."
            .into();
    }
    format!("Could not start linux-wallpaperengine: {error}")
}

/// Shows exactly these scenes, replacing the ones from before.
pub fn show(screens: &[Screen], settings: &Settings) -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return if screens.is_empty() {
            Ok(())
        } else {
            Err("Scenes and web pages from Wallpaper Engine can only be shown on Linux.".into())
        };
    }
    if screens.is_empty() {
        stop();
        return Ok(());
    }
    let assets = assets(settings)?;
    let prepared = |screen: &Screen| Screen {
        own: for_engine(&screen.project, &screen.own),
        ..screen.clone()
    };
    let screens: Vec<_> = screens.iter().map(prepared).collect();
    let mut groups: Vec<Vec<&Screen>> = Vec::new();
    for screen in &screens {
        match groups.iter_mut().find(|group| go_together(group[0], screen)) {
            Some(group) => group.push(screen),
            None => groups.push(vec![screen]),
        }
    }
    stop();
    for group in groups {
        let mut command = Command::new(binary());
        command.args(arguments(&group, &assets)).stdin(Stdio::null());
        // It writes a lot, which nobody would read.
        command.stdout(Stdio::null()).stderr(Stdio::null());
        // Outlive this program.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn().map_err(|e| missing(&e))?;
        // Bad scenes and arguments make it quit right away.
        if let Some(status) = wait(&mut child, Duration::from_millis(1500)) {
            return Err(format!("linux-wallpaperengine stopped immediately ({status})."));
        }
        // Collects the process once it ends.
        std::thread::spawn(move || child.wait());
    }
    Ok(())
}

fn wait(child: &mut Child, time: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + time;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => return None,
        }
    }
}

/// Takes a picture of a wallpaper and saves it as a PNG, without showing it.
///
/// The copy that is on the screen can not do that: it would have all outputs
/// next to each other, and no web page loads in time.
#[cfg(target_os = "linux")]
pub fn picture(
    screen: &Screen,
    size: (u32, u32),
    web: bool,
    settings: &Settings,
    file: &Path,
) -> Result<(), String> {
    const FAILED: &str = "linux-wallpaperengine could not take a picture of the wallpaper.";
    let assets = assets(settings)?;
    let _ = std::fs::remove_file(file);
    let mut screen = screen.clone();
    screen.own = for_engine(&screen.project, &screen.own);
    screen.options.silent = true;
    screen.options.no_audio_processing = true;
    screen.options.no_fullscreen_pause = true;
    // It is always the fifth frame, so this decides how much time there is for
    // things to load and to fade in.
    screen.options.fps = if web { 2 } else { 5 };
    let mut command = Command::new(binary());
    // On X11 it draws straight to the background, whatever is above that.
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty());
    let stage = wayland.then(|| crate::stage::Stage::new(size.0, size.1)).transpose()?;
    if let Some(stage) = &stage {
        command.env("WAYLAND_DISPLAY", stage.socket()).env("XDG_SESSION_TYPE", "wayland");
        screen.output = crate::stage::OUTPUT.into();
    }
    let mut child = command
        .args(arguments(&[&screen], &assets))
        .arg("--screenshot")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| missing(&e))?;
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut last_size = 0;
    loop {
        let ended = wait(&mut child, Duration::from_millis(250)).is_some();
        let size = std::fs::metadata(file).map_or(0, |metadata| metadata.len());
        if ended || (size > 0 && size == last_size) || Instant::now() > deadline {
            break;
        }
        last_size = size;
    }
    let _ = child.kill();
    let _ = child.wait();
    let picture = image::open(file).map_err(|_| FAILED)?.into_rgb8();
    // Nothing but one colour means that it was too early.
    let first = picture.pixels().next().ok_or(FAILED)?;
    if picture.pixels().all(|pixel| pixel == first) {
        return Err(FAILED.into());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn picture(_: &Screen, _: (u32, u32), _: bool, _: &Settings, _: &Path) -> Result<(), String> {
    Err("Scenes and web pages from Wallpaper Engine can only be drawn on Linux.".into())
}

/// Whether scenes are being shown.
pub fn is_running() -> bool {
    !running().is_empty()
}

/// Ends all scenes, including those that another program has started.
pub fn stop() {
    #[cfg(target_os = "linux")]
    {
        use rustix::process::{kill_process, Signal};
        for signal in [Signal::TERM, Signal::KILL] {
            for pid in running() {
                let _ = kill_process(pid, signal);
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while is_running() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn running() -> Vec<rustix::process::Pid> {
    let binary = binary();
    let Some(name) = binary.file_name().map(|name| name.as_encoded_bytes().to_vec()) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|pid: &i32| {
            // The program itself, not something that merely mentions it. Those
            // that have ended have no arguments any more.
            let Ok(line) = std::fs::read(format!("/proc/{pid}/cmdline")) else { return false };
            let program = line.split(|byte| *byte == 0).next().unwrap_or_default();
            let program = program.rsplit(|byte| *byte == b'/').next().unwrap_or_default();
            let wrapped = [b".", name.as_slice(), b"-wrapped"].concat();
            program == name || program == wrapped
        })
        .filter_map(rustix::process::Pid::from_raw)
        .collect()
}

#[cfg(not(target_os = "linux"))]
fn running() -> Vec<()> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn remembers_what_the_electron_app_saved() {
        let root = std::env::temp_dir().join(format!("walltone-engine-{}", std::process::id()));
        for (id, kind) in [("1", "scene"), ("2", "video")] {
            std::fs::create_dir_all(root.join(id)).unwrap();
            let project = format!(r#"{{"type":"{kind}","file":"a","preview":"b"}}"#);
            std::fs::write(root.join(id).join("project.json"), project).unwrap();
        }
        let saved = |id: &str, output: &str, scaling: &str| {
            json!({
                "type": "wallpaper-engine", "id": id, "applyPath": root.join(id),
                "monitors": [{ "id": "other", "scalingMethod": "fit" },
                             { "id": output, "scalingMethod": scaling }],
                "wallpaperEngineOptions": { "volume": 30, "clamping": "repeat" },
                "wallpaperEngineProperties": if output == "DP-6" {
                    json!({ "rain": "false", "text": "a = b", "--assets-dir": "/", "a=b": "c" })
                } else {
                    json!(null)
                }
            })
        };
        let last = json!({
            "DP-1": saved("1", "DP-1", "stretch"),
            "DP-2": saved("1", "DP-2", "default"),
            "DP-3": saved("2", "DP-3", "fit"),
            "DP-4": { "type": "image", "applyPath": "/a.png" },
            "DP-5": saved("missing", "DP-5", "fit"),
            "DP-6": saved("1", "DP-6", "fit"),
        });
        let last = last.as_object().unwrap();
        let mut screens = remembered(last, &[]);
        assert_eq!(screens.len(), 3);
        let special = screens.pop().unwrap();
        assert!(go_together(&screens[0], &screens[1]) && !go_together(&screens[0], &special));
        let line = arguments(&[&special], Path::new("/assets"));
        assert_eq!(line[line.len() - 5], "24");
        let own = ["--set-property", "rain=false", "--set-property", "text=a = b"];
        assert_eq!(line[line.len() - 4..], own);
        assert_eq!(screens[0].scaling, Some(Scaling::Stretch));
        assert_eq!(screens[1].scaling, None);
        assert_eq!(screens[0].options.volume, 30);
        assert_eq!(screens[0].options.fps, 24);
        assert_eq!(remembered(last, &["DP-1".into()]).len(), 2);

        let line = arguments(&screens.iter().collect::<Vec<_>>(), Path::new("/assets")).join(" ");
        let project = root.join("1");
        let project = project.display();
        assert_eq!(
            line,
            format!(
                "--screen-root DP-1 --bg {project} --scaling stretch --clamp repeat \
                 --screen-root DP-2 --bg {project} --scaling default --clamp repeat \
                 --assets-dir /assets --volume 30 --fps 24"
            )
        );
        let mut muted = screens.into_iter().next().unwrap();
        muted.options.silent = true;
        let line = arguments(&[&muted], Path::new("/assets"));
        assert!(line.contains(&"--silent".into()) && !line.contains(&"--volume".into()));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `WALLTONE_TEST_PROJECT` and `WALLTONE_TEST_ASSETS` are folders, and
    /// `WALLTONE_TEST_PICTURE` is where to put it.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs linux-wallpaperengine and a wallpaper"]
    fn takes_a_picture_without_showing_it() {
        let variable = |name: &str| std::env::var(format!("WALLTONE_TEST_{name}")).unwrap();
        let project = PathBuf::from(variable("PROJECT"));
        let web = Wallpaper::from_project(&project).unwrap().project.unwrap().kind == "web";
        let screen = Screen {
            output: String::new(),
            project,
            scaling: Some(Scaling::Fill),
            options: Options::default(),
            own: Changes::new(),
        };
        let file = PathBuf::from(variable("PICTURE"));
        let mut settings = Settings::default();
        settings.wallpaper_sources.wallpaper_engine_assets_folder = variable("ASSETS");
        picture(&screen, (1600, 900), web, &settings, &file).unwrap();
        assert_eq!(image::image_dimensions(&file).unwrap(), (1600, 900));
    }
}

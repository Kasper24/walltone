//! The settings file, shared with the Electron app.
//!
//! Only what was changed here is written back, onto whatever the file holds at
//! that moment. Anything this program does not know about stays as it was.

use crate::apply::Look;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use walltone_protocol::Transition;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub app: App,
    pub theme_generation: ThemeGeneration,
    pub theme_output: ThemeOutput,
    pub wallpaper_sources: Sources,
    pub internal: Internal,
    /// Preferences only this program has.
    pub desktop: Desktop,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct App {
    pub ui_theme: UiTheme,
    pub restore_wallpaper_on_start: bool,
    pub kill_wallpaper_on_exit: bool,
}

impl Default for App {
    fn default() -> Self {
        Self {
            ui_theme: UiTheme::Dark,
            restore_wallpaper_on_start: true,
            kill_wallpaper_on_exit: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiTheme {
    Light,
    #[default]
    Dark,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ThemeGeneration {
    pub quantize_library: Quantizer,
    pub base16: Base16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quantizer {
    #[default]
    Material,
    Quantize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Base16 {
    pub accent_min_saturation: f64,
    pub accent_max_saturation: f64,
    pub accent_min_luminance: f64,
    pub accent_max_luminance: f64,
    pub accent_saturation: f64,
    pub accent_darken: f64,
    pub accent_lighten: f64,
    pub background_saturation: f64,
    pub background_darken: f64,
    pub background_lighten: f64,
}

impl Default for Base16 {
    fn default() -> Self {
        Self {
            accent_min_saturation: 0.0,
            accent_max_saturation: 1.0,
            accent_min_luminance: 0.08,
            accent_max_luminance: 0.8,
            accent_saturation: 0.3,
            accent_darken: 0.0,
            accent_lighten: 0.0,
            background_saturation: 0.0,
            background_darken: 0.0,
            background_lighten: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ThemeOutput {
    pub templates: Vec<Template>,
    pub wallpaper_copy_destinations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Template {
    pub src: String,
    pub dest: String,
    pub post_hook: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Sources {
    pub image_folders: Vec<String>,
    pub video_folders: Vec<String>,
    pub wallpaper_engine_assets_folder: String,
    pub wallpaper_engine_folders: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Internal {
    /// What was last applied to each output. Kept loose, because the Electron
    /// app writes it too.
    pub last_wallpaper: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Desktop {
    pub transition: Transition,
    pub thumbnail_size: ThumbnailSize,
    pub arrangement: Arrangement,
    /// How single wallpapers were set up, by [`crate::library::Wallpaper::key`].
    pub looks: BTreeMap<String, Look>,
    /// Keys of wallpapers, with the latest at the end.
    pub favorites: Vec<String>,
    pub playlists: Vec<Playlist>,
    /// For the playlists that are always there.
    pub timing: Timing,
    /// The name of the playlist that was started last.
    pub playing: String,
    /// Where new files go.
    pub save_to: SaveTo,
    /// Where Steam is, if it could not be found.
    pub steam_folder: String,
}

/// Folders for downloads. Empty means a folder of our own among the user's pictures
/// and videos.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SaveTo {
    pub images: String,
    pub videos: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Playlist {
    pub name: String,
    /// Keys of wallpapers.
    pub items: Vec<String>,
    /// Everything in these belongs to it as well.
    pub folders: Vec<String>,
    pub timing: Timing,
}

/// When a playlist goes on, and with what.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Timing {
    pub minutes: f64,
    pub shuffle: bool,
}

impl Default for Timing {
    fn default() -> Self {
        Self { minutes: 30.0, shuffle: true }
    }
}

/// How a page full of wallpapers looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Arrangement {
    /// Some are larger than others.
    #[default]
    Mosaic,
    Grid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThumbnailSize {
    Small,
    #[default]
    Medium,
    Large,
}

/// Same place as the `env-paths` package that the Electron app uses.
pub fn default_path() -> PathBuf {
    let base = if cfg!(target_os = "macos") { dirs::preference_dir() } else { dirs::config_dir() };
    let folder = base.unwrap_or_default().join("walltone");
    if cfg!(windows) { folder.join("Config") } else { folder }.join("config.json")
}

pub struct Store {
    path: PathBuf,
    saved: Settings,
}

impl Store {
    /// Falls back to the defaults, and says why if there was a problem.
    pub fn open(path: PathBuf) -> (Self, Settings, Option<String>) {
        let (settings, problem) = match read(&path).and_then(|raw| typed(raw, &path)) {
            Ok(settings) => (settings, None),
            Err(error) => (Settings::default(), Some(error)),
        };
        (Self { path, saved: settings.clone() }, settings, problem)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Picks up changes made by another program.
    pub fn reload(&mut self) -> Result<Settings, String> {
        self.saved = typed(read(&self.path)?, &self.path)?;
        Ok(self.saved.clone())
    }

    pub fn is_saved(&self, settings: &Settings) -> bool {
        self.saved == *settings
    }

    pub fn save(&mut self, settings: &Settings) -> Result<(), String> {
        if *settings == self.saved {
            return Ok(());
        }
        let to_json = |settings| serde_json::to_value(settings).map_err(|e| e.to_string());
        // Unreadable contents must not be replaced by a few keys.
        let mut raw = read(&self.path)?;
        carry_over(&mut raw, &to_json(&self.saved)?, &to_json(settings)?);
        write(&self.path, &raw)
            .map_err(|e| format!("Could not save settings to {}: {e}", self.path.display()))?;
        self.saved = settings.clone();
        Ok(())
    }
}

fn read(path: &Path) -> Result<Value, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => return Ok(Value::Object(Map::new())),
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Value::Object(Map::new())),
        Err(error) => return Err(format!("Could not read {}: {error}", path.display())),
    };
    serde_json::from_str(&text).map_err(|e| format!("{} is not valid: {e}", path.display()))
}

fn typed(raw: Value, path: &Path) -> Result<Settings, String> {
    serde_json::from_value(raw).map_err(|e| format!("{} is not valid: {e}", path.display()))
}

/// Applies the difference between `old` and `new` to `target`.
pub fn carry_over(target: &mut Value, old: &Value, new: &Value) {
    if old == new {
        return;
    }
    let (Value::Object(old), Value::Object(new)) = (old, new) else {
        *target = new.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let Value::Object(target) = target else { return };
    for (key, value) in new {
        let before = old.get(key).unwrap_or(&Value::Null);
        if before != value {
            carry_over(target.entry(key).or_insert(Value::Null), before, value);
        }
    }
    for key in old.keys().filter(|key| !new.contains_key(*key)) {
        target.remove(key);
    }
}

fn write(path: &Path, value: &Value) -> std::io::Result<()> {
    // Through links rather than over them: dotfile managers use them.
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    let temporary = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let result = std::fs::write(&temporary, text)
        .and_then(|()| match std::fs::metadata(&path) {
            Ok(old) if old.permissions().readonly() => Err(ErrorKind::PermissionDenied.into()),
            Ok(old) => std::fs::set_permissions(&temporary, old.permissions()),
            Err(_) => Ok(()),
        })
        .and_then(|()| std::fs::rename(&temporary, &path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("walltone-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder.join("config.json")
    }

    #[test]
    fn only_changes_are_written() {
        let path = file("changes");
        let original = json!({
            "app": { "uiTheme": "light", "fromTheFuture": 1 },
            "other": [1, 2],
            "internal": { "lastWallpaper": { "DP-1": { "id": "1" }, "DP-2": { "id": "2" } } }
        });
        std::fs::write(&path, original.to_string()).unwrap();
        let (mut store, mut settings, problem) = Store::open(path.clone());
        assert_eq!(problem, None);
        assert_eq!(settings.app.ui_theme, UiTheme::Light);
        assert!(settings.app.restore_wallpaper_on_start);

        // Somebody else changes something in the meantime.
        let mut current = original.clone();
        current["other"] = json!([3]);
        std::fs::write(&path, current.to_string()).unwrap();

        settings.app.kill_wallpaper_on_exit = false;
        settings.internal.last_wallpaper.remove("DP-2");
        settings.internal.last_wallpaper.insert("DP-1".into(), json!({ "id": "3" }));
        store.save(&settings).unwrap();
        assert_eq!(
            read(&path).unwrap(),
            json!({
                "app": { "uiTheme": "light", "fromTheFuture": 1, "killWallpaperOnExit": false },
                "other": [3],
                "internal": { "lastWallpaper": { "DP-1": { "id": "3" } } }
            })
        );
        assert_eq!(store.reload().unwrap(), settings);
    }

    #[test]
    fn a_missing_file_is_created() {
        let path = file("missing").with_file_name("deeper").join("config.json");
        let (mut store, mut settings, problem) = Store::open(path.clone());
        assert_eq!(problem, None);
        settings.wallpaper_sources.image_folders.push("/pictures".into());
        store.save(&settings).unwrap();
        assert_eq!(
            read(&path).unwrap(),
            json!({ "wallpaperSources": { "imageFolders": ["/pictures"] } })
        );
    }

    #[test]
    fn broken_files_are_not_overwritten() {
        let path = file("broken");
        std::fs::write(&path, "{ oops").unwrap();
        let (mut store, mut settings, problem) = Store::open(path.clone());
        assert!(problem.unwrap().contains("not valid"));
        settings.app.ui_theme = UiTheme::Light;
        assert!(store.save(&settings).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ oops");
    }

    #[cfg(unix)]
    #[test]
    fn links_and_read_only_files_are_respected() {
        let path = file("links");
        let real = path.with_file_name("real.json");
        std::fs::write(&real, "{}").unwrap();
        std::os::unix::fs::symlink(&real, &path).unwrap();
        let (mut store, mut settings, _) = Store::open(path.clone());
        settings.app.ui_theme = UiTheme::Light;
        store.save(&settings).unwrap();
        assert!(path.is_symlink());
        assert_eq!(read(&real).unwrap(), json!({ "app": { "uiTheme": "light" } }));

        let mut permissions = std::fs::metadata(&real).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&real, permissions).unwrap();
        settings.app.ui_theme = UiTheme::Dark;
        assert!(store.save(&settings).unwrap_err().contains("Could not save"));
        assert_eq!(read(&real).unwrap(), json!({ "app": { "uiTheme": "light" } }));
        assert_eq!(std::fs::read_dir(real.parent().unwrap()).unwrap().count(), 2);
    }
}

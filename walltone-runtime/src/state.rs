//! What is remembered between runs.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use walltone_protocol::{Config, Playlist, Scene};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub config: Config,
    /// Used for outputs without an entry of their own.
    pub everywhere: Option<Scene>,
    pub outputs: BTreeMap<String, Scene>,
    pub playlist: Option<Playlist>,
    pub playlist_current: Option<String>,
}

impl Saved {
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else { return Self::default() };
        serde_json::from_str(&text).unwrap_or_else(|error| {
            crate::log!("ignoring {}: {error}", path.display());
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) {
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            // Replace it in one step, so a crash cannot leave half a file.
            let temporary = path.with_extension("json.new");
            std::fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
            std::fs::rename(&temporary, path)
        };
        if let Err(error) = write() {
            crate::log!("could not remember the wallpaper: {error}");
        }
    }

    /// The scene to show on an output.
    pub fn scene_for(&self, output: &str) -> Option<&Scene> {
        self.outputs.get(output).or(self.everywhere.as_ref())
    }

    /// Records a scene, given the outputs it was requested for.
    pub fn remember(&mut self, scene: &Scene) {
        if scene.outputs.is_empty() {
            self.outputs.clear();
            self.everywhere = Some(scene.clone());
        } else {
            for target in &scene.outputs {
                self.outputs.insert(target.id.clone(), scene.clone());
            }
        }
    }

    pub fn forget(&mut self, outputs: &[String]) {
        if outputs.is_empty() {
            self.outputs.clear();
            self.everywhere = None;
        } else {
            self.outputs.retain(|id, _| !outputs.contains(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use walltone_protocol::{Source, Target};

    fn scene(path: &str, outputs: &[&str]) -> Scene {
        let mut scene = Scene::new(Source::Auto { path: path.into() });
        scene.outputs =
            outputs.iter().map(|id| Target { id: (*id).into(), scaling: None }).collect();
        scene
    }

    #[test]
    fn specific_outputs_win_until_everything_is_replaced() {
        let mut saved = Saved::default();
        saved.remember(&scene("/all", &[]));
        saved.remember(&scene("/one", &["DP-1"]));
        assert_eq!(saved.scene_for("DP-1").unwrap().source.label(), "/one");
        assert_eq!(saved.scene_for("DP-2").unwrap().source.label(), "/all");
        saved.remember(&scene("/new", &[]));
        assert_eq!(saved.scene_for("DP-1").unwrap().source.label(), "/new");
        saved.forget(&[]);
        assert!(saved.scene_for("DP-1").is_none());
    }

    #[test]
    fn survives_a_round_trip_and_a_corrupt_file() {
        let dir = std::env::temp_dir().join(format!("walltone-state-{}", std::process::id()));
        let path = dir.join("daemon.json");
        let mut saved = Saved::default();
        saved.remember(&scene("/one", &["DP-1"]));
        saved.save(&path);
        assert_eq!(Saved::load(&path), saved);
        std::fs::write(&path, "{ nope").unwrap();
        assert_eq!(Saved::load(&path), Saved::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

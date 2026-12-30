use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct SceneDefinition {
    pub source: SceneSource,
    pub outputs: Vec<SceneOutput>,
    pub transition: Option<SceneTransition>,
    pub effects: Option<Vec<SceneEffect>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SceneSource {
    Image {
        image_path: String,
    },
    Video {
        video_path: String,
        options: Option<VideoSceneOptions>,
    },
    #[serde(rename = "wallpaper-engine")]
    WallpaperEngine {
        wallpaper_path: String,
        assets_path: String,
        options: Option<WallpaperEngineSceneOptions>,
    },
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
pub struct SceneOutput {
    pub id: String,
    pub name: Option<String>,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    #[allow(dead_code)]
    pub scale: Option<f32>,
    pub scaling_mode: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SceneTransition {
    pub kind: String,
    pub duration_ms: Option<u64>,
    pub easing: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SceneEffect {
    pub kind: String,
    pub intensity: Option<f32>,
    pub color: Option<String>,
    #[allow(dead_code)]
    pub radius: Option<f32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VideoSceneOptions {
    pub mute: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperEngineSceneOptions {
    pub silent: Option<bool>,
    pub volume: Option<f32>,
    pub no_automute: Option<bool>,
    pub no_audio_processing: Option<bool>,
    pub fps: Option<u32>,
    pub clamping: Option<String>,
    pub disable_mouse: Option<bool>,
    pub disable_parallax: Option<bool>,
    pub no_fullscreen_pause: Option<bool>,
}

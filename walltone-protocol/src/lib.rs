//! Messages exchanged with the Walltone wallpaper daemon.
//!
//! The wire format is one JSON object per line over a local socket (a Unix
//! domain socket, or a named pipe on Windows), so any language can talk to it.

mod client;
pub mod paths;

pub use client::{daemon_binary, Client, ClientError};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Bumped whenever a change would confuse an older client.
pub const PROTOCOL_VERSION: u32 = 4;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestEnvelope {
    #[serde(default)]
    pub id: String,
    #[serde(flatten)]
    pub request: Request,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ResponseEnvelope {
    pub id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub result: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Request {
    Ping,
    /// List the connected displays. Returns `Vec<Output>`.
    Outputs,
    /// Returns [`Status`].
    Status,
    /// Show a wallpaper. Replies once it has loaded, or with why it could not.
    Set(Scene),
    /// Remove wallpapers from these outputs, or from all of them if empty.
    Clear {
        #[serde(default)]
        outputs: Vec<String>,
    },
    /// Pause or resume animation. Toggles when `paused` is omitted.
    Pause {
        #[serde(default)]
        paused: Option<bool>,
    },
    Configure(ConfigPatch),
    /// Rotate through a set of wallpapers.
    Playlist(Playlist),
    /// Change the running playlist. What is on screen stays until its time is up.
    UpdatePlaylist(Playlist),
    Next,
    Previous,
    StopPlaylist,
    /// Render a wallpaper to a PNG without showing it.
    Preview(Preview),
    Shutdown,
}

/// What to draw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Source {
    /// Work out the kind from the file extension, or from what is in the folder of a
    /// Wallpaper Engine project.
    Auto {
        path: String,
    },
    Image {
        path: String,
    },
    Video {
        path: String,
    },
    /// A WGSL file defining `fn wallpaper(...)`, or `builtin:<name>`.
    Shader {
        path: String,
    },
    /// The folder of a scene made with Wallpaper Engine.
    Scene {
        path: String,
        /// What was changed about it, by the name of the property.
        #[serde(default, skip_serializing_if = "Properties::is_empty")]
        properties: Properties,
    },
    /// A solid `#rrggbb` fill.
    Color {
        color: String,
    },
}

/// What people changed about a Wallpaper Engine project, as text: `true`, `0.5`, or
/// `1.0 0.5 0.0` for a colour.
pub type Properties = BTreeMap<String, String>;

impl Source {
    pub fn label(&self) -> &str {
        match self {
            Self::Auto { path }
            | Self::Image { path }
            | Self::Video { path }
            | Self::Shader { path }
            | Self::Scene { path, .. } => path,
            Self::Color { color } => color,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scaling {
    /// Cover the output, cropping whatever does not fit.
    #[default]
    #[serde(alias = "crop", alias = "cover", alias = "default")]
    Fill,
    /// Show the whole picture, letterboxed.
    #[serde(alias = "contain")]
    Fit,
    /// Ignore the aspect ratio.
    Stretch,
    /// One image pixel per screen pixel, centred.
    Center,
    /// One image pixel per screen pixel, repeated.
    Tile,
    /// Cover all targeted outputs as if they were one large screen.
    Span,
}

impl Scaling {
    pub const ALL: [Self; 6] =
        [Self::Fill, Self::Fit, Self::Stretch, Self::Center, Self::Tile, Self::Span];

    pub fn name(self) -> &'static str {
        match self {
            Self::Fill => "fill",
            Self::Fit => "fit",
            Self::Stretch => "stretch",
            Self::Center => "center",
            Self::Tile => "tile",
            Self::Span => "span",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        serde_json::from_value(value.into()).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    /// An [`Output::id`].
    pub id: String,
    /// Overrides [`Scene::scaling`] for this output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scaling: Option<Scaling>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub source: Source,
    /// Which outputs to use. Empty means all, including ones plugged in later.
    #[serde(default)]
    pub outputs: Vec<Target>,
    #[serde(default)]
    pub scaling: Scaling,
    #[serde(default)]
    pub transition: Transition,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// Fill colour around pictures that do not cover the output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Video sound. Omit to use the daemon-wide setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mute: Option<bool>,
    /// Playback rate for everything that moves.
    #[serde(default = "one")]
    pub speed: f32,
}

fn one() -> f32 {
    1.0
}

impl Scene {
    pub fn new(source: Source) -> Self {
        Self {
            source,
            outputs: Vec::new(),
            scaling: Scaling::default(),
            transition: Transition::default(),
            effects: Vec::new(),
            background: None,
            mute: None,
            speed: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TransitionKind {
    #[serde(alias = "none")]
    Cut,
    Fade,
    Wipe,
    Slide,
    Circle,
    CircleClose,
    Diamond,
    Wave,
    Zoom,
    Pixelate,
    Dissolve,
    Burn,
    Blinds,
    Ripple,
    Glitch,
    /// Pick a different one each time.
    Random,
}

impl TransitionKind {
    pub const ALL: [Self; 16] = [
        Self::Cut,
        Self::Fade,
        Self::Wipe,
        Self::Slide,
        Self::Circle,
        Self::CircleClose,
        Self::Diamond,
        Self::Wave,
        Self::Zoom,
        Self::Pixelate,
        Self::Dissolve,
        Self::Burn,
        Self::Blinds,
        Self::Ripple,
        Self::Glitch,
        Self::Random,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Cut => "cut",
            Self::Fade => "fade",
            Self::Wipe => "wipe",
            Self::Slide => "slide",
            Self::Circle => "circle",
            Self::CircleClose => "circle-close",
            Self::Diamond => "diamond",
            Self::Wave => "wave",
            Self::Zoom => "zoom",
            Self::Pixelate => "pixelate",
            Self::Dissolve => "dissolve",
            Self::Burn => "burn",
            Self::Blinds => "blinds",
            Self::Ripple => "ripple",
            Self::Glitch => "glitch",
            Self::Random => "random",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        serde_json::from_value(value.into()).ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Easing {
    Linear,
    EaseIn,
    EaseOut,
    #[default]
    EaseInOut,
}

impl Easing {
    pub fn parse(value: &str) -> Option<Self> {
        serde_json::from_value(value.into()).ok()
    }

    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::EaseIn => t * t * t,
            Self::EaseOut => 1.0 - (1.0 - t).powi(3),
            Self::EaseInOut if t < 0.5 => 4.0 * t * t * t,
            Self::EaseInOut => 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration_ms: u64,
    pub easing: Easing,
    /// Direction for `wipe`, `slide`, `wave` and `blinds`, in degrees.
    /// 0 moves towards the right, 90 towards the bottom.
    pub angle: f32,
    /// Centre for `circle`, `diamond`, `ripple` and `zoom`, from 0,0 (top left)
    /// to 1,1 (bottom right).
    pub origin: [f32; 2],
}

impl Default for Transition {
    fn default() -> Self {
        Self {
            kind: TransitionKind::Fade,
            duration_ms: 800,
            easing: Easing::default(),
            angle: 0.0,
            origin: [0.5, 0.5],
        }
    }
}

/// Applied in order, except `blur`, which always runs first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Effect {
    /// Radius in pixels.
    Blur {
        radius: f32,
    },
    /// 0 leaves the picture alone, 1 is black.
    Dim {
        amount: f32,
    },
    /// 1 leaves the picture alone.
    Brightness {
        amount: f32,
    },
    /// 1 leaves the picture alone.
    Contrast {
        amount: f32,
    },
    /// 1 leaves the picture alone, 0 is greyscale.
    Saturation {
        amount: f32,
    },
    Sepia {
        amount: f32,
    },
    Vignette {
        amount: f32,
    },
    Tint {
        color: String,
        amount: f32,
    },
    Grain {
        amount: f32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Playlist {
    /// Files, or folders to search recursively.
    pub items: Vec<String>,
    #[serde(default = "default_interval")]
    pub interval_secs: u64,
    #[serde(default)]
    pub shuffle: bool,
    /// What was changed about some of the Wallpaper Engine projects, by their folders.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, Properties>,
    /// Everything but the source is reused for each item.
    #[serde(flatten)]
    pub style: PlaylistStyle,
}

fn default_interval() -> u64 {
    1800
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaylistStyle {
    pub outputs: Vec<Target>,
    pub scaling: Scaling,
    pub transition: Transition,
    pub effects: Vec<Effect>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preview {
    pub source: Source,
    #[serde(default)]
    pub scaling: Scaling,
    #[serde(default)]
    pub effects: Vec<Effect>,
    /// What shows next to a picture that does not fill the screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    pub width: u32,
    pub height: u32,
    /// Where to write the PNG.
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Output {
    /// Connector name where the platform has one (`DP-1`), otherwise the
    /// platform's display identifier. Stable across restarts.
    pub id: String,
    pub description: String,
    /// Position and size in the desktop's logical coordinates.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    /// Size in physical pixels.
    pub pixel_width: u32,
    pub pixel_height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 0 to 1.
    pub volume: f32,
    pub mute: bool,
    pub pause_on_battery: bool,
    /// Upper bound for shaders and scenes, which can otherwise run at any rate.
    pub shader_fps: u32,
    /// The `assets` folder of Wallpaper Engine, which its scenes need.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_assets: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self { volume: 0.5, mute: true, pause_on_battery: true, shader_fps: 30, scene_assets: None }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigPatch {
    pub volume: Option<f32>,
    pub mute: Option<bool>,
    pub pause_on_battery: Option<bool>,
    pub shader_fps: Option<u32>,
    pub scene_assets: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub protocol: u32,
    /// `wayland`, `x11`, `windows` or `macos`.
    pub platform: String,
    pub gpu: String,
    pub paused: bool,
    pub config: Config,
    pub outputs: Vec<OutputStatus>,
    pub playlist: Option<PlaylistStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputStatus {
    #[serde(flatten)]
    pub output: Output,
    pub scene: Option<Scene>,
    pub transitioning: bool,
    /// Frames drawn since the daemon started.
    pub frames: u64,
    /// `hardware` or `software` while a video is playing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decoder: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistStatus {
    pub playlist: Playlist,
    pub current: Option<String>,
    pub count: usize,
}

pub const IMAGE_EXTENSIONS: &[&str] =
    &["jpg", "jpeg", "png", "bmp", "webp", "tiff", "tif", "avif", "jxl"];
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "webm", "avi", "mov", "m4v", "gif"];

/// `#rgb` or `#rrggbb` to 0..1 components.
pub fn parse_color(value: &str) -> Option<[f32; 3]> {
    let hex = value.trim().trim_start_matches('#');
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |s: &str| u8::from_str_radix(s, 16).ok().map(|v| f32::from(v) / 255.0);
    match hex.len() {
        3 => {
            let mut out = [0.0; 3];
            for (i, slot) in out.iter_mut().enumerate() {
                *slot = channel(&hex[i..=i].repeat(2))?;
            }
            Some(out)
        }
        6 => Some([channel(&hex[0..2])?, channel(&hex[2..4])?, channel(&hex[4..6])?]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_set_request_uses_defaults() {
        let envelope: RequestEnvelope = serde_json::from_str(
            r#"{"id":"7","method":"set","source":{"kind":"auto","path":"/a.png"}}"#,
        )
        .unwrap();
        assert_eq!(envelope.id, "7");
        let Request::Set(scene) = envelope.request else { panic!("wrong variant") };
        assert_eq!(scene, Scene::new(Source::Auto { path: "/a.png".into() }));
    }

    #[test]
    fn requests_round_trip() {
        let mut scene = Scene::new(Source::Video { path: "/v.mp4".into() });
        scene.outputs = vec![Target { id: "DP-1".into(), scaling: Some(Scaling::Fit) }];
        scene.effects = vec![
            Effect::Blur { radius: 8.0 },
            Effect::Tint { color: "#336699".into(), amount: 0.5 },
        ];
        let playlist = Playlist {
            items: vec!["/walls".into()],
            interval_secs: 60,
            shuffle: true,
            properties: [("/walls/1".into(), [("a".into(), "1".into())].into())].into(),
            style: PlaylistStyle::default(),
        };
        for request in [Request::Ping, Request::Set(scene), Request::Playlist(playlist)] {
            let text = serde_json::to_string(&RequestEnvelope { id: "1".into(), request }).unwrap();
            let back: RequestEnvelope = serde_json::from_str(&text).unwrap();
            assert_eq!(serde_json::to_string(&back).unwrap(), text);
        }
    }

    #[test]
    fn scaling_accepts_names_the_old_app_saved() {
        assert_eq!(Scaling::parse("crop"), Some(Scaling::Fill));
        assert_eq!(Scaling::parse("default"), Some(Scaling::Fill));
        assert_eq!(Scaling::parse("fit"), Some(Scaling::Fit));
        assert_eq!(Scaling::parse("nonsense"), None);
    }

    #[test]
    fn names_match_the_wire_format() {
        for kind in TransitionKind::ALL {
            assert_eq!(TransitionKind::parse(kind.name()), Some(kind));
        }
        for scaling in Scaling::ALL {
            assert_eq!(Scaling::parse(scaling.name()), Some(scaling));
        }
    }

    #[test]
    fn easing_starts_and_ends_exactly() {
        for easing in [Easing::Linear, Easing::EaseIn, Easing::EaseOut, Easing::EaseInOut] {
            assert_eq!(easing.apply(0.0), 0.0);
            assert_eq!(easing.apply(1.0), 1.0);
            assert!(easing.apply(0.4) <= easing.apply(0.6));
        }
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#ff0000"), Some([1.0, 0.0, 0.0]));
        assert_eq!(parse_color("0f0"), Some([0.0, 1.0, 0.0]));
        assert_eq!(parse_color("#ff00"), None);
        assert_eq!(parse_color("#ééé"), None);
    }
}

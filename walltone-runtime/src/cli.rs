//! The command line.

use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::{Args, Parser, Subcommand};
use std::io::Write;
use walltone_protocol::{
    parse_color, Client, ClientError, Config, ConfigPatch, Easing, Effect, Output, Playlist,
    PlaylistStyle, Preview, Request, Scaling, Scene, Source, Status, Target, Transition,
    TransitionKind,
};

/// Image, video, shader and Wallpaper Engine wallpapers for Wayland, X11, Windows and macOS.
///
/// Commands talk to a background daemon, which is started when needed and
/// brings back the last wallpaper by itself. Run `walltone-runtime daemon` when
/// you log in to have it there from the start.
#[derive(Parser)]
#[command(name = "walltone-runtime", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon in the foreground
    Daemon,
    /// Show a wallpaper
    Set {
        /// An image, video or .wgsl file, the folder of a Wallpaper Engine scene, `builtin:NAME`,
        /// or a `#rrggbb` colour
        source: String,
        #[command(flatten)]
        style: Style,
        /// Fill colour around pictures that do not cover the output
        #[arg(long, value_name = "COLOR", value_parser = color)]
        background: Option<String>,
        /// Play this video without sound, whatever the global setting
        #[arg(long, conflicts_with = "sound")]
        mute: bool,
        /// Play this video with sound, whatever the global setting
        #[arg(long)]
        sound: bool,
        /// Playback rate for everything that moves
        #[arg(long, default_value_t = 1.0, value_name = "RATE")]
        speed: f32,
    },
    /// Rotate through files and folders
    Playlist {
        #[arg(required = true)]
        items: Vec<String>,
        /// Time between wallpapers, such as 30s, 15m or 2h
        #[arg(long, default_value = "30m", value_name = "TIME", value_parser = interval)]
        every: u64,
        #[arg(long)]
        shuffle: bool,
        #[command(flatten)]
        style: Style,
    },
    /// Skip to the next wallpaper in the playlist
    Next,
    /// Go back to the previous wallpaper in the playlist
    Prev,
    /// Stop rotating and keep the current wallpaper
    StopPlaylist,
    /// Remove the wallpaper
    Clear {
        /// Only from these outputs
        outputs: Vec<String>,
    },
    /// Freeze everything that moves
    Pause,
    /// Continue after a pause
    Resume,
    /// Pause or resume
    Toggle,
    /// Show or change the global settings
    Config {
        /// 0 to 100
        #[arg(long, value_parser = clap::value_parser!(u8).range(0..=100))]
        volume: Option<u8>,
        #[arg(long, value_name = "BOOL")]
        mute: Option<bool>,
        #[arg(long, value_name = "BOOL")]
        pause_on_battery: Option<bool>,
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=240))]
        shader_fps: Option<u32>,
        /// The `assets` folder of Wallpaper Engine, which its scenes need
        #[arg(long, value_name = "FOLDER")]
        scene_assets: Option<String>,
    },
    /// List the connected displays
    Outputs {
        #[arg(long)]
        json: bool,
    },
    /// Show what the daemon is doing
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Render a wallpaper to a PNG without showing it
    Preview {
        source: String,
        /// The PNG to write
        file: String,
        #[arg(long, default_value = "1920x1080", value_parser = size)]
        size: (u32, u32),
        #[command(flatten)]
        look: Look,
    },
    /// Write a small JPEG of an image or a video, without needing the daemon
    #[command(hide = true)]
    Thumbnail {
        source: String,
        file: std::path::PathBuf,
        #[arg(long, default_value_t = 640)]
        width: u32,
    },
    /// List the built-in shader wallpapers
    Shaders,
    /// Stop the daemon, which also removes the wallpaper until it is back
    Stop,
}

#[derive(Args)]
struct Style {
    /// Output to use, optionally with its own scaling: DP-1 or DP-1=fit.
    /// Can be repeated. The default is all of them
    #[arg(short, long = "output", value_name = "NAME[=SCALING]", value_parser = target)]
    outputs: Vec<Target>,
    #[command(flatten)]
    look: Look,
    #[arg(short, long, default_value = "fade", value_parser = names(TransitionKind::ALL.map(TransitionKind::name), TransitionKind::parse))]
    transition: TransitionKind,
    /// Length of the transition in milliseconds
    #[arg(short, long, default_value_t = 800, value_name = "MS")]
    duration: u64,
    #[arg(long, default_value = "ease-in-out", value_parser = names(["linear", "ease-in", "ease-out", "ease-in-out"], Easing::parse))]
    easing: Easing,
    /// Direction for wipe, slide, wave and blinds. 0 is right, 90 is down
    #[arg(long, default_value_t = 0.0, value_name = "DEGREES", allow_negative_numbers = true)]
    angle: f32,
    /// Centre for circle, diamond, ripple and zoom, from 0,0 to 1,1
    #[arg(long, default_value = "0.5,0.5", value_name = "X,Y", value_parser = origin)]
    origin: [f32; 2],
}

#[derive(Args)]
struct Look {
    #[arg(short, long, default_value = "fill", value_parser = names(Scaling::ALL.map(Scaling::name), Scaling::parse))]
    scaling: Scaling,
    /// Blur radius in pixels
    #[arg(long, value_name = "PIXELS")]
    blur: Option<f32>,
    /// 0 to 1
    #[arg(long, value_name = "AMOUNT")]
    dim: Option<f32>,
    /// 1 is unchanged
    #[arg(long, value_name = "AMOUNT")]
    brightness: Option<f32>,
    /// 1 is unchanged
    #[arg(long, value_name = "AMOUNT")]
    contrast: Option<f32>,
    /// 1 is unchanged, 0 is greyscale
    #[arg(long, value_name = "AMOUNT")]
    saturation: Option<f32>,
    /// 0 to 1
    #[arg(long, value_name = "AMOUNT")]
    sepia: Option<f32>,
    /// 0 to 1
    #[arg(long, value_name = "AMOUNT")]
    vignette: Option<f32>,
    /// 0 to 1
    #[arg(long, value_name = "AMOUNT")]
    grain: Option<f32>,
    /// A colour and how much of it, such as '#3366aa:0.3'
    #[arg(long, value_name = "COLOR[:AMOUNT]", value_parser = tint)]
    tint: Option<Effect>,
}

impl Look {
    fn effects(&self) -> Vec<Effect> {
        [
            self.blur.map(|radius| Effect::Blur { radius }),
            self.brightness.map(|amount| Effect::Brightness { amount }),
            self.contrast.map(|amount| Effect::Contrast { amount }),
            self.saturation.map(|amount| Effect::Saturation { amount }),
            self.sepia.map(|amount| Effect::Sepia { amount }),
            self.tint.clone(),
            self.dim.map(|amount| Effect::Dim { amount }),
            self.vignette.map(|amount| Effect::Vignette { amount }),
            self.grain.map(|amount| Effect::Grain { amount }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

impl Style {
    fn into_playlist_style(self) -> PlaylistStyle {
        PlaylistStyle {
            effects: self.look.effects(),
            outputs: self.outputs,
            scaling: self.look.scaling,
            transition: Transition {
                kind: self.transition,
                duration_ms: self.duration,
                easing: self.easing,
                angle: self.angle,
                origin: self.origin,
            },
        }
    }
}

// ---- parsing ------------------------------------------------------------

fn names<const N: usize, T: Clone + Send + Sync + 'static>(
    values: [&'static str; N],
    parse: fn(&str) -> Option<T>,
) -> impl TypedValueParser<Value = T> {
    PossibleValuesParser::new(values).map(move |name| parse(&name).expect("checked by clap"))
}

fn color(value: &str) -> Result<String, String> {
    parse_color(value).map(|_| value.to_string()).ok_or_else(|| "expected #rrggbb".into())
}

fn target(value: &str) -> Result<Target, String> {
    let Some((id, scaling)) = value.rsplit_once('=') else {
        return Ok(Target { id: value.into(), scaling: None });
    };
    let scaling = Scaling::parse(scaling).ok_or_else(|| format!("no scaling called {scaling}"))?;
    Ok(Target { id: id.into(), scaling: Some(scaling) })
}

fn origin(value: &str) -> Result<[f32; 2], String> {
    let parse = || {
        let (x, y) = value.split_once(',')?;
        Some([x.trim().parse().ok()?, y.trim().parse().ok()?])
    };
    parse().ok_or_else(|| "expected two numbers, such as 0.5,0.5".into())
}

fn size(value: &str) -> Result<(u32, u32), String> {
    let parse = || {
        let (width, height) = value.split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    };
    parse().ok_or_else(|| "expected a size such as 1920x1080".into())
}

fn interval(value: &str) -> Result<u64, String> {
    let digits = value.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit = match &value[digits.len()..] {
        "" | "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => return Err("expected a time such as 30s, 15m or 2h".into()),
    };
    match digits.parse::<u64>().ok().and_then(|n| n.checked_mul(unit)) {
        Some(0) | None => Err("expected a time such as 30s, 15m or 2h".into()),
        Some(seconds) => Ok(seconds),
    }
}

fn tint(value: &str) -> Result<Effect, String> {
    let (name, amount) = value.split_once(':').unwrap_or((value, "0.5"));
    let amount = amount.parse().map_err(|_| "the amount has to be a number")?;
    Ok(Effect::Tint { color: color(name)?, amount })
}

/// The daemon has a different working directory, so paths have to be complete.
fn absolute(path: &str) -> Result<String, String> {
    let path = std::path::absolute(path).map_err(|error| format!("{path}: {error}"))?;
    path.into_os_string().into_string().map_err(|path| format!("{path:?} is not valid Unicode"))
}

fn source(value: &str) -> Result<Source, String> {
    if value.starts_with('#') && parse_color(value).is_some() {
        return Ok(Source::Color { color: value.into() });
    }
    if value.starts_with("builtin:") {
        return Ok(Source::Shader { path: value.into() });
    }
    Ok(Source::Auto { path: absolute(value)? })
}

// ---- running ------------------------------------------------------------

pub fn run() -> Result<(), String> {
    let request = match Cli::parse().command {
        Command::Daemon => return crate::daemon::run(),
        Command::Shaders => {
            for (name, _) in crate::media::BUILTIN_SHADERS {
                print(&format!("builtin:{name}"));
            }
            return Ok(());
        }
        Command::Thumbnail { source: value, file, width } => {
            return crate::media::thumbnail(&source(&value)?, &file, width);
        }
        Command::Outputs { json } => {
            let outputs: Vec<Output> = query(Request::Outputs)?;
            if json {
                print_json(&outputs);
            } else {
                outputs.iter().for_each(|output| print(&describe(output)));
            }
            return Ok(());
        }
        Command::Status { json } => {
            let status: Status = match Client::connect() {
                Ok(mut client) => client.query(Request::Status).map_err(|e| e.to_string())?,
                Err(error) => return Err(error.to_string()),
            };
            if json {
                print_json(&status);
            } else {
                print_status(&status);
            }
            return Ok(());
        }
        Command::Config { volume, mute, pause_on_battery, shader_fps, scene_assets } => {
            let config: Config = query(Request::Configure(ConfigPatch {
                volume: volume.map(|v| f32::from(v) / 100.0),
                mute,
                pause_on_battery,
                shader_fps,
                scene_assets: scene_assets.as_deref().map(absolute).transpose()?,
            }))?;
            print(&format!("volume            {:.0}", config.volume * 100.0));
            print(&format!("mute              {}", config.mute));
            print(&format!("pause-on-battery  {}", config.pause_on_battery));
            print(&format!("shader-fps        {}", config.shader_fps));
            let assets = config.scene_assets.as_deref().unwrap_or("not set");
            print(&format!("scene-assets      {assets}"));
            return Ok(());
        }
        Command::Stop => {
            return match Client::connect() {
                Ok(mut client) => {
                    client.request(Request::Shutdown).map(drop).map_err(|e| e.to_string())
                }
                Err(ClientError::NotRunning) => Ok(()),
                Err(error) => Err(error.to_string()),
            };
        }
        Command::Set { source: value, style, background, mute, sound, speed } => {
            let style = style.into_playlist_style();
            Request::Set(Scene {
                source: source(&value)?,
                outputs: style.outputs,
                scaling: style.scaling,
                transition: style.transition,
                effects: style.effects,
                background,
                mute: (mute || sound).then_some(mute),
                speed,
            })
        }
        Command::Playlist { items, every, shuffle, style } => Request::Playlist(Playlist {
            items: items.iter().map(|item| absolute(item)).collect::<Result<_, _>>()?,
            interval_secs: every,
            shuffle,
            properties: Default::default(),
            style: style.into_playlist_style(),
        }),
        Command::Preview { source: value, file, size: (width, height), look } => {
            Request::Preview(Preview {
                source: source(&value)?,
                scaling: look.scaling,
                effects: look.effects(),
                background: None,
                width,
                height,
                path: absolute(&file)?,
            })
        }
        Command::Next => Request::Next,
        Command::Prev => Request::Previous,
        Command::StopPlaylist => Request::StopPlaylist,
        Command::Clear { outputs } => Request::Clear { outputs },
        Command::Pause => Request::Pause { paused: Some(true) },
        Command::Resume => Request::Pause { paused: Some(false) },
        Command::Toggle => Request::Pause { paused: None },
    };
    let mut client = Client::connect_or_start().map_err(|e| e.to_string())?;
    client.request(request).map(drop).map_err(|e| e.to_string())
}

fn query<T: serde::de::DeserializeOwned>(request: Request) -> Result<T, String> {
    Client::connect_or_start()
        .and_then(|mut client| client.query(request))
        .map_err(|error| error.to_string())
}

/// Unlike `println!`, does not panic when piped into something like `head`.
fn print(line: &str) {
    let _ = writeln!(std::io::stdout(), "{line}");
}

fn print_json(value: &impl serde::Serialize) {
    print(&serde_json::to_string_pretty(value).expect("always valid JSON"));
}

fn describe(output: &Output) -> String {
    format!(
        "{}  {}x{} at {},{}  scale {}  {}",
        output.id,
        output.pixel_width,
        output.pixel_height,
        output.x,
        output.y,
        output.scale,
        output.description
    )
}

fn print_status(status: &Status) {
    print(&format!(
        "walltone-runtime {} on {}, drawing with {}{}",
        status.version,
        status.platform,
        status.gpu,
        if status.paused { " (paused)" } else { "" }
    ));
    for output in &status.outputs {
        print(&describe(&output.output));
        let what = output.scene.as_ref().map_or("nothing", |scene| scene.source.label());
        let decoder =
            output.decoder.as_ref().map(|name| format!(" ({name} decoding)")).unwrap_or_default();
        print(&format!("    {what}{decoder}"));
    }
    if let Some(playlist) = &status.playlist {
        print(&format!(
            "playlist of {}, every {} seconds{}",
            playlist.count,
            playlist.playlist.interval_secs,
            if playlist.playlist.shuffle { ", shuffled" } else { "" }
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn intervals() {
        assert_eq!(interval("45"), Ok(45));
        assert_eq!(interval("15m"), Ok(900));
        assert_eq!(interval("2h"), Ok(7200));
        for bad in ["0", "", "m", "-5m", "5y", "99999999999999999999h"] {
            assert!(interval(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn targets_may_carry_a_scaling() {
        assert_eq!(target("DP-1"), Ok(Target { id: "DP-1".into(), scaling: None }));
        let fit = Target { id: "DP-1".into(), scaling: Some(Scaling::Fit) };
        assert_eq!(target("DP-1=fit"), Ok(fit));
        assert!(target("DP-1=big").is_err());
    }

    #[test]
    fn sources() {
        assert_eq!(source("#abc"), Ok(Source::Color { color: "#abc".into() }));
        assert_eq!(source("builtin:silk"), Ok(Source::Shader { path: "builtin:silk".into() }));
        let Ok(Source::Auto { path }) = source("a.png") else { panic!("wrong kind") };
        assert!(std::path::Path::new(&path).is_absolute());
    }
}

#[cfg_attr(not(feature = "wayland-layer-shell"), allow(dead_code))]
mod compositor;
mod ipc;
mod presenter;
mod renderer;
mod scene;
mod wayland;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use ipc::{RequestMessage, RequestPayload, ResponseMessage};
use renderer::SceneRenderer;
use scene::{SceneDefinition, SceneOutput, SceneSource, SceneTransition, VideoSceneOptions};
use std::env;
use std::io::{self, BufRead, BufReader, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

enum RuntimeCommand {
    Ping {
        reply: mpsc::Sender<Result<(), String>>,
    },
    Kill {
        reply: mpsc::Sender<Result<(), String>>,
    },
    SetScene {
        scene: scene::SceneDefinition,
        reply: mpsc::Sender<Result<(), String>>,
    },
    RenderPreview {
        scene: scene::SceneDefinition,
        output_path: String,
        width: u32,
        height: u32,
        output_id: Option<String>,
        reply: mpsc::Sender<Result<(), String>>,
    },
}

fn print_usage() {
    eprintln!("walltone-runtime");
    eprintln!();
    eprintln!("Usage:");
    eprintln!("  walltone-runtime serve");
    eprintln!("  walltone-runtime show-image --path <image> [options]");
    eprintln!("  walltone-runtime show-video --path <video> [options]");
    eprintln!("  walltone-runtime --help");
    eprintln!();
    eprintln!("Common options:");
    eprintln!("  --output <id>           Output id hint. Repeatable.");
    eprintln!("  --output-name <name>    Output connector/name hint, e.g. HDMI-A-1. Repeatable.");
    eprintln!("  --x <px> --y <px>       Output position hint.");
    eprintln!("  --width <px> --height <px>");
    eprintln!("  --scaling <mode>        fill | fit | stretch | center. Default: fill");
    eprintln!("  --transition <kind>     cut | fade | wipe-left | wipe-right");
    eprintln!("  --duration-ms <ms>      Transition duration.");
    eprintln!("  --easing <kind>         linear | ease-in | ease-out | ease-in-out");
    eprintln!();
    eprintln!("Video-only options:");
    eprintln!("  --mute                  Mute video scene.");
}

#[derive(Default)]
struct CliSceneOptions {
    path: Option<String>,
    output_ids: Vec<String>,
    output_names: Vec<String>,
    x: Option<i32>,
    y: Option<i32>,
    width: Option<u32>,
    height: Option<u32>,
    scaling_mode: Option<String>,
    transition_kind: Option<String>,
    transition_duration_ms: Option<u64>,
    transition_easing: Option<String>,
    mute: bool,
}

fn write_response(stdout: &mut impl Write, response: &ResponseMessage) -> Result<(), String> {
    let encoded =
        serde_json::to_string(response).map_err(|error| format!("Encode error: {error}"))?;
    stdout
        .write_all(encoded.as_bytes())
        .and_then(|_| stdout.write_all(b"\n"))
        .and_then(|_| stdout.flush())
        .map_err(|error| format!("Write error: {error}"))
}

fn spawn_renderer_loop() -> mpsc::Sender<RuntimeCommand> {
    let (tx, rx) = mpsc::channel::<RuntimeCommand>();

    thread::spawn(move || {
        let mut renderer = SceneRenderer::new();
        let tick_interval = Duration::from_millis(16);

        loop {
            match rx.recv_timeout(tick_interval) {
                Ok(command) => match command {
                    RuntimeCommand::Ping { reply } => {
                        let _ = reply.send(Ok(()));
                    }
                    RuntimeCommand::Kill { reply } => {
                        let _ = reply.send(renderer.stop());
                    }
                    RuntimeCommand::SetScene { scene, reply } => {
                        let _ = reply.send(renderer.set_scene(scene));
                    }
                    RuntimeCommand::RenderPreview {
                        scene,
                        output_path,
                        width,
                        height,
                        output_id,
                        reply,
                    } => {
                        let _ = reply.send(
                            renderer.render_preview(scene, &output_path, width, height, output_id),
                        );
                    }
                },
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Err(error) = renderer.tick() {
                        let _ = writeln!(io::stderr(), "renderer tick failed: {error}");
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });

    tx
}

fn serve() -> i32 {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let renderer_loop = spawn_renderer_loop();

    for line_result in reader.lines() {
        let line = match line_result {
            Ok(line) => line,
            Err(error) => {
                let _ = writeln!(io::stderr(), "stdin read error: {error}");
                return 1;
            }
        };

        if line.trim().is_empty() {
            continue;
        }

        let request: RequestMessage = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(error) => {
                let _ = writeln!(io::stderr(), "invalid request: {error}");
                continue;
            }
        };

        let (reply_tx, reply_rx) = mpsc::channel();
        let command = match request.payload {
            RequestPayload::Ping => RuntimeCommand::Ping { reply: reply_tx },
            RequestPayload::Kill => RuntimeCommand::Kill { reply: reply_tx },
            RequestPayload::SetScene { scene } => RuntimeCommand::SetScene {
                scene,
                reply: reply_tx,
            },
            RequestPayload::RenderPreview {
                scene,
                output_path,
                width,
                height,
                output_id,
            } => RuntimeCommand::RenderPreview {
                scene,
                output_path,
                width,
                height,
                output_id,
                reply: reply_tx,
            },
        };

        let result = match renderer_loop.send(command) {
            Ok(()) => match reply_rx.recv() {
                Ok(result) => result,
                Err(error) => Err(format!("Renderer loop reply failed: {error}")),
            },
            Err(error) => Err(format!("Renderer loop send failed: {error}")),
        };
        let response = ResponseMessage {
            id: request.id,
            ok: result.is_ok(),
            error: result.err(),
        };

        if let Err(error) = write_response(&mut stdout, &response) {
            let _ = writeln!(io::stderr(), "{error}");
            return 1;
        }
    }

    0
}

fn parse_scene_cli(args: &[String]) -> Result<CliSceneOptions, String> {
    let mut options = CliSceneOptions {
        scaling_mode: Some("fill".to_string()),
        ..Default::default()
    };
    let mut index = 0;

    while index < args.len() {
        match args[index].as_str() {
            "--path" => {
                index += 1;
                options.path = Some(
                    args.get(index)
                        .cloned()
                        .ok_or_else(|| "--path requires a value.".to_string())?,
                );
            }
            "--output" => {
                index += 1;
                options.output_ids.push(
                    args.get(index)
                        .cloned()
                        .ok_or_else(|| "--output requires a value.".to_string())?,
                );
            }
            "--output-name" => {
                index += 1;
                options.output_names.push(
                    args.get(index)
                        .cloned()
                        .ok_or_else(|| "--output-name requires a value.".to_string())?,
                );
            }
            "--x" => {
                index += 1;
                options.x = Some(
                    args.get(index)
                        .ok_or_else(|| "--x requires a value.".to_string())?
                        .parse()
                        .map_err(|_| "--x must be an integer.".to_string())?,
                );
            }
            "--y" => {
                index += 1;
                options.y = Some(
                    args.get(index)
                        .ok_or_else(|| "--y requires a value.".to_string())?
                        .parse()
                        .map_err(|_| "--y must be an integer.".to_string())?,
                );
            }
            "--width" => {
                index += 1;
                options.width = Some(
                    args.get(index)
                        .ok_or_else(|| "--width requires a value.".to_string())?
                        .parse()
                        .map_err(|_| "--width must be a positive integer.".to_string())?,
                );
            }
            "--height" => {
                index += 1;
                options.height = Some(
                    args.get(index)
                        .ok_or_else(|| "--height requires a value.".to_string())?
                        .parse()
                        .map_err(|_| "--height must be a positive integer.".to_string())?,
                );
            }
            "--scaling" => {
                index += 1;
                options.scaling_mode = Some(
                    args.get(index)
                        .cloned()
                        .ok_or_else(|| "--scaling requires a value.".to_string())?,
                );
            }
            "--transition" => {
                index += 1;
                options.transition_kind = Some(
                    args.get(index)
                        .cloned()
                        .ok_or_else(|| "--transition requires a value.".to_string())?,
                );
            }
            "--duration-ms" => {
                index += 1;
                options.transition_duration_ms = Some(
                    args.get(index)
                        .ok_or_else(|| "--duration-ms requires a value.".to_string())?
                        .parse()
                        .map_err(|_| "--duration-ms must be an integer.".to_string())?,
                );
            }
            "--easing" => {
                index += 1;
                options.transition_easing = Some(
                    args.get(index)
                        .cloned()
                        .ok_or_else(|| "--easing requires a value.".to_string())?,
                );
            }
            "--mute" => {
                options.mute = true;
            }
            other => return Err(format!("Unknown option: {other}")),
        }

        index += 1;
    }

    if options.path.is_none() {
        return Err("--path is required.".to_string());
    }

    if options.output_ids.is_empty() && options.output_names.is_empty() {
        options.output_ids.push("default".to_string());
    }

    Ok(options)
}

fn outputs_from_cli(options: &CliSceneOptions) -> Vec<SceneOutput> {
    let count = options
        .output_ids
        .len()
        .max(options.output_names.len())
        .max(1);
    let mut outputs = Vec::with_capacity(count);

    for index in 0..count {
        let name = options.output_names.get(index).cloned();
        let id = options
            .output_ids
            .get(index)
            .cloned()
            .or_else(|| name.clone())
            .unwrap_or_else(|| "default".to_string());

        outputs.push(SceneOutput {
            id,
            name,
            x: options.x,
            y: options.y,
            width: options.width,
            height: options.height,
            scale: None,
            scaling_mode: options.scaling_mode.clone(),
        });
    }

    outputs
}

fn transition_from_cli(options: &CliSceneOptions) -> Option<SceneTransition> {
    options
        .transition_kind
        .as_ref()
        .map(|kind| SceneTransition {
            kind: kind.clone(),
            duration_ms: options.transition_duration_ms,
            easing: options.transition_easing.clone(),
        })
}

fn build_image_scene(options: CliSceneOptions) -> SceneDefinition {
    let path = options.path.clone().expect("path validated");
    let outputs = outputs_from_cli(&options);
    SceneDefinition {
        source: SceneSource::Image { image_path: path },
        outputs,
        transition: transition_from_cli(&options),
        effects: None,
    }
}

fn build_video_scene(options: CliSceneOptions) -> SceneDefinition {
    let path = options.path.clone().expect("path validated");
    let outputs = outputs_from_cli(&options);
    SceneDefinition {
        source: SceneSource::Video {
            video_path: path,
            options: Some(VideoSceneOptions {
                mute: Some(options.mute),
            }),
        },
        outputs,
        transition: transition_from_cli(&options),
        effects: None,
    }
}

fn run_scene(scene: SceneDefinition) -> i32 {
    let mut renderer = SceneRenderer::new();
    let wayland_display = env::var("WAYLAND_DISPLAY").ok();
    eprintln!(
        "walltone-runtime: presenter={}, wayland_display={}",
        renderer.presenter_id(),
        wayland_display.as_deref().unwrap_or("<unset>")
    );
    if let Err(error) = renderer.set_scene(scene) {
        let _ = writeln!(io::stderr(), "failed to set scene: {error}");
        return 1;
    }

    let tick_interval = Duration::from_millis(16);
    loop {
        if let Err(error) = renderer.tick() {
            let _ = writeln!(io::stderr(), "renderer tick failed: {error}");
            return 1;
        }
        thread::sleep(tick_interval);
    }
}

fn main() {
    let args = env::args().collect::<Vec<_>>();
    let command = args.get(1).map(String::as_str);

    let exit_code = match command {
        Some("serve") => serve(),
        Some("show-image") => match parse_scene_cli(&args[2..]) {
            Ok(options) => run_scene(build_image_scene(options)),
            Err(error) => {
                let _ = writeln!(io::stderr(), "{error}");
                print_usage();
                1
            }
        },
        Some("show-video") => match parse_scene_cli(&args[2..]) {
            Ok(options) => run_scene(build_video_scene(options)),
            Err(error) => {
                let _ = writeln!(io::stderr(), "{error}");
                print_usage();
                1
            }
        },
        Some("--help") | Some("-h") | None => {
            print_usage();
            0
        }
        Some(other) => {
            let _ = writeln!(io::stderr(), "unknown command: {other}");
            print_usage();
            1
        }
    };

    std::process::exit(exit_code);
}

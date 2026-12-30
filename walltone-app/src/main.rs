//! Browse wallpapers, set them, and make colour themes from them.

// No console window next to the real one.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod api;
mod apply;
mod autostart;
mod drops;
mod engine;
mod events;
mod keys;
mod library;
mod options;
mod paths;
mod service;
mod settings;
#[cfg(target_os = "linux")]
mod stage;
mod steam;
mod steam_here;
mod theme;
mod thumbnails;
mod ui;

use settings::Store;
use std::process::ExitCode;

const HELP: &str = "\
Browse wallpapers, set them, and make color themes from them.

Usage: walltone-app [COMMAND]

Commands:
  restore    Bring back the last wallpaper without opening a window

Options:
  -h, --help       Print help
  -V, --version    Print version

Use walltone-runtime to control the wallpaper from scripts.";

struct Window(ui::App);

impl eframe::App for Window {
    fn update(&mut self, context: &egui::Context, _: &mut eframe::Frame) {
        self.0.show(context);
    }
}

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let (store, settings, problem) = Store::open(settings::default_path());
    match arguments.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => {}
        ["restore"] => return finish(apply::restore(&settings)),
        // The daemon asks for these two while a playlist is running.
        ["show-scene", folder, outputs @ ..] => {
            return finish(apply::show_scene(&settings, folder.as_ref(), &owned(outputs)));
        }
        ["end-scenes", outputs @ ..] => {
            return finish(apply::end_scenes(&settings, &owned(outputs)));
        }
        ["-h" | "--help"] => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        ["-V" | "--version"] => {
            println!("walltone-app {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        _ => return fail(&format!("I do not understand \"{}\".\n\n{HELP}", arguments.join(" "))),
    }

    // While the window opens.
    let fonts = ui::fonts::find_system();
    let viewport = egui::ViewportBuilder::default()
        .with_title("Walltone")
        .with_app_id("walltone-app")
        .with_inner_size([1320.0, 860.0])
        .with_min_inner_size([820.0, 520.0]);
    let viewport = match eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")) {
        Ok(icon) => viewport.with_icon(icon),
        Err(_) => viewport,
    };
    let options = eframe::NativeOptions {
        viewport,
        #[cfg(windows)]
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    let result = eframe::run_native(
        "Walltone",
        options,
        Box::new(|creation| {
            let mut app = ui::App::new(&creation.egui_ctx, store, settings, Some(fonts));
            if let Some(problem) = problem {
                app.toast(true, problem);
            }
            #[cfg(target_os = "linux")]
            app.listen_for_drops(creation);
            Ok(Box::new(Window(app)))
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let error = format!("Could not open a window: {error}");
            // There is no terminal to print it to.
            #[cfg(windows)]
            rfd::MessageDialog::new().set_title("Walltone").set_description(&error).show();
            fail(&error)
        }
    }
}

fn owned(texts: &[&str]) -> Vec<String> {
    texts.iter().map(ToString::to_string).collect()
}

fn finish(result: Result<(), String>) -> ExitCode {
    result.map_or_else(|error| fail(&error), |()| ExitCode::SUCCESS)
}

fn fail(error: &str) -> ExitCode {
    eprintln!("error: {error}");
    ExitCode::FAILURE
}

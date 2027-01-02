//! The Walltone wallpaper daemon, and a command line for controlling it.

// Without video, some of what the engine offers has nobody to use it.
#![cfg_attr(not(feature = "video"), allow(dead_code, unused_variables))]

mod cli;
mod daemon;
mod engine;
mod gpu;
mod layout;
#[macro_use]
mod log;
#[cfg(feature = "audio")]
mod audio;
mod media;
mod memory;
mod platform;
mod playlist;
mod power;
mod scene;
mod state;
#[cfg(feature = "video")]
mod video;

fn main() -> std::process::ExitCode {
    match cli::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "walltone-runtime: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

//! What each desktop has to provide: a list of outputs, a window behind
//! everything else on each of them, and a way to sleep until something happens.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(unix, not(target_os = "macos")))]
mod unix;
#[cfg(all(unix, not(target_os = "macos")))]
mod wayland;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(all(unix, not(target_os = "macos")))]
mod x11;

use crate::gpu::RawTarget;
use std::sync::Arc;
use std::time::Duration;
use walltone_protocol::Output;

/// Interrupts [`Platform::wait`] from any thread.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

// No desktop needs all of them.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Outputs were added, removed or rearranged.
    OutputsChanged,
    /// The surface on this output can be drawn to, or changed size.
    Ready(String),
    /// The desktop wants the next frame for this output.
    Frame(String),
    /// Something was in front of this output, and its picture has to be drawn again.
    Exposed(String),
    /// The surface on this output is gone and has to be opened again.
    Lost(String),
}

pub struct SurfaceInfo {
    pub target: RawTarget,
    /// Size in physical pixels.
    pub width: u32,
    pub height: u32,
}

pub trait Platform {
    fn name(&self) -> &'static str;

    fn outputs(&self) -> Vec<Output>;

    /// Creates the wallpaper window. [`Event::Ready`] follows once it is usable.
    fn open(&mut self, output: &str) -> Result<(), String>;

    /// The GPU surface must already have been dropped.
    fn close(&mut self, output: &str);

    /// `None` until the surface is ready.
    fn surface(&self, output: &str) -> Option<SurfaceInfo>;

    /// Called right before presenting. Returns whether [`Event::Frame`] will
    /// report when the next frame is wanted; if not, presenting itself waits.
    fn before_present(&mut self, _output: &str) -> bool {
        false
    }

    /// Whether something is known to cover this output completely.
    fn is_covered(&self, _output: &str) -> bool {
        false
    }

    /// PCI address of the GPU that drives the desktop, like `0000:01:00.0`.
    fn preferred_gpu(&self) -> Option<String> {
        None
    }

    fn waker(&self) -> Waker;

    /// Sleeps until something happens, the waker is called, or time is up.
    fn wait(&mut self, timeout: Option<Duration>) -> Result<Vec<Event>, String>;

    /// Puts the desktop back the way it was.
    fn shut_down(&mut self) {}
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn connect() -> Result<Box<dyn Platform>, String> {
    let forced = std::env::var("WALLTONE_PLATFORM").ok();
    let mut problems = Vec::new();
    if forced.as_deref() != Some("x11") {
        match wayland::Wayland::connect() {
            Ok(platform) => return Ok(Box::new(platform)),
            Err(error) => problems.push(format!("Wayland: {error}")),
        }
    }
    // Also reached on GNOME, which lacks layer-shell but keeps desktop windows
    // from Xwayland behind everything else.
    if forced.as_deref() != Some("wayland") {
        match x11::X11::connect() {
            Ok(platform) => return Ok(Box::new(platform)),
            Err(error) => problems.push(format!("X11: {error}")),
        }
    }
    Err(format!("No usable desktop session. {}", problems.join(". ")))
}

#[cfg(target_os = "windows")]
pub fn connect() -> Result<Box<dyn Platform>, String> {
    windows::Windows::connect().map(|platform| Box::new(platform) as _)
}

#[cfg(target_os = "macos")]
pub fn connect() -> Result<Box<dyn Platform>, String> {
    macos::MacOs::connect().map(|platform| Box::new(platform) as _)
}

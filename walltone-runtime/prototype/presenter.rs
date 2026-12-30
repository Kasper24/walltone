#[cfg(target_os = "macos")]
use crate::macos::MacosPresenter;
use crate::renderer::RenderedFrame;
#[cfg(feature = "wayland-layer-shell")]
use crate::wayland::WaylandPresenter;
#[cfg(target_os = "windows")]
use crate::windows::WindowsPresenter;
use std::env;

pub trait PlatformPresenter {
    fn id(&self) -> &'static str;
    fn present(&mut self, frames: &[RenderedFrame]) -> Result<(), String>;
    fn clear(&mut self) -> Result<(), String>;
    fn pump(&mut self) -> Result<(), String>;
}

pub struct RuntimePresenter {
    inner: Box<dyn PlatformPresenter + Send>,
}

impl RuntimePresenter {
    pub fn new() -> Self {
        Self {
            inner: select_presenter(),
        }
    }

    pub fn present(&mut self, frames: &[RenderedFrame]) -> Result<(), String> {
        self.inner.present(frames)
    }

    pub fn id(&self) -> &'static str {
        self.inner.id()
    }

    pub fn clear(&mut self) -> Result<(), String> {
        self.inner.clear()
    }

    pub fn pump(&mut self) -> Result<(), String> {
        self.inner.pump()
    }
}

fn select_presenter() -> Box<dyn PlatformPresenter + Send> {
    match env::var("WALLTONE_RUNTIME_PLATFORM")
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("wayland") => build_wayland_presenter(),
        Some("windows") => build_windows_presenter(),
        Some("macos") => build_macos_presenter(),
        Some("noop") => Box::new(NoopPresenter),
        Some(_) | None => auto_detect_presenter(),
    }
}

fn auto_detect_presenter() -> Box<dyn PlatformPresenter + Send> {
    if env::var_os("WAYLAND_DISPLAY").is_some() {
        return build_wayland_presenter();
    }

    #[cfg(target_os = "windows")]
    {
        return build_windows_presenter();
    }

    #[cfg(target_os = "macos")]
    {
        return build_macos_presenter();
    }

    Box::new(NoopPresenter)
}

fn build_wayland_presenter() -> Box<dyn PlatformPresenter + Send> {
    #[cfg(feature = "wayland-layer-shell")]
    {
        return Box::new(WaylandPresenter::new());
    }

    #[cfg(not(feature = "wayland-layer-shell"))]
    {
        Box::new(UnavailablePresenter::new(
            "wayland",
            "walltone-runtime was built without the wayland-layer-shell feature.",
        ))
    }
}

fn build_windows_presenter() -> Box<dyn PlatformPresenter + Send> {
    #[cfg(target_os = "windows")]
    {
        return Box::new(WindowsPresenter::new());
    }

    #[cfg(not(target_os = "windows"))]
    {
        Box::new(UnavailablePresenter::new(
            "windows",
            "walltone-runtime was built for a non-Windows target.",
        ))
    }
}

fn build_macos_presenter() -> Box<dyn PlatformPresenter + Send> {
    #[cfg(target_os = "macos")]
    {
        return Box::new(MacosPresenter::new());
    }

    #[cfg(not(target_os = "macos"))]
    {
        Box::new(UnavailablePresenter::new(
            "macos",
            "walltone-runtime was built for a non-macOS target.",
        ))
    }
}

struct NoopPresenter;

impl PlatformPresenter for NoopPresenter {
    fn id(&self) -> &'static str {
        "noop"
    }

    fn present(&mut self, _frames: &[RenderedFrame]) -> Result<(), String> {
        Ok(())
    }

    fn clear(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn pump(&mut self) -> Result<(), String> {
        Ok(())
    }
}

#[cfg_attr(feature = "wayland-layer-shell", allow(dead_code))]
struct UnavailablePresenter {
    id: &'static str,
    reason: &'static str,
}

impl UnavailablePresenter {
    #[cfg_attr(feature = "wayland-layer-shell", allow(dead_code))]
    fn new(id: &'static str, reason: &'static str) -> Self {
        Self { id, reason }
    }
}

impl PlatformPresenter for UnavailablePresenter {
    fn id(&self) -> &'static str {
        self.id
    }

    fn present(&mut self, _frames: &[RenderedFrame]) -> Result<(), String> {
        Err(format!(
            "{} presenter is unavailable: {}",
            self.id, self.reason
        ))
    }

    fn clear(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn pump(&mut self) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(target_os = "windows")]
impl PlatformPresenter for WindowsPresenter {
    fn id(&self) -> &'static str {
        "windows"
    }

    fn present(&mut self, frames: &[RenderedFrame]) -> Result<(), String> {
        WindowsPresenter::present(self, frames)
    }

    fn clear(&mut self) -> Result<(), String> {
        WindowsPresenter::clear(self);
        Ok(())
    }

    fn pump(&mut self) -> Result<(), String> {
        WindowsPresenter::pump(self)
    }
}

#[cfg(target_os = "macos")]
impl PlatformPresenter for MacosPresenter {
    fn id(&self) -> &'static str {
        "macos"
    }

    fn present(&mut self, frames: &[RenderedFrame]) -> Result<(), String> {
        MacosPresenter::present(self, frames)
    }

    fn clear(&mut self) -> Result<(), String> {
        MacosPresenter::clear(self);
        Ok(())
    }

    fn pump(&mut self) -> Result<(), String> {
        MacosPresenter::pump(self)
    }
}

#[cfg(feature = "wayland-layer-shell")]
impl PlatformPresenter for WaylandPresenter {
    fn id(&self) -> &'static str {
        "wayland"
    }

    fn present(&mut self, frames: &[RenderedFrame]) -> Result<(), String> {
        WaylandPresenter::present(self, frames)
    }

    fn clear(&mut self) -> Result<(), String> {
        WaylandPresenter::clear(self);
        Ok(())
    }

    fn pump(&mut self) -> Result<(), String> {
        WaylandPresenter::pump(self)
    }
}

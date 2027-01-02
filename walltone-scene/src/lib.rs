//! Reads Wallpaper Engine scenes, so that Walltone can draw them itself.
//!
//! Works the same on every system: nothing in here may depend on the one it runs on. A scene's
//! own files come from its package, and everything it shares with others from the `assets` of
//! the user's own copy of Wallpaper Engine.

mod bytes;
pub mod files;
mod json;
pub mod material;
pub mod model;
pub mod particles;
pub mod puppet;
pub mod render;
pub mod scene;
pub mod shader;
pub mod tex;

use std::fmt;

pub use glam::Vec2;

/// What went wrong, in words.
#[derive(Clone, Debug)]
pub struct Error(String);

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Error(message.into())
    }

    /// Says where the problem is.
    pub(crate) fn within(self, place: &str) -> Self {
        Error(format!("{place}: {self}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error(e.to_string())
    }
}

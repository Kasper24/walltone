//! Folders for files that can be recreated.

use std::path::PathBuf;

/// Same place as the `env-paths` package that the Electron app uses.
fn cache() -> PathBuf {
    let folder = if cfg!(windows) { dirs::data_local_dir() } else { dirs::cache_dir() }
        .unwrap_or_else(std::env::temp_dir)
        .join("walltone");
    if cfg!(windows) {
        folder.join("Cache")
    } else {
        folder
    }
}

pub fn thumbnails() -> PathBuf {
    cache().join("thumbnails")
}

pub fn downloads() -> PathBuf {
    cache().join("downloads")
}

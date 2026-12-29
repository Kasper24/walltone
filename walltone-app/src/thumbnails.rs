//! Small versions of wallpapers, made by the wallpaper service's program. It
//! can open every format there is, and a broken file cannot take this one down.

use crate::library::{Kind, Wallpaper};
use sha1::{Digest, Sha1};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;
use walltone_protocol::{Client, Preview, Request, Scaling, Source};

/// Themes are made from this too, so changing it changes themes.
const WIDTH: u32 = 640;

/// Finds or creates the thumbnail of a wallpaper.
pub fn get(wallpaper: &Wallpaper, folder: &Path) -> Result<PathBuf, String> {
    if wallpaper.kind == Kind::Shader {
        return shader(&wallpaper.path, folder);
    }
    let path = folder.join(name(&wallpaper.preview)?);
    if !path.is_file() {
        create(&wallpaper.preview, &path, WIDTH)?;
    }
    Ok(path)
}

/// Changes whenever the file does.
fn name(path: &Path) -> Result<String, String> {
    let failed = |e| format!("{}: {e}", path.display());
    let metadata = fs::metadata(path).map_err(failed)?;
    let modified = metadata.modified().map_err(failed)?;
    let modified = modified.duration_since(UNIX_EPOCH).map_or(0, |time| time.as_nanos());
    let mut hash = Sha1::new();
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.update(format!("|{modified}|{}", metadata.len()));
    let hash: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("{hash}.jpeg"))
}

/// Makes a JPEG that is at most `width` pixels wide.
pub fn create(from: &Path, to: &Path, width: u32) -> Result<(), String> {
    let mut command = Command::new(walltone_protocol::daemon_binary());
    command.arg("thumbnail").arg(from).arg(to).args(["--width", &width.to_string()]);
    hide_window(&mut command);
    let output = command
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Could not start walltone-runtime: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    let error = error.lines().rfind(|line| !line.trim().is_empty()).unwrap_or("unknown error");
    Err(error.trim_start_matches("walltone-runtime: ").to_string())
}

/// Only the daemon has a graphics card at hand.
fn shader(source: &Path, folder: &Path) -> Result<PathBuf, String> {
    let source = source.to_string_lossy();
    let version = env!("CARGO_PKG_VERSION");
    let path = folder.join(format!("{}-{version}.png", source.replace([':', '/', '\\'], "-")));
    if !path.is_file() {
        fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let mut client = Client::connect_or_start().map_err(|e| e.to_string())?;
        client
            .request(Request::Preview(Preview {
                source: Source::Shader { path: source.into_owned() },
                scaling: Scaling::Fill,
                effects: Vec::new(),
                background: None,
                width: WIDTH,
                height: WIDTH * 9 / 16,
                path: path.to_string_lossy().into_owned(),
            }))
            .map_err(|e| e.to_string())?;
    }
    Ok(path)
}

/// Console programs would open a window on Windows.
pub fn hide_window(command: &mut Command) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_contents() {
        let path = std::env::temp_dir().join(format!("walltone-name-{}", std::process::id()));
        fs::write(&path, "a").unwrap();
        let first = name(&path).unwrap();
        assert_eq!(first, name(&path).unwrap());
        assert_eq!(first.len(), 45);
        fs::write(&path, "ab").unwrap();
        assert_ne!(first, name(&path).unwrap());
        fs::remove_file(&path).unwrap();
        assert!(name(&path).is_err());
    }
}

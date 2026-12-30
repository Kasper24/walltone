//! Small versions of wallpapers, made by the wallpaper service's program. It
//! can open every format there is, and a broken file cannot take this one down.

use crate::api::{Http, Larger};
use crate::library::{Kind, Wallpaper};
use sha1::{Digest, Sha1};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};
use walltone_protocol::{Client, Preview, Request, Scaling, Source};

/// Themes are made from this too, so changing it changes themes.
const WIDTH: u32 = 640;
/// For where they are shown so large that the others would be blurry.
pub const LARGE: u32 = 1280;

/// Finds or creates the thumbnail of a wallpaper.
pub fn get(wallpaper: &Wallpaper, folder: &Path) -> Result<PathBuf, String> {
    if wallpaper.kind == Kind::Shader {
        return shader(&wallpaper.path, folder, WIDTH);
    }
    let path = folder.join(format!("{}.jpeg", name(&wallpaper.preview)?));
    if !path.is_file() {
        create(&wallpaper.preview, &path, WIDTH)?;
    }
    Ok(path)
}

/// Finds or creates one that is [`LARGE`], if there is anything to make it from.
pub fn larger(wallpaper: &Wallpaper, folder: &Path) -> Result<PathBuf, String> {
    if wallpaper.kind == Kind::Shader {
        return shader(&wallpaper.path, folder, LARGE);
    }
    let from = match video_of(wallpaper) {
        // Many of them only have a tiny square as their preview.
        Some(video) if width_of(&wallpaper.preview).is_none_or(|width| width < WIDTH) => video,
        _ => wallpaper.preview.clone(),
    };
    let path = folder.join(format!("{}-{LARGE}.jpeg", name(&from)?));
    if !path.is_file() {
        create(&from, &path, LARGE)?;
    }
    Ok(path)
}

/// The file of a wallpaper from the workshop that is a video.
pub fn video_of(wallpaper: &Wallpaper) -> Option<PathBuf> {
    match wallpaper.source() {
        Some(Source::Video { path }) if wallpaper.kind == Kind::Project => Some(path.into()),
        _ => None,
    }
}

fn width_of(picture: &Path) -> Option<u32> {
    // The names of previews do not always tell what they are.
    let reader = image::ImageReader::open(picture).ok()?.with_guessed_format().ok()?;
    reader.into_dimensions().ok().map(|(width, _)| width)
}

/// How much of what was seen online is kept, and how much is left after tidying up.
const KEPT: (u64, u64) = (400 << 20, 250 << 20);

/// A preview from the internet. The same address always has the same picture.
pub fn online(url: &str, folder: &Path, http: &Http, limit: u64) -> Result<Vec<u8>, String> {
    let name = hex(&Sha1::digest(url.as_bytes()));
    let folder = folder.join("online");
    let path = folder.join(&name);
    if let Some(bytes) = known(&path) {
        return Ok(bytes);
    }
    let bytes = http.bytes(url, limit)?;
    if image::guess_format(&bytes).is_ok() {
        // Only for the next time, so it does not matter if this fails.
        let partial = folder.join(format!("{name}.{}.part", std::process::id()));
        let _ = fs::create_dir_all(&folder)
            .and_then(|()| fs::write(&partial, &bytes))
            .and_then(|()| fs::rename(&partial, &path));
    }
    Ok(bytes)
}

/// A larger preview from the internet. Of whole wallpapers, only a smaller version
/// is kept.
pub fn online_larger(larger: &Larger, folder: &Path, http: &Http) -> Result<Vec<u8>, String> {
    const PREVIEW: u64 = 16 << 20;
    const WALLPAPER: u64 = 64 << 20;
    if !larger.heavy {
        return online(&larger.url, folder, http, PREVIEW);
    }
    let name = hex(&Sha1::digest(larger.url.as_bytes()));
    let folder = folder.join("online");
    let path = folder.join(format!("{name}-{LARGE}.jpeg"));
    if let Some(bytes) = known(&path) {
        return Ok(bytes);
    }
    let bytes = http.bytes(&larger.url, WALLPAPER)?;
    let format = image::guess_format(&bytes).map_err(|e| e.to_string())?;
    let extension = format.extensions_str().first().copied().unwrap_or("jpg");
    let whole = folder.join(format!("{name}.{}.{extension}", std::process::id()));
    let made = fs::create_dir_all(&folder)
        .and_then(|()| fs::write(&whole, bytes))
        .map_err(|e| e.to_string())
        .and_then(|()| create(&whole, &path, LARGE));
    let _ = fs::remove_file(&whole);
    made?;
    fs::read(&path).map_err(|e| e.to_string())
}

/// Something that was kept, which gets to stay because it is used.
fn known(path: &Path) -> Option<Vec<u8>> {
    let bytes = fs::read(path).ok()?;
    if let Ok(file) = fs::File::options().append(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
    Some(bytes)
}

fn hex(hash: &[u8]) -> String {
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Throws away the previews that nobody has looked at for the longest time.
pub fn tidy(folder: &Path, (most, rest): (u64, u64)) {
    let entries = fs::read_dir(folder.join("online")).into_iter().flatten().flatten();
    let mut files: Vec<_> = entries
        .filter_map(|entry| {
            let metadata = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            Some((metadata.modified().ok()?, metadata.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    if total <= most {
        return;
    }
    files.sort_unstable();
    for (_, size, path) in files {
        if total <= rest {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

pub fn tidy_up(folder: &Path) {
    tidy(folder, KEPT);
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
    Ok(hex(&hash.finalize()))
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
fn shader(source: &Path, folder: &Path, width: u32) -> Result<PathBuf, String> {
    let source = source.to_string_lossy();
    let version = env!("CARGO_PKG_VERSION");
    let name = source.replace([':', '/', '\\'], "-");
    let path = folder.join(match width {
        WIDTH => format!("{name}-{version}.png"),
        _ => format!("{name}-{version}-{width}.png"),
    });
    if !path.is_file() {
        fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let mut client = Client::connect_or_start().map_err(|e| e.to_string())?;
        client
            .request(Request::Preview(Preview {
                source: Source::Shader { path: source.into_owned() },
                scaling: Scaling::Fill,
                effects: Vec::new(),
                background: None,
                width,
                height: width * 9 / 16,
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
    fn old_previews_make_room() {
        let root = std::env::temp_dir().join(format!("walltone-tidy-{}", std::process::id()));
        fs::create_dir_all(root.join("online")).unwrap();
        for (name, age) in [("old", 300), ("used", 10), ("older", 900)] {
            let path = root.join("online").join(name);
            fs::write(&path, [0; 100]).unwrap();
            let time = SystemTime::now() - std::time::Duration::from_secs(age);
            fs::File::options().append(true).open(&path).unwrap().set_modified(time).unwrap();
        }
        let left = || fs::read_dir(root.join("online")).unwrap().count();
        tidy(&root, (300, 100));
        assert_eq!(left(), 3);
        tidy(&root, (299, 100));
        assert_eq!(left(), 1);
        assert!(root.join("online/used").is_file());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn names_follow_the_contents() {
        let path = std::env::temp_dir().join(format!("walltone-name-{}", std::process::id()));
        fs::write(&path, "a").unwrap();
        let first = name(&path).unwrap();
        assert_eq!(first, name(&path).unwrap());
        assert_eq!(first.len(), 40);
        fs::write(&path, "ab").unwrap();
        assert_ne!(first, name(&path).unwrap());
        fs::remove_file(&path).unwrap();
        assert!(name(&path).is_err());
    }
}

//! Opening wallpapers. Everything here runs on a worker thread, so a slow disk
//! or a huge file never stalls what is already on screen.

use fast_image_resize as fir;
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};
use std::path::Path;
use walltone_protocol::{parse_color, Source, IMAGE_EXTENSIONS, VIDEO_EXTENSIONS};

pub const BUILTIN_SHADERS: [(&str, &str); 3] = [
    ("aurora", include_str!("shaders/aurora.wgsl")),
    ("silk", include_str!("shaders/silk.wgsl")),
    ("starfield", include_str!("shaders/starfield.wgsl")),
];

pub enum Loaded {
    Image(RgbaImage),
    #[cfg(feature = "video")]
    Video(crate::video::VideoStream),
    Shader(String),
    Color([f32; 3]),
    /// Another program shows it.
    Elsewhere,
}

/// Picks the largest useful size for an image given its own size, or `None` to
/// keep it as it is.
pub type SizeLimit = Box<dyn Fn((u32, u32)) -> Option<(u32, u32)> + Send>;

/// Turns [`Source::Auto`] into something concrete.
pub fn resolve(source: &Source) -> Result<Source, String> {
    let Source::Auto { path } = source else { return Ok(source.clone()) };
    if path.starts_with('#') {
        return Ok(Source::Color { color: path.clone() });
    }
    if path.starts_with("builtin:") {
        return Ok(Source::Shader { path: path.clone() });
    }
    let path = path.clone();
    let extension = extension(&path);
    if extension == "wgsl" {
        Ok(Source::Shader { path })
    } else if VIDEO_EXTENSIONS.contains(&extension.as_str()) {
        Ok(Source::Video { path })
    } else if IMAGE_EXTENSIONS.contains(&extension.as_str()) {
        Ok(Source::Image { path })
    } else if !Path::new(&path).exists() {
        Err(format!("{path} does not exist."))
    } else {
        Err(format!("{path} is not a kind of file Walltone can show."))
    }
}

fn extension(path: &str) -> String {
    Path::new(path).extension().map_or_else(String::new, |e| e.to_string_lossy().to_lowercase())
}

pub fn load(source: &Source, limit: &SizeLimit) -> Result<Loaded, String> {
    match source {
        Source::Auto { .. } => load(&resolve(source)?, limit),
        Source::Image { path } => load_image(path, limit).map(Loaded::Image),
        Source::Video { path } => load_video(path),
        Source::Shader { path } => load_shader(path).map(Loaded::Shader),
        Source::Color { color } => parse_color(color)
            .map(Loaded::Color)
            .ok_or_else(|| format!("{color} is not a colour like #1e1e2e.")),
    }
}

/// Like [`load`], but gives a single picture of a video rather than playing it.
pub fn load_still(source: &Source, limit: &SizeLimit) -> Result<Loaded, String> {
    match resolve(source)? {
        // Many clips open on black, so look a little way in.
        #[cfg(feature = "video")]
        Source::Video { path } => crate::video::frame_at(&path, 1.0).map(Loaded::Image),
        source => load(&source, limit),
    }
}

#[cfg(feature = "video")]
fn load_video(path: &str) -> Result<Loaded, String> {
    crate::video::VideoStream::open(path).map(Loaded::Video)
}

#[cfg(not(feature = "video"))]
fn load_video(_: &str) -> Result<Loaded, String> {
    Err("This build of walltone-runtime has no video support.".into())
}

fn load_shader(path: &str) -> Result<String, String> {
    if let Some(name) = path.strip_prefix("builtin:") {
        return BUILTIN_SHADERS
            .iter()
            .find(|(builtin, _)| *builtin == name)
            .map(|(_, code)| (*code).to_string())
            .ok_or_else(|| {
                let names: Vec<_> = BUILTIN_SHADERS.iter().map(|(name, _)| *name).collect();
                format!("There is no built-in shader {name}. Try {}.", names.join(", "))
            });
    }
    std::fs::read_to_string(path).map_err(|error| format!("Could not read {path}: {error}"))
}

fn load_image(path: &str, limit: &SizeLimit) -> Result<RgbaImage, String> {
    let image = match decode_image(path) {
        Ok(image) => image,
        // FFmpeg reads formats the image crate does not, such as AVIF and JXL.
        Err(error) => decode_with_ffmpeg(path).ok_or(error)?,
    };
    let size = (image.width(), image.height());
    Ok(match limit(size) {
        Some((width, height)) if width < size.0 && height < size.1 => shrink(image, width, height),
        _ => image,
    })
}

fn decode_image(path: &str) -> Result<RgbaImage, String> {
    let describe = |error: &dyn std::fmt::Display| format!("Could not open {path}: {error}");
    let mut reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|e| describe(&e))?;
    // The default cap rejects large panoramas.
    reader.no_limits();
    let mut decoder = reader.into_decoder().map_err(|e| describe(&e))?;
    let orientation = decoder.orientation().map_err(|e| describe(&e))?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|e| describe(&e))?;
    image.apply_orientation(orientation);
    Ok(image.into_rgba8())
}

#[cfg(feature = "video")]
fn decode_with_ffmpeg(path: &str) -> Option<RgbaImage> {
    crate::video::first_frame(path).ok()
}

#[cfg(not(feature = "video"))]
fn decode_with_ffmpeg(_: &str) -> Option<RgbaImage> {
    None
}

/// Shrinks with a proper filter. The GPU only averages four neighbouring
/// pixels, which makes large photos shimmer and look gritty.
fn shrink(image: RgbaImage, width: u32, height: u32) -> RgbaImage {
    let mut smaller = RgbaImage::new(width.max(1), height.max(1));
    let options = fir::ResizeOptions::new()
        .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::CatmullRom));
    match fir::Resizer::new().resize(&image, &mut smaller, &options) {
        Ok(()) => smaller,
        Err(error) => {
            crate::log!("could not resize an image, using it as it is: {error}");
            image
        }
    }
}

/// Writes a JPEG that is at most `width` pixels wide.
pub fn thumbnail(source: &Source, file: &Path, width: u32) -> Result<(), String> {
    let limit: SizeLimit = Box::new(move |size| {
        (size.0 > width)
            .then(|| (width, (u64::from(size.1) * u64::from(width) / u64::from(size.0)) as u32))
    });
    let Loaded::Image(mut picture) = load_still(source, &limit)? else {
        return Err(format!("There is no still picture of {}.", source.label()));
    };
    if let Some((width, height)) = limit(picture.dimensions()) {
        picture = shrink(picture, width, height);
    }
    // JPEG has no transparency, so put it on black.
    for pixel in picture.pixels_mut() {
        let alpha = u32::from(pixel[3]);
        for channel in 0..3 {
            pixel[channel] = ((u32::from(pixel[channel]) * alpha + 127) / 255) as u8;
        }
    }
    let picture = DynamicImage::ImageRgba8(picture).into_rgb8();
    let write = || -> image::ImageResult<()> {
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // Finished files only, as others may be looking for them already.
        let partial = file.with_extension(format!("{}.part", std::process::id()));
        let result = std::fs::File::create(&partial).map_err(Into::into).and_then(|mut output| {
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, 80)
                .encode_image(&picture)
        });
        let result = result.and_then(|()| Ok(std::fs::rename(&partial, file)?));
        if result.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        result
    };
    write().map_err(|error| format!("Could not write {}: {error}", file.display()))
}

/// Whether this is the folder of a wallpaper made for Wallpaper Engine.
pub fn is_project(path: &str) -> bool {
    Path::new(path).join("project.json").is_file()
}

/// What can be shown of a project: the file of a video, or the folder of anything
/// that `linux-wallpaperengine` can draw.
fn project(folder: &str) -> Option<String> {
    let text = std::fs::read(Path::new(folder).join("project.json")).ok()?;
    let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text);
    let project: serde_json::Value = serde_json::from_slice(text).ok()?;
    match project["type"].as_str().unwrap_or("scene").to_lowercase().as_str() {
        "video" => {
            // It must not lead out of the folder.
            let file = Path::new(project["file"].as_str()?);
            let normal =
                file.components().all(|part| matches!(part, std::path::Component::Normal(_)));
            let file = normal.then(|| Path::new(folder).join(file))?;
            file.is_file().then(|| file.to_string_lossy().into_owned())
        }
        "scene" | "web" if cfg!(target_os = "linux") => Some(folder.into()),
        _ => None,
    }
}

/// Lets the app show these projects, because it knows how each of them was set up.
/// Without one, it ends what it has started on these outputs.
pub fn show_project(folder: Option<&str>, outputs: &[String]) -> Result<Loaded, String> {
    let failed = |error: &dyn std::fmt::Display| format!("Could not show a scene: {error}");
    let mut command = std::process::Command::new(app_binary());
    match folder {
        Some(folder) => command.args(["show-scene", folder]),
        None => command.arg("end-scenes"),
    };
    let output = command.args(outputs).output().map_err(|error| failed(&error))?;
    if output.status.success() {
        return Ok(Loaded::Elsewhere);
    }
    Err(failed(&String::from_utf8_lossy(&output.stderr).trim()))
}

/// `WALLTONE_APP_BIN`, then next to the current executable, then `PATH`.
fn app_binary() -> std::path::PathBuf {
    if let Some(path) = std::env::var_os("WALLTONE_APP_BIN") {
        return path.into();
    }
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("walltone-app"))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| "walltone-app".into())
}

/// Everything in `items` that can be shown, searching folders recursively.
pub fn expand(items: &[String]) -> Vec<String> {
    fn visit(path: &Path, out: &mut Vec<String>, depth: u32) {
        if let Some(folder) = path.to_str().filter(|folder| is_project(folder)) {
            // Its other files are parts of it, and not wallpapers.
            return out.extend(project(folder));
        }
        let Ok(entries) = std::fs::read_dir(path) else { return };
        let mut paths: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            // Links can form loops, so do not follow them forever.
            if path.is_dir() && depth < 12 {
                visit(&path, out, depth + 1);
            } else if let Some(text) = path.to_str() {
                let extension = extension(text);
                let known = [IMAGE_EXTENSIONS, VIDEO_EXTENSIONS, &["wgsl"]];
                if known.iter().any(|list| list.contains(&extension.as_str())) {
                    out.push(text.to_string());
                }
            }
        }
    }
    let mut out = Vec::new();
    for item in items {
        if Path::new(item).is_dir() {
            visit(Path::new(item), &mut out, 0);
        } else {
            out.push(item.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auto(path: &str) -> Result<Source, String> {
        resolve(&Source::Auto { path: path.into() })
    }

    #[test]
    fn kinds_come_from_the_extension() {
        assert!(matches!(auto("/a/B.JPG"), Ok(Source::Image { .. })));
        assert!(matches!(auto("/a/b.webm"), Ok(Source::Video { .. })));
        assert!(matches!(auto("/a/b.gif"), Ok(Source::Video { .. })));
        assert!(matches!(auto("/a/b.wgsl"), Ok(Source::Shader { .. })));
        assert!(matches!(auto("builtin:aurora"), Ok(Source::Shader { .. })));
        assert!(matches!(auto("#112233"), Ok(Source::Color { .. })));
        assert!(auto("/no/such/file").unwrap_err().contains("does not exist"));
    }

    #[test]
    fn large_images_shrink_and_small_ones_do_not_grow() {
        let dir = std::env::temp_dir().join(format!("walltone-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.png");
        RgbaImage::from_pixel(400, 200, image::Rgba([10, 200, 30, 255])).save(&path).unwrap();
        let source = Source::Image { path: path.to_str().unwrap().into() };
        let load_at = |size| {
            let limit: SizeLimit = Box::new(move |_| size);
            match load(&source, &limit) {
                Ok(Loaded::Image(image)) => (image.dimensions(), image.get_pixel(5, 5).0),
                _ => panic!("did not load as an image"),
            }
        };
        let green = [10, 200, 30, 255];
        assert_eq!(load_at(Some((100, 50))), ((100, 50), green));
        assert_eq!(load_at(Some((4000, 2000))), ((400, 200), green));
        assert_eq!(load_at(None), ((400, 200), green));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn thumbnails_keep_the_shape() {
        let dir = std::env::temp_dir().join(format!("walltone-thumbnail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.png");
        RgbaImage::from_pixel(900, 300, image::Rgba([200, 100, 50, 128])).save(&path).unwrap();
        let source = Source::Auto { path: path.to_str().unwrap().into() };
        for (width, expected) in [(300, (300, 100)), (2000, (900, 300))] {
            let file = dir.join(format!("deeper/{width}.jpeg"));
            thumbnail(&source, &file, width).unwrap();
            let picture = image::open(&file).unwrap().into_rgb8();
            assert_eq!(picture.dimensions(), expected);
            assert!(picture
                .get_pixel(9, 9)
                .0
                .iter()
                .zip([100, 50, 25])
                .all(|(a, b)| a.abs_diff(b) < 4));
        }
        let color = Source::Color { color: "#fff".into() };
        assert!(thumbnail(&color, &dir.join("b.jpeg"), 9).is_err());
        assert_eq!(std::fs::read_dir(dir.join("deeper")).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn folders_are_searched_recursively_and_in_order() {
        let dir = std::env::temp_dir().join(format!("walltone-expand-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for name in ["b.png", "a.mp4", "notes.txt", "sub/c.jpg"] {
            std::fs::write(dir.join(name), b"").unwrap();
        }
        let found = expand(&[dir.to_str().unwrap().into(), "/x/single.png".into()]);
        let names: Vec<_> = found.iter().map(|p| p.rsplit(['/', '\\']).next().unwrap()).collect();
        assert_eq!(names, ["a.mp4", "b.png", "c.jpg", "single.png"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn projects_are_one_wallpaper_each() {
        let dir = std::env::temp_dir().join(format!("walltone-projects-{}", std::process::id()));
        for (id, kind, file) in [
            ("1", "Video", "clip.mp4"),
            ("2", "scene", "scene.json"),
            ("3", "video", "../1/clip.mp4"),
            ("4", "application", "a.exe"),
        ] {
            let folder = dir.join(id);
            std::fs::create_dir_all(&folder).unwrap();
            for name in ["clip.mp4", "preview.jpg"] {
                std::fs::write(folder.join(name), "").unwrap();
            }
            let text = format!(r#"{{"type":"{kind}","file":"{file}"}}"#);
            std::fs::write(folder.join("project.json"), text).unwrap();
        }
        let text = |path: &str| dir.join(path).to_str().unwrap().to_string();
        let clip = dir.join("1").join("clip.mp4");
        let mut expected = vec![clip.to_str().unwrap().to_string()];
        if cfg!(target_os = "linux") {
            expected.push(text("2"));
        }
        assert_eq!(expand(&[text("")]), expected);
        assert_eq!(expand(&[text("1"), text("4")]), expected[..1]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! Finding wallpapers on this computer.

use crate::settings::Sources;
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use walltone_protocol::{Properties, Scaling, Source, IMAGE_EXTENSIONS, VIDEO_EXTENSIONS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Image,
    Video,
    /// A Wallpaper Engine project.
    Project,
    /// Drawn by the graphics card, from a small program.
    Shader,
}

impl Kind {
    /// As in the settings of the Electron app.
    pub fn name(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Project => "wallpaper-engine",
            Self::Shader => "shader",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Wallpaper {
    pub kind: Kind,
    /// Not necessarily unique: the file name, or the workshop id.
    pub id: String,
    pub name: String,
    /// The file, or the folder of a project.
    pub path: PathBuf,
    /// The picture that represents it. The same as `path` for files.
    pub preview: PathBuf,
    /// Seconds since 1970.
    pub added: u64,
    pub tags: Vec<String>,
    pub project: Option<Project>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// `scene`, `web`, `video` or `application`.
    pub kind: String,
    pub file: String,
}

impl Wallpaper {
    pub fn from_file(path: &Path) -> Self {
        let name =
            path.file_stem().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let extension = extension(path);
        let kind =
            if VIDEO_EXTENSIONS.contains(&extension.as_str()) { Kind::Video } else { Kind::Image };
        Self {
            kind,
            name: match download_tag(&name) {
                Some((title, _)) if !title.is_empty() => title.into(),
                _ => name.clone(),
            },
            id: name,
            path: path.into(),
            preview: path.into(),
            added: added(path),
            tags: Vec::new(),
            project: None,
        }
    }

    pub fn from_shader(name: &str) -> Self {
        let mut title = name.to_string();
        title[..1].make_ascii_uppercase();
        let path = PathBuf::from(format!("builtin:{name}"));
        Self {
            kind: Kind::Shader,
            id: name.into(),
            name: title,
            preview: path.clone(),
            path,
            added: 0,
            tags: Vec::new(),
            project: None,
        }
    }

    /// Reads a Wallpaper Engine project.
    pub fn from_project(folder: &Path) -> Result<Self, String> {
        let path = folder.join("project.json");
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let text = fs::read(&path).map_err(|e| failed(&e))?;
        // Some of these files start with a byte order mark.
        let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text);
        let project: Value = serde_json::from_slice(text).map_err(|e| failed(&e))?;
        let get = |key: &str| project[key].as_str().filter(|text| !text.is_empty());
        let id = folder.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let kind = get("type").unwrap_or("scene").to_lowercase();
        let tags = project["tags"].as_array().into_iter().flatten().filter_map(Value::as_str);
        Ok(Self {
            kind: Kind::Project,
            name: get("title").unwrap_or(&id).trim().into(),
            path: folder.into(),
            preview: inside(folder, get("preview").ok_or_else(|| failed(&"has no preview"))?)
                .ok_or_else(|| failed(&"has a bad preview"))?,
            added: added(&path),
            tags: tidy(tags.chain(get("type")).chain(get("contentrating"))),
            project: Some(Project { kind, file: get("file").unwrap_or_default().into() }),
            id,
        })
    }

    /// Drawn by Wallpaper Engine, and neither a video nor a web page.
    pub fn is_scene(&self) -> bool {
        self.project.as_ref().is_some_and(|project| project.kind == "scene")
    }

    /// Where the workshop has it.
    pub fn page(&self) -> Option<String> {
        let is_known = !self.id.is_empty() && self.id.bytes().all(|byte| byte.is_ascii_digit());
        (self.kind == Kind::Project && is_known)
            .then(|| format!("https://steamcommunity.com/sharedfiles/filedetails/?id={}", self.id))
    }

    pub fn can_be_deleted(&self) -> bool {
        self.kind != Kind::Shader && !self.is_from_steam()
    }

    /// Whether Steam put it there, and would do so again.
    pub fn is_from_steam(&self) -> bool {
        // Other folders only have copies.
        let mut parents = self.path.ancestors().skip(1).filter_map(Path::file_name);
        self.kind == Kind::Project
            && parents.any(|name| name == "workshop")
            && !self.path.starts_with(crate::paths::downloads())
    }

    /// What it is remembered by. Workshop items can come from several folders.
    pub fn key(&self) -> String {
        match self.kind {
            Kind::Project => self.id.clone(),
            _ => self.path.to_string_lossy().into_owned(),
        }
    }

    /// What the daemon can show for this. That does not include web pages.
    pub fn source(&self) -> Option<Source> {
        let path = |path: &Path| path.to_string_lossy().into_owned();
        match self.kind {
            Kind::Image => Some(Source::Image { path: path(&self.path) }),
            Kind::Video => Some(Source::Video { path: path(&self.path) }),
            Kind::Shader => Some(Source::Shader { path: path(&self.path) }),
            Kind::Project => {
                let project = self.project.as_ref()?;
                match project.kind.as_str() {
                    "scene" => {
                        let properties = Properties::new();
                        Some(Source::Scene { path: path(&self.path), properties })
                    }
                    "video" => {
                        Some(Source::Video { path: path(&inside(&self.path, &project.file)?) })
                    }
                    _ => None,
                }
            }
        }
    }

    /// The same, with what was changed about a scene.
    pub fn source_with(&self, changes: &Properties) -> Option<Source> {
        let mut source = self.source();
        if let Some(Source::Scene { properties, .. }) = &mut source {
            properties.clone_from(changes);
        }
        source
    }

    /// How the Electron app remembers what is on an output.
    pub fn to_saved(&self, outputs: &[String], scaling: Scaling) -> Value {
        let monitors: Vec<_> =
            outputs.iter().map(|id| json!({ "id": id, "scalingMethod": scaling.name() })).collect();
        json!({
            "type": self.kind.name(),
            "id": self.id,
            "name": self.name,
            "applyPath": self.path,
            "monitors": monitors,
        })
    }

    /// What templates can use.
    pub fn details(&self) -> Vec<(&'static str, String)> {
        // Plain files have always printed this for them.
        let missing = || "undefined".to_string();
        let project = self.project.as_ref();
        let path = self.path.to_string_lossy().into_owned();
        vec![
            ("id", crate::theme::template::sanitize(&self.id)),
            ("name", crate::theme::template::sanitize(&self.name)),
            ("type", self.kind.name().into()),
            ("path", path.clone()),
            ("applyPath", path),
            ("previewPath", self.preview.to_string_lossy().into_owned()),
            ("sceneFile", project.map_or_else(missing, |p| p.file.clone())),
            ("sceneType", project.map_or_else(missing, |p| p.kind.clone())),
            ("workshopId", project.map_or_else(missing, |_| self.id.clone())),
        ]
    }
}

/// Everybody writes them a bit differently, such as `scene` and `Scene`.
fn tidy<'a>(tags: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut tidy: Vec<String> = Vec::new();
    for tag in tags.map(crate::ui::style::title).filter(|tag| !tag.is_empty()) {
        if !tidy.iter().any(|known| known.eq_ignore_ascii_case(&tag)) {
            tidy.push(tag);
        }
    }
    tidy
}

/// Splits the name of a file that was downloaded from one of the sites into its title,
/// which can be empty, and what tells it apart from all others.
pub fn download_tag(stem: &str) -> Option<(&str, &str)> {
    let (title, tag) = match stem.strip_suffix(')').and_then(|stem| stem.rsplit_once(" (")) {
        Some(parts) => parts,
        None => ("", stem),
    };
    let (site, id) = tag.split_once('-')?;
    let known = ["pexels", "pixabay", "unsplash", "wallhaven"].contains(&site) && !id.is_empty();
    known.then_some((title, tag))
}

/// Joins a path from a downloaded file, unless that would leave the folder.
fn inside(folder: &Path, file: &str) -> Option<PathBuf> {
    let file = Path::new(file);
    let normal = file.components().all(|part| matches!(part, std::path::Component::Normal(_)));
    (normal && !file.as_os_str().is_empty()).then(|| folder.join(file))
}

fn extension(path: &Path) -> String {
    path.extension().map_or_else(String::new, |e| e.to_string_lossy().to_lowercase())
}

/// When a file came here, as far as that is known.
fn added(path: &Path) -> u64 {
    let Ok(metadata) = fs::metadata(path) else { return 0 };
    metadata
        .created()
        .or_else(|_| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_secs())
}

#[derive(Debug, Default)]
pub struct Found {
    pub wallpapers: Vec<Arc<Wallpaper>>,
    /// Folders and projects that could not be read.
    pub problems: Vec<String>,
}

/// Where Steam and this program put what comes from the workshop, if it is there.
pub fn workshop_folders(steam: &crate::steam_here::Steam) -> Vec<PathBuf> {
    let own = crate::paths::downloads().join("steamapps/workshop/content").join(crate::api::APP_ID);
    let own = Some(own).filter(|folder| folder.is_dir());
    own.into_iter().chain(steam.workshop.iter().cloned()).collect()
}

/// Searches the folders for one kind of wallpaper. Those from the workshop are in
/// folders of their own as well.
pub fn scan(kind: Kind, sources: &Sources, workshop: &[PathBuf]) -> Found {
    let mut found = Found::default();
    match kind {
        Kind::Image => scan_files(&sources.image_folders, IMAGE_EXTENSIONS, &mut found),
        Kind::Video => scan_files(&sources.video_folders, VIDEO_EXTENSIONS, &mut found),
        Kind::Project => {
            let folders = sources.wallpaper_engine_folders.iter().map(|f| expand_home(f));
            // The same folder can have several names, because Steam likes links.
            let mut seen = Vec::new();
            for folder in folders.chain(workshop.iter().cloned()) {
                let real = folder.canonicalize().unwrap_or_else(|_| folder.clone());
                if !seen.contains(&real) {
                    scan_projects(&folder, &mut found);
                    seen.push(real);
                }
            }
        }
        Kind::Shader => {
            found.wallpapers = ["aurora", "silk", "starfield"]
                .map(|name| Arc::new(Wallpaper::from_shader(name)))
                .into();
        }
    }
    found
}

/// People type `~` in the settings, although only shells know what it means.
pub fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix('~'), dirs::home_dir()) {
        (Some(""), Some(home)) => home,
        (Some(rest), Some(home)) if rest.starts_with(['/', '\\']) => home.join(&rest[1..]),
        _ => path.into(),
    }
}

/// The other way around, for people to read.
pub fn short_path(path: &Path) -> String {
    let inside = dirs::home_dir().and_then(|home| Some(path.strip_prefix(home).ok()?.to_owned()));
    match inside {
        Some(rest) if !cfg!(windows) => Path::new("~").join(rest).display().to_string(),
        _ => path.display().to_string(),
    }
}

fn scan_files(folders: &[String], extensions: &[&str], found: &mut Found) {
    let mut paths = Vec::new();
    for folder in folders {
        visit(&expand_home(folder), extensions, 0, &mut paths, &mut found.problems);
    }
    // Folders can be inside of each other.
    paths.sort_unstable();
    paths.dedup();
    found.wallpapers.extend(paths.iter().map(|path| Arc::new(Wallpaper::from_file(path))));
}

fn visit(
    folder: &Path,
    extensions: &[&str],
    depth: u32,
    paths: &mut Vec<PathBuf>,
    problems: &mut Vec<String>,
) {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => return problems.push(format!("{}: {error}", folder.display())),
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.is_dir() {
            // Links can form loops, so do not follow them forever.
            if depth < 12 {
                visit(&path, extensions, depth + 1, paths, problems);
            }
        } else if extensions.contains(&extension(&path).as_str()) {
            paths.push(path);
        }
    }
}

fn scan_projects(folder: &Path, found: &mut Found) {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => return found.problems.push(format!("{}: {error}", folder.display())),
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if !path.join("project.json").is_file() {
            continue;
        }
        match Wallpaper::from_project(&path) {
            Ok(wallpaper) => found.wallpapers.push(Arc::new(wallpaper)),
            Err(problem) => found.problems.push(problem),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sorting {
    #[default]
    Name,
    Newest,
    Oldest,
}

impl Sorting {
    pub const ALL: [Self; 3] = [Self::Name, Self::Newest, Self::Oldest];

    pub fn title(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Newest => "Newest first",
            Self::Oldest => "Oldest first",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Filter {
    pub text: String,
    pub tags: Vec<String>,
    pub match_all: bool,
    pub sorting: Sorting,
}

impl Filter {
    pub fn apply(&self, wallpapers: &[Arc<Wallpaper>]) -> Vec<Arc<Wallpaper>> {
        let words: Vec<_> = self.text.split_whitespace().map(str::to_lowercase).collect();
        let mut result: Vec<_> = wallpapers
            .iter()
            .filter(|wallpaper| {
                let name = wallpaper.name.to_lowercase();
                let has = |tag: &String| wallpaper.tags.contains(tag);
                words.iter().all(|word| name.contains(word.as_str()))
                    && (self.tags.is_empty()
                        || if self.match_all {
                            self.tags.iter().all(has)
                        } else {
                            self.tags.iter().any(has)
                        })
            })
            .cloned()
            .collect();
        let by_name = |a: &Arc<Wallpaper>, b: &Arc<Wallpaper>| {
            natural(&a.name, &b.name).then_with(|| a.path.cmp(&b.path))
        };
        match self.sorting {
            Sorting::Name => result.sort_by(by_name),
            Sorting::Newest => result.sort_by(|a, b| b.added.cmp(&a.added).then(by_name(a, b))),
            Sorting::Oldest => result.sort_by(|a, b| a.added.cmp(&b.added).then(by_name(a, b))),
        }
        result
    }
}

/// Moves files to where the system keeps what was deleted.
pub fn delete(paths: &[PathBuf]) -> Result<(), String> {
    #[allow(unused_mut)]
    let mut trash = trash::TrashContext::new();
    #[cfg(target_os = "macos")]
    {
        // The other way asks for permission to control the Finder.
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        trash.set_delete_method(DeleteMethod::NsFileManager);
    }
    trash.delete_all(paths).map_err(|e| format!("Could not move it to the trash: {e}"))
}

/// Orders `2` before `10`, and ignores case.
fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
        let mut digits = String::new();
        while let Some(digit) = chars.next_if(char::is_ascii_digit) {
            if digit != '0' || !digits.is_empty() {
                digits.push(digit);
            }
        }
        digits
    };
    loop {
        let order = match (a.peek(), b.peek()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (x, y) = (number(&mut a), number(&mut b));
                x.len().cmp(&y.len()).then(x.cmp(&y))
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                a.next();
                b.next();
                order
            }
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("walltone-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn tags_only_come_once() {
        let tags = ["scene", "Anime", "Scene", "", "Sci-Fi", "anime"];
        assert_eq!(tidy(tags.into_iter()), ["Scene", "Anime", "Sci-Fi"]);
    }

    #[test]
    fn files_are_found_once() {
        let root = folder("files");
        fs::create_dir_all(root.join("sub")).unwrap();
        for name in ["10.png", "9.JPG", "clip.mp4", "notes.txt", "sub/a.webp"] {
            fs::write(root.join(name), "").unwrap();
        }
        let text = |path: &Path| path.to_str().unwrap().to_string();
        let sources = Sources {
            image_folders: vec![text(&root), text(&root.join("sub")), "/does/not/exist".into()],
            ..Sources::default()
        };
        let found = scan(Kind::Image, &sources, &[]);
        assert_eq!(found.problems.len(), 1);
        let names = |filter: Filter| {
            filter.apply(&found.wallpapers).iter().map(|w| w.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(Filter::default()), ["9", "10", "a"]);
        assert_eq!(names(Filter { text: " 1 ".into(), ..Filter::default() }), ["10"]);
        assert_eq!(scan(Kind::Video, &sources, &[]).wallpapers.len(), 0);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn projects() {
        let root = folder("projects");
        let add = |id: &str, json: &str| {
            fs::create_dir_all(root.join(id)).unwrap();
            fs::write(root.join(id).join("project.json"), json).unwrap();
        };
        add(
            "1",
            r#"{"title":"Rain","type":"Scene","file":"scene.json","preview":"p.jpg","tags":["Nature"],"contentrating":"Everyone"}"#,
        );
        add("2", "\u{feff}{\"title\":\"Clip\",\"type\":\"video\",\"file\":\"a.mp4\",\"preview\":\"p.gif\"}");
        add("3", "broken");
        add("4", r#"{"title":"Sly","type":"video","file":"../../secret.mp4","preview":"p.gif"}"#);
        add("5", r#"{"title":"Sly","type":"scene","file":"scene.json","preview":"/etc/passwd"}"#);
        fs::create_dir_all(root.join("empty")).unwrap();
        let sources = Sources {
            wallpaper_engine_folders: vec![root.to_str().unwrap().into()],
            ..Sources::default()
        };
        // Found by itself and chosen by hand, which must not show everything twice.
        let found = scan(Kind::Project, &sources, &[root.join("empty/..")]);
        assert_eq!(found.problems.len(), 2, "{:?}", found.problems);
        let get = |id: &str| found.wallpapers.iter().find(|w| w.id == id).unwrap();
        assert_eq!(get("1").tags, ["Nature", "Scene", "Everyone"]);
        let (path, properties) =
            (get("1").path.to_str().unwrap().to_string(), [("a".into(), "1".into())].into());
        let scene = get("1").source_with(&properties);
        assert_eq!(scene, Some(Source::Scene { path, properties }));
        let clip = root.join("2").join("a.mp4").to_str().unwrap().to_string();
        assert_eq!(get("2").source(), Some(Source::Video { path: clip }));
        assert_eq!(get("4").source(), None);

        let tagged = Filter { tags: vec!["Nature".into(), "Video".into()], ..Filter::default() };
        assert_eq!(tagged.apply(&found.wallpapers).len(), 3);
        assert_eq!(Filter { match_all: true, ..tagged }.apply(&found.wallpapers).len(), 0);

        let detail = |w: &Wallpaper, key: &str| {
            w.details().into_iter().find(|(name, _)| *name == key).unwrap().1
        };
        assert_eq!(detail(get("1"), "workshopId"), "1");
        assert_eq!(detail(get("1"), "sceneType"), "scene");
        assert_eq!(
            detail(&Wallpaper::from_file(Path::new("/a/B c.png")), "sceneFile"),
            "undefined"
        );
        assert_eq!(detail(&Wallpaper::from_file(Path::new("/a/B c.png")), "name"), "bc");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn downloads_have_readable_names() {
        let name = |file: &str| Wallpaper::from_file(Path::new(file)).name;
        assert_eq!(name("/a/Misty forest (pexels-123).jpg"), "Misty forest");
        assert_eq!(name("/a/wallhaven-8oxq2k.jpg"), "wallhaven-8oxq2k");
        assert_eq!(name("/a/Holiday (2024-07).jpg"), "Holiday (2024-07)");
        let tag = |stem| download_tag(stem).map(|(_, tag)| tag);
        assert_eq!(tag("Misty forest (pexels-123)"), Some("pexels-123"));
        assert_eq!(tag("wallhaven-8oxq2k"), Some("wallhaven-8oxq2k"));
        assert_eq!(tag("Holiday"), None);
    }

    #[test]
    fn natural_order() {
        let mut names = ["b", "a10", "A2", "a02b", "", "a"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["", "a", "A2", "a02b", "a10", "b"]);
    }
}

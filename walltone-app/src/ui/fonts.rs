//! The font of the system, icons, and fonts for scripts that those lack. The
//! latter are large, so they are only loaded once a wallpaper with such a name
//! turns up.

use egui::{Context, FontData, FontDefinitions, FontFamily};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;

const REGULAR: &[u8] = include_bytes!("../../assets/fonts/Geist-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../../assets/fonts/Geist-SemiBold.ttf");
const ICONS: &[u8] = include_bytes!("../../assets/fonts/icons.ttf");

/// The regular and the bold one.
pub type System = Option<[FontData; 2]>;

pub struct Fonts {
    system: System,
    looked: bool,
}

/// Looks for the font that other programs use, in the background.
pub type Search = JoinHandle<System>;

/// Takes a moment, so start early.
pub fn find_system() -> Search {
    std::thread::spawn(system)
}

/// Chinese, Japanese and Korean, for the most part.
fn needs_more(text: &str) -> bool {
    text.chars()
        .any(|c| ('\u{2e80}'..='\u{d7ff}').contains(&c) || ('\u{f900}'..='\u{ffef}').contains(&c))
}

impl Fonts {
    pub fn new(context: &Context, system: Option<Search>) -> Self {
        let system = system.and_then(|search| search.join().ok()).flatten();
        context.set_fonts(definitions(system.as_ref(), None));
        Self { system, looked: false }
    }

    pub fn check<'a>(&mut self, context: &Context, names: impl IntoIterator<Item = &'a str>) {
        if self.looked || !names.into_iter().any(needs_more) {
            return;
        }
        self.looked = true;
        let (context, system) = (context.clone(), self.system.clone());
        std::thread::spawn(move || {
            let Some((path, index)) = find() else { return };
            let Some(more) = load(&path, index) else { return };
            context.set_fonts(definitions(system.as_ref(), Some(more)));
            context.request_repaint();
        });
    }
}

fn definitions(system: Option<&[FontData; 2]>, more: Option<FontData>) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let mut fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut add = |name: &str, data: FontData| {
        fonts.font_data.insert(name.into(), Arc::new(data));
    };
    add("icons", FontData::from_static(ICONS));
    add("geist", FontData::from_static(REGULAR));
    add("geist-bold", FontData::from_static(BOLD));
    fallback.insert(0, "icons".into());
    if let Some(more) = more {
        add("more", more);
        fallback.push("more".into());
    }
    let mut regular = vec!["geist".to_string()];
    let mut bold = vec!["geist-bold".to_string()];
    if let Some([system, system_bold]) = system {
        add("system", system.clone());
        add("system-bold", system_bold.clone());
        regular.insert(0, "system".into());
        bold.insert(0, "system-bold".into());
    }
    regular.extend(fallback.iter().cloned());
    bold.extend(fallback.iter().cloned());
    fonts.families.insert(FontFamily::Proportional, regular);
    fonts.families.insert(FontFamily::Name("bold".into()), bold);
    // Alone, so that their place does not depend on the font next to them.
    fonts.families.insert(FontFamily::Name("icons".into()), vec!["icons".into()]);
    fonts.families.entry(FontFamily::Monospace).or_default().extend(fallback);
    fonts
}

/// Fonts can be huge, but only a few of their characters are ever looked at. So
/// they stay on the disk, from where the system reads what is needed.
fn load(path: &Path, index: u32) -> Option<FontData> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: only wrong if somebody rewrites the file in place. Package
    // managers put a new one there instead.
    let bytes: &'static [u8] = Box::leak(Box::new(unsafe { memmap2::Mmap::map(&file) }.ok()?));
    // egui stops the program if it cannot make sense of a font.
    ab_glyph::FontRef::try_from_slice_and_index(bytes, index).ok()?;
    Some(FontData { index, ..FontData::from_static(bytes) })
}

/// The same as web pages and the Electron app get.
#[cfg(all(unix, not(target_os = "macos")))]
fn system() -> System {
    let ask = |pattern: &str| {
        let output = std::process::Command::new("fc-match")
            .args(["--format", "%{index}\t%{file}", pattern])
            .output()
            .ok()?;
        let text = String::from_utf8(output.stdout).ok()?;
        let (index, path) = text.split_once('\t')?;
        load(Path::new(path), index.parse::<u32>().ok()? & 0xffff)
    };
    let regular = ask("sans-serif")?;
    let bold = ask("sans-serif:bold").unwrap_or_else(|| regular.clone());
    Some([regular, bold])
}

/// Their own fonts are not allowed to be used like this, or look out of place.
#[cfg(not(all(unix, not(target_os = "macos"))))]
fn system() -> System {
    None
}

/// Asks fontconfig what has these characters. Its idea of the best font is of
/// no use, because that follows the user's favourite one, whatever it lacks.
#[cfg(all(unix, not(target_os = "macos")))]
fn find() -> Option<(PathBuf, u32)> {
    // All three scripts, Chinese and Japanese, or at least Chinese.
    [":charset=96e8 3042 ac00", ":charset=96e8 3042", ":charset=96e8"].iter().find_map(|wanted| {
        let output = std::process::Command::new("fc-list")
            .args(["--format", "%{index}\t%{file}\n", wanted])
            .output()
            .ok()?;
        let list = String::from_utf8(output.stdout).ok()?;
        let fonts = list.lines().filter_map(|line| line.split_once('\t'));
        let (index, path) = fonts.max_by_key(|(_, path)| score(path))?;
        // The upper half selects a variant of variable fonts.
        Some((PathBuf::from(path), index.parse::<u32>().ok()? & 0xffff))
    })
}

/// Prefers what looks at home in an interface.
#[cfg(all(unix, not(target_os = "macos")))]
fn score(path: &str) -> u32 {
    let name = path.rsplit('/').next().unwrap_or(path);
    let points = [
        (name.contains("Sans") || name.contains("Gothic"), 4),
        (!name.contains("Mono") && !name.contains("Serif"), 2),
        (name.contains("Regular") || name.contains("VF") || name.contains("Variable"), 1),
    ];
    points.iter().filter(|(applies, _)| *applies).map(|(_, points)| points).sum()
}

#[cfg(windows)]
fn find() -> Option<(PathBuf, u32)> {
    let fonts = PathBuf::from(std::env::var_os("WINDIR")?).join("Fonts");
    let known = ["msyh.ttc", "YuGothM.ttc", "msgothic.ttc", "malgun.ttf"];
    known.iter().map(|name| fonts.join(name)).find(|path| path.is_file()).map(|path| (path, 0))
}

#[cfg(target_os = "macos")]
fn find() -> Option<(PathBuf, u32)> {
    [
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|path| path.is_file())
    .map(|path| (path, 0))
}

#[cfg(test)]
mod tests {
    #[test]
    fn built_in_fonts_are_fine() {
        for font in [super::REGULAR, super::BOLD, super::ICONS] {
            assert!(ab_glyph::FontRef::try_from_slice(font).is_ok());
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn plain_fonts_are_preferred() {
        let fonts = ["/a/NotoSansMonoCJK-VF.ttc", "/a/NotoSansCJK-VF.ttc", "/Sans/Maple-Bold.ttf"];
        assert_eq!(fonts.iter().max_by_key(|font| super::score(font)), Some(&fonts[1]));
    }

    #[test]
    fn scripts() {
        assert!(super::needs_more("雨の日"));
        assert!(super::needs_more("비"));
        assert!(!super::needs_more("Räin Дождь ✔ 🖼"));
    }
}

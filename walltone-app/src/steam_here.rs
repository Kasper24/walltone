//! Steam on this computer, and what it has of Wallpaper Engine.

use crate::api::APP_ID;
use crate::settings::Settings;
use std::fs;
use std::path::{Path, PathBuf};

/// What there is of it. All of it is empty without Steam.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Steam {
    /// Folders with games, the one of Steam itself first.
    pub libraries: Vec<PathBuf>,
    /// Folders with subscribed wallpapers.
    pub workshop: Vec<PathBuf>,
    /// Wallpaper Engine itself.
    pub engine: Option<PathBuf>,
}

impl Steam {
    /// Looks in the usual places, and in one that somebody has picked.
    pub fn find(picked: &str) -> Self {
        let picked = crate::library::expand_home(picked.trim());
        let picked = (!picked.as_os_str().is_empty()).then_some(picked);
        Self::from_places(picked.into_iter().chain(places()))
    }

    fn from_places(places: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut steam = Self::default();
        let mut seen = Vec::new();
        let mut add = |library: PathBuf| {
            // The same folder can have several names, because Steam likes links.
            let real = library.canonicalize().unwrap_or_else(|_| library.clone());
            if library.join("steamapps").is_dir() && !seen.contains(&real) {
                seen.push(real);
                steam.libraries.push(library);
            }
        };
        for place in places {
            // There can be more on other disks.
            let list = ["steamapps/libraryfolders.vdf", "config/libraryfolders.vdf"]
                .iter()
                .find_map(|list| fs::read_to_string(place.join(list)).ok());
            add(place);
            in_list(&list.unwrap_or_default()).into_iter().for_each(&mut add);
        }
        for library in &steam.libraries {
            let workshop = library.join("steamapps/workshop/content").join(APP_ID);
            if workshop.is_dir() {
                steam.workshop.push(workshop);
            }
            let engine = library.join("steamapps/common/wallpaper_engine");
            if steam.engine.is_none() && engine.join("assets").is_dir() {
                steam.engine = Some(engine);
            }
        }
        steam
    }

    pub fn is_here(&self) -> bool {
        !self.libraries.is_empty()
    }

    /// Files that all scenes share.
    pub fn assets(&self) -> Option<PathBuf> {
        self.engine.as_ref().map(|engine| engine.join("assets"))
    }
}

/// The files that all scenes share: those picked in the settings, or else what Steam has.
pub fn assets(settings: &Settings, steam: impl FnOnce() -> Option<Steam>) -> Option<PathBuf> {
    let picked = settings.wallpaper_sources.wallpaper_engine_assets_folder.trim();
    let picked = crate::library::expand_home(picked);
    if picked.is_dir() {
        return Some(picked);
    }
    steam()?.assets()
}

/// The folder of Steam that somebody meant when they picked something in it.
pub fn around(picked: &Path) -> Option<PathBuf> {
    let has_games = |folder: &&Path| folder.join("steamapps").is_dir();
    let inside = ["Steam", ".local/share/Steam", "root"].map(|name| picked.join(name));
    let above = picked.ancestors().find(has_games).map(Path::to_path_buf);
    above.or_else(|| inside.into_iter().find(|folder| has_games(&folder.as_path())))
}

fn places() -> Vec<PathBuf> {
    let mut places = Vec::new();
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        for (root, key, value) in [
            (HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
            (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
            (HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
        ] {
            let key = winreg::RegKey::predef(root).open_subkey(key);
            // It is written with slashes there.
            let path = key.and_then(|key| key.get_value::<String, _>(value));
            places.extend(path.map(|path| PathBuf::from(path.replace('/', "\\"))));
        }
        let programs = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
        places.extend(programs.map(|programs| programs.join("Steam")));
    }
    // On macOS it is in there as well.
    places.extend(dirs::data_dir().map(|data| data.join("Steam")));
    #[cfg(target_os = "linux")]
    if let Some(home) = dirs::home_dir() {
        for place in [
            ".local/share/Steam",
            // Debian and Ubuntu
            ".steam/debian-installation",
            // Flatpak
            ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            ".var/app/com.valvesoftware.Steam/data/Steam",
            // Snap
            "snap/steam/common/.local/share/Steam",
            // Links that Steam makes to wherever else it is.
            ".steam/root",
            ".steam/steam",
        ] {
            places.push(home.join(place));
        }
    }
    places
}

/// The folders in Steam's list of them, which has a line `"path" "/a/b"` for each.
/// Before 2021 it was `"1" "/a/b"`.
fn in_list(list: &str) -> Vec<PathBuf> {
    let path = |line: &str| {
        let (key, path) = line.trim().strip_prefix('"')?.split_once('"')?;
        let path = path.trim().strip_prefix('"')?.strip_suffix('"')?.replace("\\\\", "\\");
        let is_old = key.parse::<u32>().is_ok() && Path::new(&path).is_absolute();
        (key == "path" || is_old).then(|| path.into())
    };
    list.lines().filter_map(path).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_knows_its_folders() {
        let list = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"/home/a/Steam\"\n\t\t\"label\"\t\t\"\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"431960\"\t\t\"12345\"\n\t\t}\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\Games\"\n\t}\n}";
        assert_eq!(in_list(list), [Path::new("/home/a/Steam"), Path::new("D:\\Games")]);
        assert!(in_list("broken \"path").is_empty());
        if cfg!(unix) {
            assert_eq!(
                in_list("\"TimeNextStatsReport\" \"15\"\n\"1\" \"/games\""),
                [Path::new("/games")]
            );
        }
    }

    #[test]
    fn everything_is_found() {
        let root = std::env::temp_dir().join(format!("walltone-steam-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (steam, games) = (root.join("Steam"), root.join("games"));
        assert_eq!(Steam::from_places([steam.clone()]), Steam::default());
        fs::create_dir_all(steam.join("steamapps")).unwrap();
        let assets = games.join("steamapps/common/wallpaper_engine/assets");
        let workshop = games.join("steamapps/workshop/content").join(APP_ID);
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&workshop).unwrap();
        let text = games.to_str().unwrap().replace('\\', "\\\\");
        fs::write(steam.join("steamapps/libraryfolders.vdf"), format!("\"path\" \"{text}\""))
            .unwrap();

        // Twice the same one, and one that is not there.
        let found = Steam::from_places([steam.clone(), root.join("none"), steam.clone()]);
        assert_eq!(found.libraries, [steam.clone(), games.clone()]);
        assert_eq!(found.workshop, std::slice::from_ref(&workshop));
        assert_eq!(found.assets(), Some(assets.clone()));

        assert_eq!(around(&workshop).as_ref(), Some(&games));
        assert_eq!(around(&games.join("steamapps")).as_ref(), Some(&games));
        assert_eq!(around(&root).as_ref(), Some(&steam));
        assert_eq!(around(Path::new("/")), None);
        fs::remove_dir_all(&root).unwrap();
    }
}

//! Wallpaper Engine's part of the Steam Workshop.

use super::{list, text, usable, Call, Filter, Input, Item, Kind, Page, Query};
use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Wallpaper Engine itself.
pub const APP_ID: &str = "431960";
const PER_PAGE: u64 = 100;

pub const FILTERS: &[Filter] = &[
    Filter {
        key: "query_type",
        title: "Sort by",
        input: Input::Order(&[
            ("3", "Trend"),
            ("0", "Votes"),
            ("1", "Date"),
            ("9", "Subscriptions"),
        ]),
    },
    Filter {
        key: "types",
        title: "Types",
        input: Input::Many(&["Scene", "Video", "Web", "Application"]),
    },
    Filter {
        key: "ages",
        title: "Age",
        input: Input::Many(&["Everyone", "Questionable", "Mature"]),
    },
    Filter {
        key: "genres",
        title: "Genres",
        input: Input::Many(&[
            "Abstract",
            "Animal",
            "Anime",
            "Cartoon",
            "CGI",
            "Cyberpunk",
            "Fantasy",
            "Game",
            "Girls",
            "Guys",
            "Landscape",
            "Medieval",
            "Memes",
            "MMD",
            "Music",
            "Nature",
            "Pixel art",
            "Relaxing",
            "Retro",
            "Sci-Fi",
            "Sports",
            "Technology",
            "Television",
            "Vehicle",
            "Unspecified",
        ]),
    },
    Filter {
        key: "resolutions",
        title: "Resolutions",
        input: Input::Many(&[
            "Standard Definition",
            "1280 x 720",
            "1366 x 768",
            "1920 x 1080",
            "2560 x 1440",
            "3840 x 2160",
            "Ultrawide Standard Definition",
            "Ultrawide 2560 x 1080",
            "Ultrawide 3440 x 1440",
            "Dual Standard Definition",
            "Dual 3840 x 1080",
            "Dual 5120 x 1440",
            "Dual 3840 x 2160",
            "Triple Standard Definition",
            "Triple 4096 x 768",
            "Triple 5760 x 1080",
            "Triple 7680 x 1440",
            "Triple 11520 x 2160",
            "Portrait Standard Definition",
            "Portrait 720 x 1280",
            "Portrait 1080 x 1920",
            "Portrait 1440 x 2560",
            "Portrait 2160 x 3840",
            "Other resolution",
            "Dynamic resolution",
        ]),
    },
    Filter {
        key: "categories",
        title: "Categories",
        input: Input::Many(&["Wallpaper", "Preset", "Asset"]),
    },
    Filter {
        key: "asset_types",
        title: "Asset types",
        input: Input::Many(&[
            "Particle",
            "Image",
            "Sound",
            "Model",
            "Text",
            "Sprite",
            "Fullscreen",
            "Composite",
            "Script",
            "Effect",
        ]),
    },
    Filter {
        key: "asset_genres",
        title: "Asset genres",
        input: Input::Many(&[
            "Audio Visualizer",
            "Background",
            "Character",
            "Clock",
            "Fire",
            "Interactive",
            "Magic",
            "Post Processing",
            "Smoke",
            "Space",
        ]),
    },
    Filter {
        key: "script_types",
        title: "Script types",
        input: Input::Many(&[
            "Boolean",
            "Number",
            "Vec2",
            "Vec3",
            "Vec4",
            "String",
            "No Animation",
            "Oversized",
        ]),
    },
    Filter {
        key: "miscellaneous",
        title: "Miscellaneous",
        input: Input::Many(&[
            "Approved",
            "Audio responsive",
            "Customizable",
            "Puppet Warp",
            "HDR",
            "Video Texture",
            "Asset Pack",
            "Media Integration",
            "3D",
        ]),
    },
    Filter { key: "match_all_tags", title: "Match all of them", input: Input::Switch },
];

pub fn call(query: &Query, key: &str) -> Call {
    let mut call = Call::new("https://api.steampowered.com/IPublishedFileService/QueryFiles/v1")
        .with("key", key)
        .with("creator_appid", APP_ID)
        .with("appid", APP_ID)
        .with("page", query.page)
        .with("numperpage", PER_PAGE)
        .with("format", "json")
        .with("return_tags", true)
        .with("return_previews", true)
        .with("return_short_description", true)
        .with("query_type", query.one("query_type").unwrap_or("3"))
        .with("match_all_tags", query.one("match_all_tags").unwrap_or("false"));
    if !query.text.trim().is_empty() {
        call = call.with("search_text", query.text.trim());
    }
    let tags = FILTERS
        .iter()
        .filter(|filter| matches!(filter.input, Input::Many(_)))
        .flat_map(|filter| query.many(filter.key));
    for (index, tag) in tags.enumerate() {
        call = call.with(&format!("requiredtags[{index}]"), tag);
    }
    call
}

pub fn parse(query: &Query, body: &Value) -> Page {
    let response = &body["response"];
    let total = response["total"].as_u64().unwrap_or(0);
    let items = usable(list(&response["publishedfiledetails"]).map(|file| {
        let id = text(&file["publishedfileid"]);
        let page = format!("https://steamcommunity.com/sharedfiles/filedetails/?id={id}");
        Item {
            name: text(&file["title"]),
            kind: Kind::Workshop,
            thumbnail: text(&file["preview_url"]),
            download: page.clone(),
            page,
            size: None,
            author: None,
            tags: list(&file["tags"])
                .map(|tag| text(&tag["tag"]))
                .filter(|t| !t.is_empty())
                .collect(),
            id,
        }
    }));
    Page { next: query.next(total, PER_PAGE), items, total }
}

#[derive(Clone, Default)]
pub struct Login {
    pub username: String,
    /// Not needed if steamcmd remembers this account.
    pub password: String,
    pub guard: String,
}

/// Uses `steamcmd` to download a wallpaper, and returns its folder.
pub fn download(id: &str, login: &Login, folder: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(folder)
        .map_err(|e| format!("Could not create {}: {e}", folder.display()))?;
    let commands = script(id, login, folder)?;
    // Everybody can see the arguments of a program, so the password goes
    // through a file that only this user can read.
    let path = folder.join(format!("steamcmd-{}.txt", std::process::id()));
    let result = write_private(&path, &commands)
        .map_err(|e| format!("Could not write {}: {e}", path.display()))
        .and_then(|()| run(&path));
    let _ = fs::remove_file(&path);

    let target = folder.join("steamapps/workshop/content").join(APP_ID).join(id);
    if target.join("project.json").is_file() {
        return Ok(target);
    }
    Err(match result? {
        Some(line) => format!("steamcmd could not download it: {line}"),
        None => "steamcmd did not download it. Does this account own Wallpaper Engine?".into(),
    })
}

fn script(id: &str, login: &Login, folder: &Path) -> Result<String, String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("\"{id}\" is not a workshop id."));
    }
    if login.username.trim().is_empty() {
        return Err("A Steam user name is needed.".into());
    }
    let folder = folder.to_string_lossy();
    let mut words = vec!["login", login.username.trim()];
    // The code only makes sense after a password.
    if !login.password.is_empty() {
        words.push(&login.password);
        if !login.guard.trim().is_empty() {
            words.push(login.guard.trim());
        }
    }
    // steamcmd has no way to write these inside of quotes.
    if words.iter().chain([&&*folder]).any(|word| word.contains(['"', '\n', '\r'])) {
        return Err("steamcmd cannot handle quotes in names and passwords.".into());
    }
    let quoted = |word: &&str| format!("\"{word}\"");
    let login = words[1..].iter().map(quoted).collect::<Vec<_>>().join(" ");
    Ok(format!(
        "@ShutdownOnFailedCommand 1\n@NoPromptForPassword 1\nforce_install_dir \"{folder}\"\n\
         login {login}\nworkshop_download_item {APP_ID} {id}\nquit\n"
    ))
}

fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    // Permissions only apply to files that do not exist yet.
    let _ = fs::remove_file(path);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(contents.as_bytes())
}

/// Returns the last complaint.
fn run(script: &Path) -> Result<Option<String>, String> {
    let mut command = Command::new("steamcmd");
    crate::thumbnails::hide_window(&mut command);
    let mut child = command
        .arg("+runscript")
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                "steamcmd is needed to download from the workshop, but is not installed.".into()
            }
            _ => format!("Could not start steamcmd: {e}"),
        })?;
    let mut complaint = None;
    if let Some(output) = child.stdout.take() {
        for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            if ["ERROR", "FAILED", "Invalid Password", "Steam Guard"]
                .iter()
                .any(|w| line.contains(w))
            {
                complaint = Some(line.to_string());
            }
        }
    }
    child.wait().map_err(|e| e.to_string())?;
    Ok(complaint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tags_are_numbered() {
        let mut query = Query { page: 1, ..Query::default() };
        query.chosen.insert("types", vec!["Scene".into()]);
        query.chosen.insert("genres", vec!["Anime".into(), "Nature".into()]);
        let request = call(&query, "secret");
        let tags: Vec<_> =
            request.parameters.iter().filter(|(key, _)| key.starts_with("requiredtags")).collect();
        assert_eq!(tags.len(), 3);
        assert_eq!(tags[2].0, "requiredtags[2]");
    }

    #[test]
    fn results() {
        let body = json!({ "response": { "total": 101, "publishedfiledetails": [
            { "publishedfileid": "123", "title": "Rain", "preview_url": "https://images.steamusercontent.com/1",
              "tags": [{ "tag": "Scene" }, { "tag": "Nature" }] },
            { "publishedfileid": "124", "result": 9 }
        ]}});
        let page = parse(&Query { page: 1, ..Query::default() }, &body);
        assert_eq!(page.next, Some(2));
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].tags, ["Scene", "Nature"]);
    }

    #[test]
    fn nothing_can_be_smuggled_into_the_script() {
        let folder = Path::new("/tmp/a b");
        let login = |username: &str, password: &str, guard: &str| Login {
            username: username.into(),
            password: password.into(),
            guard: guard.into(),
        };
        let ok = script("12", &login("me", "p w", "X1"), folder).unwrap();
        assert!(ok.contains("force_install_dir \"/tmp/a b\"\nlogin \"me\" \"p w\" \"X1\"\n"));
        let remembered = script("12", &login("me", "", "X1"), folder).unwrap();
        assert!(remembered.contains("login \"me\"\n"));
        assert!(script("12; quit", &login("me", "", ""), folder).is_err());
        assert!(script("12", &login("", "", ""), folder).is_err());
        assert!(script("12", &login("me", "a\nquit", ""), folder).is_err());
        assert!(script("12", &login("me", "a\"b", ""), folder).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_script_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("walltone-script-{}", std::process::id()));
        fs::write(&path, "older").unwrap();
        write_private(&path, "secret").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        fs::remove_file(&path).unwrap();
    }
}

//! Wallpaper Engine's part of the Steam Workshop.

use super::{list, text, usable, Call, Filter, Input, Item, Kind, Page, Problem, Query, Stop};
use serde_json::Value;
use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Mutex;
use std::time::Duration;

/// Wallpaper Engine itself.
pub const APP_ID: &str = "431960";
const PER_PAGE: u64 = 100;
/// How often to look how far a download is.
const TICK: Duration = Duration::from_millis(300);

/// How results are sorted while there are words to search for. By popularity,
/// what somebody is looking for could be anywhere.
const BEST_MATCH: &str = "12";

/// Every wallpaper has exactly one type, genre and size, so only one of each can be
/// chosen. All that is chosen has to be true, which is how Steam's own page does it.
pub const FILTERS: &[Filter] = &[
    Filter {
        key: "sorting",
        title: "Sort by",
        // The kind of query, and for trends over how many days.
        input: Input::Order(&[
            ("3/7", "Popular this week"),
            ("3/1", "Popular today"),
            (BEST_MATCH, "Best match"),
            ("9", "Most subscribed"),
            ("0", "Best rated"),
            ("1", "Newest"),
            ("21", "Recently updated"),
        ]),
    },
    Filter { key: "type", title: "Type", input: Input::One(&["Scene", "Video", "Web"]) },
    Filter {
        key: "genre",
        title: "Genre",
        // The common ones first.
        input: Input::One(&[
            "Anime",
            "Landscape",
            "Nature",
            "Game",
            "Cyberpunk",
            "Sci-Fi",
            "Fantasy",
            "Relaxing",
            "Abstract",
            "Pixel art",
            "Music",
            "Vehicle",
            "Animal",
            "Cartoon",
            "CGI",
            "Girls",
            "Guys",
            "Medieval",
            "Memes",
            "MMD",
            "Retro",
            "Sports",
            "Technology",
            "Television",
            "Unspecified",
        ]),
    },
    Filter {
        key: "resolution",
        title: "Made for",
        input: Input::One(&[
            "1920 x 1080",
            "2560 x 1440",
            "3840 x 2160",
            "Dynamic resolution",
            "Ultrawide 2560 x 1080",
            "Ultrawide 3440 x 1440",
            "Portrait 1080 x 1920",
            "Portrait 1440 x 2560",
            "Portrait 2160 x 3840",
            "Dual 3840 x 1080",
            "Dual 5120 x 1440",
            "Dual 7680 x 2160",
            "Triple 5760 x 1080",
            "Triple 7680 x 1440",
            "Triple 11520 x 2160",
        ]),
    },
    Filter {
        key: "features",
        title: "Features",
        input: Input::Many(&[
            "Approved",
            "Audio responsive",
            "Customizable",
            "Media Integration",
            "Puppet Warp",
            "3D",
            "HDR",
        ]),
    },
    Filter { key: "mature", title: "Include mature wallpapers", input: Input::Switch },
];

/// Those with tags as values.
const TAGS: [&str; 4] = ["type", "genre", "resolution", "features"];

/// The filter that a tag of a wallpaper belongs to.
pub fn filter_of(tag: &str) -> Option<&'static Filter> {
    FILTERS.iter().filter(|filter| TAGS.contains(&filter.key)).find(|filter| match filter.input {
        Input::One(all) | Input::Many(all) => all.contains(&tag),
        _ => false,
    })
}

/// Starts and stops sorting by how well the words fit, unless something else was chosen.
pub fn adapt(query: &mut Query) {
    let is_search = !query.text.trim().is_empty();
    match query.one("sorting") {
        None if is_search => {
            query.chosen.insert("sorting", vec![BEST_MATCH.into()]);
        }
        Some(BEST_MATCH) if !is_search => {
            query.chosen.remove("sorting");
        }
        _ => {}
    }
}

pub fn call(query: &Query, key: &str) -> Call {
    let (sorting, days) = match query.one("sorting").unwrap_or("3/7").split_once('/') {
        Some((sorting, days)) => (sorting, Some(days)),
        None => (query.one("sorting").unwrap_or_default(), None),
    };
    let mut call = Call::new("https://api.steampowered.com/IPublishedFileService/QueryFiles/v1")
        .with("key", key)
        .with("creator_appid", APP_ID)
        .with("appid", APP_ID)
        .with("page", query.page)
        .with("numperpage", PER_PAGE)
        .with("format", "json")
        .with("return_tags", true)
        .with("return_vote_data", true)
        .with("return_short_description", true)
        .with("query_type", sorting)
        .with("match_all_tags", true);
    if let Some(days) = days {
        call = call.with("days", days);
    }
    if !query.text.trim().is_empty() {
        call = call.with("search_text", query.text.trim());
    }
    let tags = TAGS.iter().flat_map(|key| query.many(key));
    for (index, tag) in tags.enumerate() {
        call = call.with(&format!("requiredtags[{index}]"), tag);
    }
    // Parts for making wallpapers, settings for others, and programs for Windows.
    let mut unwanted = vec!["Asset", "Preset", "Application"];
    if query.one("mature").is_none() {
        unwanted.push("Mature");
    }
    for (index, tag) in unwanted.into_iter().enumerate() {
        call = call.with(&format!("excludedtags[{index}]"), tag);
    }
    call
}

/// What there is to know about a wallpaper in the workshop.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Facts {
    pub about: String,
    pub bytes: u64,
    pub subscribers: u64,
    /// The share of those who liked it, if enough people said something.
    pub liked: Option<f32>,
    /// Seconds since 1970.
    pub updated: u64,
}

impl Facts {
    fn read(file: &Value) -> Self {
        // Large numbers are sent as text.
        let number = |value: &Value| {
            value.as_u64().or_else(|| value.as_str()?.parse().ok()).unwrap_or_default()
        };
        let votes = |key: &str| number(&file["vote_data"][key]) as f32;
        let (up, down) = (votes("votes_up"), votes("votes_down"));
        Self {
            about: text(&file["short_description"]).trim().into(),
            bytes: number(&file["file_size"]),
            subscribers: number(&file["subscriptions"]),
            liked: (up + down >= 10.0).then_some(up / (up + down)),
            updated: number(&file["time_updated"]),
        }
    }
}

pub fn parse(query: &Query, body: &Value) -> Page {
    let response = &body["response"];
    let total = response["total"].as_u64().unwrap_or(0);
    let items = usable(list(&response["publishedfiledetails"]).map(|file| {
        let id = text(&file["publishedfileid"]);
        let page = format!("https://steamcommunity.com/sharedfiles/filedetails/?id={id}");
        Item {
            name: text(&file["title"]).trim().into(),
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
            facts: Some(Facts::read(file)),
            id,
        }
    }));
    Page { next: query.next(total, PER_PAGE), items, total }
}

// ---- downloading --------------------------------------------------------

#[derive(Clone, Default)]
pub struct Login {
    pub username: String,
    /// Not needed if steamcmd remembers this account.
    pub password: String,
    pub guard: String,
}

/// Uses `steamcmd` to download a wallpaper, and returns its folder. Calls `progress`
/// with the share that has arrived, as long as `bytes` tells how much there is.
pub fn download(
    id: &str,
    bytes: u64,
    login: &Login,
    folder: &Path,
    stop: &Stop,
    progress: &mut dyn FnMut(Option<f32>),
) -> Result<PathBuf, Problem> {
    let steamcmd = std::env::var_os("WALLTONE_STEAMCMD_BIN").unwrap_or_else(|| "steamcmd".into());
    download_with(&steamcmd, (id, bytes), login, folder, stop, progress)
}

fn download_with(
    steamcmd: &OsStr,
    (id, bytes): (&str, u64),
    login: &Login,
    folder: &Path,
    stop: &Stop,
    progress: &mut dyn FnMut(Option<f32>),
) -> Result<PathBuf, Problem> {
    // It keeps notes about its folder, which only one at a time can do.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = loop {
        if stop.is_set() {
            return Err(Problem::Stopped);
        }
        match ONE_AT_A_TIME.try_lock() {
            Ok(turn) => break turn,
            Err(std::sync::TryLockError::Poisoned(turn)) => break turn.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(TICK),
        }
    };
    fs::create_dir_all(folder)
        .map_err(|e| format!("Could not create {}: {e}", folder.display()))?;
    let commands = script(id, login, folder)?;
    // Everybody can see the arguments of a program, so the password goes
    // through a file that only this user can read.
    let path = folder.join(format!("steamcmd-{}.txt", std::process::id()));
    let workshop = folder.join("steamapps/workshop");
    let partial = workshop.join("downloads").join(APP_ID).join(id);
    let result = write_private(&path, &commands)
        .map_err(|e| format!("Could not write {}: {e}", path.display()).into())
        .and_then(|()| {
            run(steamcmd, &path, stop, &mut || {
                let share = size_of(&partial) as f32 / bytes.max(1) as f32;
                // Everything is moved at the end, which is not a step back.
                if bytes > 0 && share > 0.0 {
                    progress(Some(share.min(0.99)));
                }
            })
        });
    let _ = fs::remove_file(&path);

    let target = workshop.join("content").join(APP_ID).join(id);
    match result {
        _ if target.join("project.json").is_file() => Ok(target),
        Err(Problem::Stopped) => {
            let _ = fs::remove_dir_all(&partial);
            Err(Problem::Stopped)
        }
        Err(problem) => Err(problem),
        Ok(()) => {
            Err("steamcmd did not download it. Does this account own Wallpaper Engine?".into())
        }
    }
}

/// How much there is in a folder.
fn size_of(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let sizes = entries.map(|entry| match entry.file_type() {
        Ok(kind) if kind.is_dir() => size_of(&entry.path()),
        _ => entry.metadata().map_or(0, |metadata| metadata.len()),
    });
    sizes.sum()
}

fn script(id: &str, login: &Login, folder: &Path) -> Result<String, Problem> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("\"{id}\" is not a workshop id.").into());
    }
    if login.username.trim().is_empty() {
        return Err(Problem::Login("A Steam user name is needed.".into()));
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
        let problem = "steamcmd cannot handle quotes in names and passwords.";
        return Err(Problem::Login(problem.into()));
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

/// Runs commands from a file, and removes it as soon as they have been read.
fn run(
    steamcmd: &OsStr,
    script: &Path,
    stop: &Stop,
    tick: &mut dyn FnMut(),
) -> Result<(), Problem> {
    let mut command = Command::new(steamcmd);
    crate::thumbnails::hide_window(&mut command);
    // It starts others, and all of them have to end with it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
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
    let (sender, lines) = channel();
    if let Some(output) = child.stdout.take() {
        std::thread::spawn(move || {
            for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
                if sender.send(String::from_utf8_lossy(&line).trim().to_string()).is_err() {
                    break;
                }
            }
        });
    }
    let mut problem = None;
    loop {
        match lines.recv_timeout(TICK) {
            Ok(line) => {
                // It repeats every command, having read all of them before.
                if line.contains("force_install_dir") {
                    let _ = fs::remove_file(script);
                }
                problem = complaint(&line).or(problem);
            }
            Err(RecvTimeoutError::Timeout) => tick(),
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if stop.is_set() {
            end(&mut child);
            return Err(Problem::Stopped);
        }
    }
    child.wait().map_err(|e| e.to_string())?;
    problem.map_or(Ok(()), Err)
}

fn end(child: &mut Child) {
    #[cfg(unix)]
    if let Some(group) = rustix::process::Pid::from_raw(child.id() as i32) {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::TERM);
    }
    #[cfg(not(unix))]
    let _ = child.kill();
    let _ = child.wait();
}

/// What a line of steamcmd says about something that went wrong.
fn complaint(line: &str) -> Option<Problem> {
    let has = |words: &[&str]| words.iter().any(|word| line.contains(word));
    if has(&["No cached credentials", "Cached credentials not found"]) {
        return Some(Problem::Login("Steam needs the password of this account once.".into()));
    }
    if has(&["Invalid Password"]) {
        return Some(Problem::Login("Steam did not accept this name and password.".into()));
    }
    if has(&["Two-factor", "Steam Guard", "Account Logon Denied", "Invalid Login Auth Code"]) {
        return Some(Problem::Login("Steam wants a current Steam Guard code.".into()));
    }
    // It says no more than "Failure" about this.
    if line.contains("ERROR! Download item") {
        let text = "Steam did not hand it over. The account has to own Wallpaper Engine.";
        return Some(text.into());
    }
    has(&["ERROR", "FAILED"])
        .then(|| Problem::Other(format!("steamcmd could not download it: {line}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn values(call: &Call, start: &str) -> Vec<String> {
        let found = call.parameters.iter().filter(|(key, _)| key.starts_with(start));
        found.map(|(_, value)| value.clone()).collect()
    }

    #[test]
    fn everything_chosen_has_to_be_true() {
        let mut query = Query { page: 1, ..Query::default() };
        query.chosen.insert("type", vec!["Scene".into()]);
        query.chosen.insert("genre", vec!["Nature".into()]);
        query.chosen.insert("features", vec!["HDR".into(), "3D".into()]);
        let request = call(&query, "secret");
        assert_eq!(values(&request, "requiredtags["), ["Scene", "Nature", "HDR", "3D"]);
        assert_eq!(values(&request, "match_all_tags"), ["true"]);
        assert!(request.parameters.iter().any(|(key, _)| key == "requiredtags[3]"));

        assert!(values(&request, "excludedtags[").contains(&"Mature".into()));
        query.chosen.insert("mature", vec!["true".into()]);
        assert_eq!(values(&call(&query, ""), "excludedtags["), ["Asset", "Preset", "Application"]);
    }

    #[test]
    fn sorting_follows_the_search() {
        let sorting = |query: &Query| {
            let call = call(query, "");
            (values(&call, "query_type"), values(&call, "days"))
        };
        let mut query = Query::default();
        adapt(&mut query);
        assert_eq!(sorting(&query), (vec!["3".into()], vec!["7".into()]));
        query.text = "rain".into();
        adapt(&mut query);
        assert_eq!(sorting(&query), (vec!["12".into()], vec![]));
        query.text.clear();
        adapt(&mut query);
        assert_eq!(query, Query::default());
        // What somebody has chosen stays.
        query.text = "rain".into();
        query.chosen.insert("sorting", vec!["1".into()]);
        adapt(&mut query);
        assert_eq!(sorting(&query).0, ["1"]);
    }

    #[test]
    fn tags_lead_to_their_filter() {
        assert_eq!(filter_of("Anime").unwrap().key, "genre");
        assert_eq!(filter_of("3840 x 2160").unwrap().key, "resolution");
        assert!(filter_of("Everyone").is_none());
    }

    #[test]
    fn results() {
        let body = json!({ "response": { "total": 101, "publishedfiledetails": [
            { "publishedfileid": "123", "title": "Rain ", "preview_url": "https://images.steamusercontent.com/1",
              "file_size": "114773033", "subscriptions": 8430, "time_updated": 1_798_408_930,
              "short_description": "It rains.", "vote_data": { "votes_up": 97, "votes_down": 3 },
              "tags": [{ "tag": "Scene" }, { "tag": "Nature" }] },
            { "publishedfileid": "124", "result": 9 },
            { "publishedfileid": "125", "preview_url": "https://images.steamusercontent.com/2" }
        ]}});
        let page = parse(&Query { page: 1, ..Query::default() }, &body);
        assert_eq!(page.next, Some(2));
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].name, "Rain");
        assert_eq!(page.items[0].tags, ["Scene", "Nature"]);
        let facts = Facts {
            about: "It rains.".into(),
            bytes: 114_773_033,
            subscribers: 8430,
            liked: Some(0.97),
            updated: 1_798_408_930,
        };
        assert_eq!(page.items[0].facts, Some(facts));
        assert_eq!(page.items[1].facts, Some(Facts::default()));
    }

    #[test]
    fn complaints() {
        let login = |line| matches!(complaint(line), Some(Problem::Login(_)));
        // These are what steamcmd really says.
        assert!(login("Cached credentials not found."));
        assert!(login("FAILED (No cached credentials and @NoPromptForPassword is set)"));
        assert!(login("FAILED (Invalid Password)"));
        assert_eq!(complaint("Waiting for client config...OK"), None);
        let refused = complaint("ERROR! Download item 3861685286 failed (Failure).quit");
        assert!(
            matches!(refused, Some(Problem::Other(text)) if text.contains("own Wallpaper Engine"))
        );
    }

    /// Behaves like steamcmd, as far as that matters here.
    #[cfg(unix)]
    fn stand_in(name: &str, ending: &str) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("walltone-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let program = root.join("steamcmd");
        let text = format!(
            "#!/bin/sh\ncat \"$2\" > \"{0}/seen\"\necho 'force_install_dir \"{0}\"'\n\
             cd \"{0}/steamapps/workshop\" 2>/dev/null || {{ mkdir -p \"{0}/steamapps/workshop\"; \
             cd \"{0}/steamapps/workshop\"; }}\nmkdir -p downloads/{APP_ID}/12 content/{APP_ID}\n\
             head -c 600 /dev/zero > downloads/{APP_ID}/12/a\n{ending}\n",
            root.display()
        );
        fs::write(&program, text).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        (root, program)
    }

    #[cfg(unix)]
    #[test]
    fn downloads_tell_how_far_they_are() {
        let ending = format!(
            "sleep 0.8\n[ -e \"$2\" ] && exit 1\necho '{{}}' > downloads/{APP_ID}/12/project.json\n\
             mv downloads/{APP_ID}/12 content/{APP_ID}/12"
        );
        let (root, program) = stand_in("progress", &ending);
        let login = Login { username: "me".into(), password: "secret".into(), ..Login::default() };
        let mut seen = Vec::new();
        let result = download_with(
            program.as_os_str(),
            ("12", 1000),
            &login,
            &root,
            &Stop::default(),
            &mut |share| seen.push(share),
        );
        assert_eq!(result, Ok(root.join("steamapps/workshop/content").join(APP_ID).join("12")));
        assert!(seen.contains(&Some(0.6)), "{seen:?}");
        // The password was there, and is gone. That was checked in the middle as well.
        assert!(fs::read_to_string(root.join("seen")).unwrap().contains("secret"));
        let files = fs::read_dir(&root).unwrap().flatten().map(|entry| entry.file_name());
        assert!(!files.into_iter().any(|name| name.to_string_lossy().ends_with(".txt")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn stopping_ends_everything() {
        // What it starts has to end as well, or this file would show up.
        let (root, program) = stand_in("stop", "(sleep 1; touch ../../late) &\nwait\nsleep 5");
        let stop = Stop::default();
        let mut asked = None;
        let result = download_with(
            program.as_os_str(),
            ("12", 1000),
            &Login { username: "me".into(), ..Login::default() },
            &root,
            &stop.clone(),
            &mut |_| {
                asked = Some(std::time::Instant::now());
                stop.set();
            },
        );
        assert_eq!(result, Err(Problem::Stopped));
        assert!(asked.unwrap().elapsed() < Duration::from_millis(500));
        assert!(!root.join("steamapps/workshop/downloads").join(APP_ID).join("12").exists());
        std::thread::sleep(Duration::from_millis(1100));
        assert!(!root.join("late").exists());
        fs::remove_dir_all(&root).unwrap();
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

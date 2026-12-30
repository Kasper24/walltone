//! Wallpaper Engine's part of the Steam Workshop.

use super::{usable, Filter, Http, Input, Item, Kind, Page, Problem, Query, Stop};
use crate::steam::login::Account;
use crate::steam::messages::{File, Files, QueryFiles};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, TryLockError};
use std::time::Duration;

/// Wallpaper Engine itself.
pub const APP_ID: &str = "431960";
const APP: u32 = 431_960;
const PER_PAGE: u64 = 100;
/// How often to look whether another download is done.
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

pub fn search(http: &Http, query: &Query) -> Result<Page, String> {
    let found: Files =
        http.steam.call(&http.agent, "PublishedFile.QueryFiles#1", &question(query))?;
    Ok(page(query, found))
}

fn question(query: &Query) -> QueryFiles {
    let sorting = query.one("sorting").unwrap_or("3/7");
    let (sorting, days) = sorting.split_once('/').unwrap_or((sorting, "0"));
    // Parts for making wallpapers, settings for others, and programs for Windows.
    let mut unwanted = vec!["Asset", "Preset", "Application"];
    if query.one("mature").is_none() {
        unwanted.push("Mature");
    }
    QueryFiles {
        sorting: sorting.parse().unwrap_or_default(),
        days: days.parse().unwrap_or_default(),
        page: query.page,
        per_page: PER_PAGE as u32,
        made_with: APP,
        app: APP,
        tags: TAGS.iter().flat_map(|key| query.many(key)).cloned().collect(),
        unwanted: unwanted.into_iter().map(Into::into).collect(),
        all_tags: true,
        text: query.text.trim().into(),
        with_votes: true,
        with_tags: true,
        with_description: true,
        with_details: true,
        without_markup: true,
    }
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
    fn read(file: &File) -> Self {
        let votes = file.votes.clone().unwrap_or_default();
        let (up, down) = (votes.up as f32, votes.down as f32);
        Self {
            about: file.about.trim().into(),
            bytes: file.bytes,
            subscribers: file.subscribers.into(),
            liked: (up + down >= 10.0).then_some(up / (up + down)),
            updated: file.updated.into(),
        }
    }
}

fn page(query: &Query, found: Files) -> Page {
    let total = found.total.into();
    let items = usable(found.files.into_iter().filter(|file| file.id != 0).map(|file| {
        let page = format!("https://steamcommunity.com/sharedfiles/filedetails/?id={}", file.id);
        Item {
            id: file.id.to_string(),
            name: file.title.trim().into(),
            kind: Kind::Workshop,
            facts: Some(Facts::read(&file)),
            thumbnail: file.preview,
            larger: None,
            download: page.clone(),
            page,
            size: None,
            author: None,
            tags: file.tags.into_iter().map(|tag| tag.tag).filter(|t| !t.is_empty()).collect(),
        }
    }));
    Page { next: query.next(total, PER_PAGE), items, total }
}

// ---- downloading --------------------------------------------------------

/// Downloads a wallpaper, and returns its folder. Calls `progress` with the share
/// that has arrived.
pub fn download(
    http: &Http,
    id: &str,
    account: &Account,
    folder: &Path,
    stop: &Stop,
    progress: &mut dyn FnMut(f32),
) -> Result<PathBuf, Problem> {
    let number = id.parse().map_err(|_| format!("\"{id}\" is not a workshop id."))?;
    into_place(id, folder, stop, |partial| {
        let what = (APP, number);
        http.member.download(&http.agent, Some(account), what, partial, stop, progress)
    })
}

/// Shows a download only once it is complete.
fn into_place(
    id: &str,
    folder: &Path,
    stop: &Stop,
    download: impl FnOnce(&Path) -> Result<(), Problem>,
) -> Result<PathBuf, Problem> {
    // Each of them uses all of the connection.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = loop {
        if stop.is_set() {
            return Err(Problem::Stopped);
        }
        match ONE_AT_A_TIME.try_lock() {
            Ok(turn) => break turn,
            Err(TryLockError::Poisoned(turn)) => break turn.into_inner(),
            Err(TryLockError::WouldBlock) => std::thread::sleep(TICK),
        }
    };
    // Steam arranges its own folder like this.
    let workshop = folder.join("steamapps/workshop");
    let partial = workshop.join("downloads").join(APP_ID).join(id);
    let target = workshop.join("content").join(APP_ID).join(id);
    // What is left from one that was cut off is of no use.
    let _ = fs::remove_dir_all(&partial);
    let result = download(&partial).and_then(|()| {
        if !partial.join("project.json").is_file() {
            return Err("This is not a wallpaper that can be shown.".into());
        }
        let _ = fs::remove_dir_all(&target);
        fs::create_dir_all(workshop.join("content").join(APP_ID))
            .and_then(|()| fs::rename(&partial, &target))
            .map_err(|e| format!("Could not write {}: {e}", target.display()).into())
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&partial);
    }
    result.map(|()| target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steam::messages::{Tag, Votes};

    #[test]
    fn everything_chosen_has_to_be_true() {
        let mut query = Query { page: 1, ..Query::default() };
        query.chosen.insert("type", vec!["Scene".into()]);
        query.chosen.insert("genre", vec!["Nature".into()]);
        query.chosen.insert("features", vec!["HDR".into(), "3D".into()]);
        let asked = question(&query);
        assert_eq!(asked.tags, ["Scene", "Nature", "HDR", "3D"]);
        assert!(asked.all_tags && asked.unwanted.contains(&"Mature".into()));
        query.chosen.insert("mature", vec!["true".into()]);
        assert_eq!(question(&query).unwanted, ["Asset", "Preset", "Application"]);
    }

    #[test]
    fn sorting_follows_the_search() {
        let sorting = |query: &Query| (question(query).sorting, question(query).days);
        let mut query = Query::default();
        adapt(&mut query);
        assert_eq!(sorting(&query), (3, 7));
        query.text = "rain".into();
        adapt(&mut query);
        assert_eq!(sorting(&query), (12, 0));
        query.text.clear();
        adapt(&mut query);
        assert_eq!(query, Query::default());
        // What somebody has chosen stays.
        query.text = "rain".into();
        query.chosen.insert("sorting", vec!["1".into()]);
        adapt(&mut query);
        assert_eq!(sorting(&query), (1, 0));
    }

    #[test]
    fn tags_lead_to_their_filter() {
        assert_eq!(filter_of("Anime").unwrap().key, "genre");
        assert_eq!(filter_of("3840 x 2160").unwrap().key, "resolution");
        assert!(filter_of("Everyone").is_none());
    }

    #[test]
    fn results() {
        let preview = |n| format!("https://images.steamusercontent.com/{n}");
        let rain = File {
            id: 123,
            title: "Rain ".into(),
            preview: preview(1),
            bytes: 114_773_033,
            subscribers: 8430,
            updated: 1_798_408_930,
            about: "It rains.".into(),
            votes: Some(Votes { up: 97, down: 3 }),
            tags: ["Scene", "Nature"].map(|tag| Tag { tag: tag.into() }).into(),
        };
        let hidden = File { id: 124, ..File::default() };
        let plain = File { id: 125, preview: preview(2), ..File::default() };
        let nameless = File { preview: preview(3), ..File::default() };
        let found = Files { total: 101, files: vec![rain, hidden, plain, nameless] };
        let page = page(&Query { page: 1, ..Query::default() }, found);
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
    fn only_whole_wallpapers_show_up() {
        let root = std::env::temp_dir().join(format!("walltone-place-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let target = root.join("steamapps/workshop/content").join(APP_ID).join("12");
        let write = |partial: &Path, name: &str| {
            assert!(!target.exists() && !partial.exists());
            fs::create_dir_all(partial).unwrap();
            fs::write(partial.join(name), "{}").unwrap();
            partial.to_path_buf()
        };
        let stop = Stop::default();
        let mut seen = PathBuf::new();
        let result = into_place("12", &root, &stop, |partial| {
            seen = write(partial, "project.json");
            Err(Problem::Stopped)
        });
        assert_eq!(result, Err(Problem::Stopped));
        assert!(!seen.exists());
        let result = into_place("12", &root, &stop, |partial| {
            write(partial, "other");
            Ok(())
        });
        assert!(matches!(result, Err(Problem::Other(_))) && !seen.exists());
        let result = into_place("12", &root, &stop, |partial| {
            write(partial, "project.json");
            Ok(())
        });
        assert_eq!(result.as_ref(), Ok(&target));
        assert!(target.join("project.json").is_file() && !seen.exists());
        stop.set();
        let result = into_place("13", &root, &stop, |_| panic!("nobody wants it"));
        assert_eq!(result, Err(Problem::Stopped));
        fs::remove_dir_all(&root).unwrap();
    }
}

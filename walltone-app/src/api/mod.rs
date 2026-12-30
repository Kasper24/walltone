//! Searching wallpaper sites.

mod pexels;
mod pixabay;
mod unsplash;
mod wallhaven;
mod workshop;

use crate::steam::{login, Steam};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub use workshop::{download as download_workshop, filter_of, Facts, APP_ID};

const USER_AGENT: &str = concat!("walltone/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    Wallhaven,
    Unsplash,
    PexelsImages,
    PexelsVideos,
    PixabayImages,
    PixabayVideos,
    Workshop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Video,
    Workshop,
}

/// A wallpaper that was found online.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub thumbnail: String,
    /// For where the thumbnail is too small.
    pub larger: Option<Larger>,
    /// Where the full version is. The page itself for the workshop.
    pub download: String,
    pub page: String,
    pub size: Option<(u32, u32)>,
    pub author: Option<String>,
    pub tags: Vec<String>,
    /// Only the workshop tells more.
    pub facts: Option<Facts>,
}

/// Another preview of the same wallpaper.
#[derive(Debug, Clone, PartialEq)]
pub struct Larger {
    pub url: String,
    /// Whether it is the wallpaper itself, which can be many megabytes.
    pub heavy: bool,
}

impl Larger {
    fn light(url: &Value) -> Option<Self> {
        Some(Self {
            url: url.as_str().filter(|url| url.starts_with("https://"))?.into(),
            heavy: false,
        })
    }
}

/// Why there is no wallpaper at the end of a download.
#[derive(Debug, PartialEq)]
pub enum Problem {
    /// Somebody changed their mind.
    Stopped,
    /// Steam does not know who is asking.
    Login(String),
    Other(String),
}

impl From<String> for Problem {
    fn from(text: String) -> Self {
        Self::Other(text)
    }
}

impl From<&str> for Problem {
    fn from(text: &str) -> Self {
        Self::Other(text.into())
    }
}

/// Tells a download that nobody wants it any more.
#[derive(Clone, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Page {
    pub items: Vec<Item>,
    pub total: u64,
    pub next: Option<u32>,
}

/// Something results can be narrowed down by.
pub struct Filter {
    pub key: &'static str,
    pub title: &'static str,
    pub input: Input,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    One(&'static [&'static str]),
    Many(&'static [&'static str]),
    Switch,
    /// At least this many pixels.
    Pixels(&'static [&'static str]),
    /// Always has a value, the first being the default. Pairs of the value and
    /// how it is shown.
    Order(&'static [(&'static str, &'static str)]),
}

/// Chosen values by the key of the filter.
pub type Chosen = BTreeMap<&'static str, Vec<String>>;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Query {
    pub text: String,
    pub page: u32,
    pub chosen: Chosen,
}

impl Query {
    fn one(&self, key: &str) -> Option<&str> {
        self.chosen.get(key)?.first().map(String::as_str)
    }

    fn many(&self, key: &str) -> &[String] {
        self.chosen.get(key).map_or(&[], Vec::as_slice)
    }

    fn text_or(&self, default: &str) -> String {
        let text = self.text.trim();
        if text.is_empty() { default } else { text }.to_string()
    }

    fn next(&self, total: u64, per_page: u64) -> Option<u32> {
        (u64::from(self.page) * per_page < total).then_some(self.page + 1)
    }
}

/// A request that is ready to be sent.
#[derive(Debug, Default)]
struct Call {
    url: &'static str,
    parameters: Vec<(String, String)>,
    /// The value of the `Authorization` header.
    authorization: Option<String>,
}

impl Call {
    fn new(url: &'static str) -> Self {
        Self { url, ..Self::default() }
    }

    fn with(mut self, key: &str, value: impl ToString) -> Self {
        self.parameters.push((key.into(), value.to_string()));
        self
    }

    /// Passes on a filter, if it is used.
    fn chosen(self, query: &Query, key: &str, name: &str) -> Self {
        match query.one(key) {
            Some(value) => self.with(name, value),
            None => self,
        }
    }
}

impl Provider {
    pub const ALL: [Self; 7] = [
        Self::Wallhaven,
        Self::Unsplash,
        Self::PexelsImages,
        Self::PexelsVideos,
        Self::PixabayImages,
        Self::PixabayVideos,
        Self::Workshop,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Wallhaven => "Wallhaven",
            Self::Unsplash => "Unsplash",
            Self::PexelsImages | Self::PexelsVideos => "Pexels",
            Self::PixabayImages | Self::PixabayVideos => "Pixabay",
            Self::Workshop => "Wallpaper Engine",
        }
    }

    /// Whether this is the half with the videos, of a site that has both.
    pub fn is_videos(self) -> bool {
        matches!(self, Self::PexelsVideos | Self::PixabayVideos)
    }

    /// The other half of the same site, or this one. Most sites have only one.
    pub fn with_videos(self, videos: bool) -> Self {
        match (self, videos) {
            (Self::PexelsImages, true) => Self::PexelsVideos,
            (Self::PexelsVideos, false) => Self::PexelsImages,
            (Self::PixabayImages, true) => Self::PixabayVideos,
            (Self::PixabayVideos, false) => Self::PixabayImages,
            _ => self,
        }
    }

    /// Whether it consists of pictures and videos, which are searched separately.
    pub fn has_both(self) -> bool {
        self.with_videos(true) != self.with_videos(false)
    }

    /// The name its API key is stored under.
    pub fn key(self) -> Option<&'static str> {
        match self {
            Self::Wallhaven | Self::Workshop => None,
            Self::Unsplash => Some("apiKeys.unsplash"),
            Self::PexelsImages | Self::PexelsVideos => Some("apiKeys.pexels"),
            Self::PixabayImages | Self::PixabayVideos => Some("apiKeys.pixabay"),
        }
    }

    /// Where to get an API key, or nothing if none is needed.
    pub fn key_page(self) -> &'static str {
        match self {
            Self::Wallhaven | Self::Workshop => "",
            Self::Unsplash => "https://unsplash.com/oauth/applications",
            Self::PexelsImages | Self::PexelsVideos => "https://www.pexels.com/api/key/",
            Self::PixabayImages | Self::PixabayVideos => "https://pixabay.com/api/docs/",
        }
    }

    pub fn filters(self) -> &'static [Filter] {
        match self {
            Self::Wallhaven => wallhaven::FILTERS,
            Self::Unsplash => unsplash::FILTERS,
            Self::PexelsImages => pexels::IMAGE_FILTERS,
            Self::PexelsVideos => pexels::VIDEO_FILTERS,
            Self::PixabayImages => pixabay::IMAGE_FILTERS,
            Self::PixabayVideos => pixabay::VIDEO_FILTERS,
            Self::Workshop => workshop::FILTERS,
        }
    }

    /// The key of a filter that is always at hand.
    pub fn quick(self) -> Option<&'static str> {
        (self == Self::Workshop).then_some("type")
    }

    /// Nothing for the workshop, which is no website.
    fn call(self, query: &Query, key: &str) -> Option<Call> {
        Some(match self {
            Self::Wallhaven => wallhaven::call(query),
            Self::Unsplash => unsplash::call(query, key),
            Self::PexelsImages => pexels::call(query, key, false),
            Self::PexelsVideos => pexels::call(query, key, true),
            Self::PixabayImages => pixabay::call(query, key, false),
            Self::PixabayVideos => pixabay::call(query, key, true),
            Self::Workshop => return None,
        })
    }

    fn parse(self, query: &Query, body: &Value) -> Page {
        match self {
            Self::Wallhaven => wallhaven::parse(query, body),
            Self::Unsplash => unsplash::parse(query, body),
            Self::PexelsImages => pexels::parse(query, body, false),
            Self::PexelsVideos => pexels::parse(query, body, true),
            Self::PixabayImages => pixabay::parse(query, body, false),
            Self::PixabayVideos => pixabay::parse(query, body, true),
            Self::Workshop => Page::default(),
        }
    }

    /// Filters that depend on what is being looked for.
    pub fn adapt(self, query: &mut Query) {
        if self == Self::Workshop {
            workshop::adapt(query);
        }
    }

    pub fn search(self, http: &Http, query: &Query, key: &str) -> Result<Page, String> {
        let Some(call) = self.call(query, key) else {
            return workshop::search(http, query);
        };
        let mut request = http.agent.get(call.url);
        for (name, value) in &call.parameters {
            request = request.query(name, value);
        }
        if let Some(authorization) = &call.authorization {
            request = request.header("Authorization", authorization);
        }
        let mut response = request.call().map_err(|e| self.explain(&e))?;
        let status = response.status();
        if !status.is_success() {
            return Err(self.refused(status.as_u16()));
        }
        let body: Value = response
            .body_mut()
            .read_json()
            .map_err(|e| format!("{} sent something unexpected: {e}", self.title()))?;
        Ok(self.parse(query, &body))
    }

    /// Never includes the address, because that can contain the key.
    fn refused(self, status: u16) -> String {
        let title = self.title();
        match status {
            // Pixabay reports a wrong key as a bad request.
            400 if self.key() == Some("apiKeys.pixabay") => {
                format!("{title} refused the request. Check its API key and the filters.")
            }
            401 | 403 => format!("{title} refused the API key. Check it in the settings."),
            429 => format!("{title} allows no more searches for now. Try again in a while."),
            500.. => format!("{title} has a problem right now (error {status})."),
            _ => format!("{title} refused the request (error {status})."),
        }
    }

    fn explain(self, error: &ureq::Error) -> String {
        format!("Could not reach {}: {error}", self.title())
    }
}

/// Shares connections between requests.
#[derive(Clone)]
pub struct Http {
    agent: ureq::Agent,
    /// As a guest, who may look around.
    steam: Steam,
    /// As somebody with an account, who may download.
    member: Steam,
}

impl Default for Http {
    fn default() -> Self {
        // Some sites turn away programs they do not know.
        let user_agent = std::env::var("WALLTONE_USER_AGENT");
        let config = ureq::Agent::config_builder()
            .user_agent(user_agent.unwrap_or_else(|_| USER_AGENT.into()))
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .build();
        Self { agent: config.into(), steam: Steam::default(), member: Steam::default() }
    }
}

impl Http {
    /// Blocks until somebody has scanned a code, which is given to `progress`.
    pub fn log_in(
        &self,
        stop: &Stop,
        progress: &mut dyn FnMut(login::Step),
    ) -> Result<login::Account, Problem> {
        let account = login::log_in(&self.agent, stop, progress)?;
        self.member.leave();
        // Steam may be out of reach for a moment, which says nothing about the login.
        match crate::steam::greet(&self.agent, &account) {
            Ok(()) | Err(Problem::Other(_)) => Ok(account),
            Err(problem) => Err(problem),
        }
    }

    pub fn log_out(&self, account: &login::Account) -> Result<(), String> {
        self.member.leave();
        login::log_out(&self.agent, account)
    }

    /// A small file, such as a thumbnail.
    pub fn bytes(&self, url: &str, limit: u64) -> Result<Vec<u8>, String> {
        let mut response = self.agent.get(url).call().map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("the server answered with error {}", response.status().as_u16()));
        }
        response.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| e.to_string())
    }

    /// Saves a wallpaper in `folder`, unless it is there already. Calls
    /// `progress` with the bytes received and expected.
    pub fn download(
        &self,
        item: &Item,
        folder: &Path,
        stop: &Stop,
        mut progress: impl FnMut(u64, Option<u64>),
    ) -> Result<PathBuf, Problem> {
        let name = item.file_name();
        if let Some(existing) = find(folder, item) {
            return Ok(existing);
        }
        let failed = |e: &dyn std::fmt::Display| {
            Problem::Other(format!("Could not download {}: {e}", item.name))
        };
        let response = self.agent.get(&item.download).call().map_err(|e| failed(&e))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            return Err(failed(&format!("the server answered with error {status}")));
        }
        let header = |name| response.headers().get(name).and_then(|v| v.to_str().ok());
        let kind = header("content-type").unwrap_or_default();
        let extension = extension(kind, &item.download).ok_or_else(|| {
            failed(&format!("the server sent \"{kind}\" instead of a picture or a video"))
        })?;
        let expected = header("content-length").and_then(|v| v.parse().ok());

        fs::create_dir_all(folder).map_err(|e| failed(&e))?;
        let path = folder.join(format!("{name}.{extension}"));
        // Under another name, so that nobody mistakes half a file for a whole.
        let partial = folder.join(format!("{}.{}.part", item.tag(), std::process::id()));
        let result = (|| -> io::Result<()> {
            let mut from = response.into_body().into_reader();
            let mut to = fs::File::create(&partial)?;
            let mut buffer = vec![0; 128 * 1024];
            let mut received = 0;
            loop {
                let count = io::Read::read(&mut from, &mut buffer)?;
                if count == 0 {
                    break;
                }
                io::Write::write_all(&mut to, &buffer[..count])?;
                received += count as u64;
                progress(received, expected);
                if stop.is_set() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
            }
            if expected.is_some_and(|expected| received < expected) {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            fs::rename(&partial, &path)
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&partial);
            return Err(if stop.is_set() { Problem::Stopped } else { failed(&error) });
        }
        Ok(path)
    }
}

impl Item {
    /// Tells it apart from everything else, on all sites.
    pub fn tag(&self) -> String {
        let host = self.page.split("://").nth(1).unwrap_or_default().split('/').next();
        let host = host.unwrap_or_default().trim_start_matches("www.");
        let site = host.split('.').next().filter(|site| !site.is_empty()).unwrap_or("download");
        format!("{}-{}", safe(site), safe(&self.id))
    }

    /// What people will see in their folder, without the extension.
    fn file_name(&self) -> String {
        let is_fine = |c: &char| !c.is_control() && !r#"/\:*?"<>|"#.contains(*c);
        let mut title: String = self.name.chars().filter(is_fine).collect();
        // No system takes names of any length.
        while title.len() > 120 {
            title.pop();
        }
        // Windows does not like names that end with a dot.
        let title = title.trim_matches(|c: char| c.is_whitespace() || c == '.');
        if title.is_empty() || title == self.id {
            return self.tag();
        }
        format!("{title} ({})", self.tag())
    }
}

/// Ids come from the internet, so they do not get to choose the folder.
fn safe(id: &str) -> String {
    let name: String =
        id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    if name.is_empty() {
        "_".into()
    } else {
        name
    }
}

/// An earlier download of the same wallpaper.
fn find(folder: &Path, item: &Item) -> Option<PathBuf> {
    let tag = item.tag();
    let extensions = match item.kind {
        Kind::Video => walltone_protocol::VIDEO_EXTENSIONS,
        _ => walltone_protocol::IMAGE_EXTENSIONS,
    };
    fs::read_dir(folder).ok()?.flatten().map(|entry| entry.path()).find(|path| {
        let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
        (stem == tag || stem.ends_with(&format!(" ({tag})")))
            && path.extension().and_then(|e| e.to_str()).is_some_and(|e| extensions.contains(&e))
    })
}

fn extension(content_type: &str, url: &str) -> Option<&'static str> {
    let kind = content_type.split(';').next().unwrap_or_default().trim().to_lowercase();
    let known = match kind.as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        "image/avif" => "avif",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        "video/x-matroska" => "mkv",
        // Some servers do not say.
        "" | "application/octet-stream" | "binary/octet-stream" => {
            let path = url.split(['?', '#']).next()?.to_lowercase();
            let extension = path.rsplit('.').next()?;
            return walltone_protocol::IMAGE_EXTENSIONS
                .iter()
                .chain(walltone_protocol::VIDEO_EXTENSIONS)
                .find(|known| **known == extension)
                .copied();
        }
        _ => return None,
    };
    Some(known)
}

// ---- reading answers ----------------------------------------------------

/// Text or a number as text, because sites disagree about ids.
fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

fn size(value: &Value, width: &str, height: &str) -> Option<(u32, u32)> {
    let get = |key: &str| u32::try_from(value[key].as_u64()?).ok().filter(|n| *n > 0);
    Some((get(width)?, get(height)?))
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// Without entries that lack something essential.
fn usable(items: impl Iterator<Item = Item>) -> Vec<Item> {
    items
        .filter(|item| {
            !item.id.is_empty()
                && [&item.thumbnail, &item.download].iter().all(|url| url.starts_with("https://"))
        })
        .collect()
}

fn capitalized(text: &str) -> String {
    let mut chars = text.trim().chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn filters_have_unique_keys() {
        for provider in Provider::ALL {
            let mut keys: Vec<_> = provider.filters().iter().map(|f| f.key).collect();
            keys.sort_unstable();
            let count = keys.len();
            keys.dedup();
            assert_eq!(keys.len(), count, "{provider:?}");
        }
    }

    #[test]
    fn halves_of_a_site() {
        let both: Vec<_> = Provider::ALL.into_iter().filter(|p| p.has_both()).collect();
        assert_eq!(both.len(), 4);
        for one in both {
            let other = one.with_videos(!one.is_videos());
            assert_ne!(one, other);
            assert_eq!(other.with_videos(one.is_videos()), one);
            assert_eq!((one.title(), one.key()), (other.title(), other.key()));
            // Choices are taken along, so they have to mean the same.
            for filter in one.filters() {
                let same = other.filters().iter().find(|f| f.key == filter.key);
                assert!(same.is_none_or(|same| same.input == filter.input), "{}", filter.key);
            }
        }
        assert_eq!(Provider::Unsplash.with_videos(true), Provider::Unsplash);
    }

    #[test]
    fn nonsense_answers_give_no_results() {
        for provider in Provider::ALL {
            for body in ["null", "[]", "{}", r#"{"data":[{}],"photos":[1],"hits":[{"id":1}]}"#] {
                let page = provider.parse(&Query::default(), &serde_json::from_str(body).unwrap());
                assert_eq!(page.items, [], "{provider:?} {body}");
            }
        }
    }

    #[test]
    fn extensions() {
        assert_eq!(extension("image/jpeg; charset=binary", ""), Some("jpg"));
        assert_eq!(extension("", "https://a.b/c.PNG?x=1.zip"), Some("png"));
        assert_eq!(extension("text/html", "https://a.b/c.png"), None);
        assert_eq!(extension("", "https://a.b/c"), None);
    }

    #[test]
    fn ids_cannot_leave_the_folder() {
        assert_eq!(safe("../../etc/x.png"), "______etc_x_png");
        assert_eq!(safe(""), "_");
        let page = Provider::Wallhaven.parse(
            &Query::default(),
            &serde_json::json!({ "data": [{ "id": "8oxq2k", "path": "https://w.wallhaven.cc/a.jpg",
                "url": "https://wallhaven.cc/w/8oxq2k", "thumbs": { "large": "https://a.b/c.jpg" } }] }),
        );
        let mut item = page.items[0].clone();
        assert_eq!(item.file_name(), "wallhaven-8oxq2k");
        item.page = "https://www.pexels.com/photo/1/".into();
        item.name = "../A: \"misty\" forest?.".into();
        assert_eq!(item.file_name(), "A misty forest (pexels-8oxq2k)");
        item.name = "森".repeat(100);
        assert_eq!(item.file_name(), format!("{} (pexels-8oxq2k)", "森".repeat(40)));
    }

    fn serve(answers: Vec<&'static [u8]>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/file", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for answer in answers {
                let (mut connection, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    let count = connection.read(&mut buffer).unwrap();
                    request.extend_from_slice(&buffer[..count]);
                }
                connection.write_all(answer).unwrap();
                requests.push(String::from_utf8(request).unwrap());
            }
            requests
        });
        (address, server)
    }

    #[test]
    fn downloads_are_complete_or_absent() {
        let folder = std::env::temp_dir().join(format!("walltone-download-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let (url, server) = serve(vec![
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 10\r\nConnection: close\r\n\r\nabc",
            b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc",
            b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc",
        ]);
        let item = Item {
            id: "a/1".into(),
            name: "Forest".into(),
            kind: Kind::Image,
            thumbnail: String::new(),
            larger: None,
            download: url,
            page: String::new(),
            size: None,
            author: None,
            tags: Vec::new(),
            facts: None,
        };
        let (http, stop) = (Http::default(), Stop::default());
        let refused = || match http.download(&item, &folder, &stop, |_, _| ()) {
            Err(Problem::Other(problem)) => problem,
            other => panic!("{other:?}"),
        };
        assert!(refused().contains("404"));
        assert!(refused().contains("Forest"));
        assert!(refused().contains("text/html"));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);

        let mut last = (0, None);
        let path = http.download(&item, &folder, &stop, |a, b| last = (a, b)).unwrap();
        assert_eq!(path, folder.join("Forest (download-a_1).png"));
        assert_eq!(fs::read(&path).unwrap(), b"abc");
        assert_eq!(last, (3, Some(3)));
        let requests = server.join().unwrap();
        assert!(requests[0].to_lowercase().contains("user-agent: walltone/"));
        // The server is gone, so this can only be the file from before.
        assert_eq!(http.download(&item, &folder, &stop, |_, _| ()).unwrap(), path);
        fs::remove_dir_all(&folder).unwrap();
    }
}

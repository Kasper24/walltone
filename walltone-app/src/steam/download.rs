//! Gets the files of something in the workshop, like Steam's own program does.
//!
//! Steam tells which files there are, and how to read them. The files are cut
//! into chunks, which come from servers that anybody can ask, but are encrypted.

use super::login::Account;
use super::messages::{kind, Chunk, DepotKey, Details, GetDetails, GetKey, GetManifestCode};
use super::messages::{GetServers, Listed, Listing, ListingFacts, ManifestCode, Servers};
use super::{check, connect, decode, number, Connection, Failure, Steam};
use crate::api::{Problem, Stop};
use aes::cipher::{block_padding::Pkcs7, BlockCipherDecrypt, BlockModeDecrypt, KeyInit, KeyIvInit};
use base64::prelude::{Engine, BASE64_STANDARD};
use flate2::read::DeflateDecoder;
use prost::Message;
use sha1::{Digest, Sha1};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;

/// How many chunks to get at the same time.
const WORKERS: usize = 4;
/// How often to ask for the same thing, each time at another server.
const TRIES: usize = 5;
/// For one chunk, or the list of them.
const PATIENCE: Duration = Duration::from_secs(60);
/// Steam cuts files into pieces of about one MiB.
const LARGEST_CHUNK: u32 = 16 << 20;
const LARGEST_LIST: u64 = 64 << 20;

const IS_FOLDER: u32 = 64;
const IS_LINK: u32 = 512;

/// All that is needed to get the files.
struct Plan {
    /// Addresses of servers, the best one first.
    servers: Vec<String>,
    depot: u32,
    key: [u8; 32],
    manifest: u64,
    /// Only good for a few minutes.
    code: u64,
}

impl Steam {
    /// Puts the files into `folder`, which should not be there yet. Calls `progress`
    /// with the share that has arrived. A guest can only do this for a few games.
    #[allow(clippy::too_many_arguments)]
    pub fn download(
        &self,
        http: &ureq::Agent,
        account: Option<&Account>,
        (app, id): (u32, u64),
        folder: &Path,
        stop: &Stop,
        progress: &mut dyn FnMut(f32),
    ) -> Result<(), Problem> {
        let plan = self.with(|| connect(http, account), |steam| plan(steam, app, id))?;
        fetch(http, &plan, folder, stop, progress)
    }
}

fn plan(steam: &mut Connection, app: u32, id: u64) -> Result<Plan, Failure> {
    let refused = |why: &str| Failure::Refused(why.into());
    let details: Details =
        steam.call("PublishedFile.GetDetails#1", &GetDetails { ids: vec![id] })?;
    let file = details.files.first().filter(|file| file.result == 1 && file.app == app);
    let file = file.ok_or_else(|| refused("Steam does not have this wallpaper any more."))?;
    if file.manifest == 0 {
        return Err(refused("Steam has no files for this wallpaper."));
    }

    // The files of the workshop are in a depot that has the number of the app.
    let depot = app;
    let question = GetKey { depot, app };
    let answer = steam.ask((kind::GET_KEY, kind::KEY), "", &question)?;
    let DepotKey { result, key } = decode(&answer.body)?;
    if !matches!(result, Some(1 | 3 | 10 | 16 | 20 | 84)) {
        return Err(refused(
            "Steam did not hand it over. The account has to own Wallpaper Engine.",
        ));
    }
    check(result, "")?;
    let key = key.try_into().map_err(|_| Failure::lost("it sent something unexpected"))?;

    let manifest = file.manifest;
    let question = GetManifestCode { app, depot, manifest, branch: "public".into() };
    let ManifestCode { code } =
        steam.call("ContentServerDirectory.GetManifestRequestCode#1", &question)?;
    if code == 0 {
        return Err(refused("Steam did not hand over this wallpaper."));
    }

    let question = GetServers { most: 20 };
    let found: Servers =
        steam.call("ContentServerDirectory.GetServersForSteamPipe#1", &question)?;
    let servers = addresses(found, app);
    if servers.is_empty() {
        return Err(refused("Steam did not name a server to download from."));
    }
    Ok(Plan { servers, depot, key, manifest, code })
}

fn addresses(found: Servers, app: u32) -> Vec<String> {
    let usable = found.servers.into_iter().filter(|server| {
        matches!(server.kind.as_str(), "SteamCache" | "CDN")
            && !server.only_china
            && !matches!(server.https.as_str(), "unavailable" | "none")
            && (server.apps.is_empty() || server.apps.contains(&app))
    });
    usable
        .map(|server| if server.name.is_empty() { server.host } else { server.name })
        .filter(|name| !name.is_empty())
        .map(|name| format!("https://{name}"))
        .collect()
}

// ---- files ----------------------------------------------------------------

/// Servers that all have the same.
struct Mirrors<'a> {
    http: &'a ureq::Agent,
    servers: &'a [String],
    /// The one that worked last.
    current: AtomicUsize,
}

impl Mirrors<'_> {
    /// Something that `read` cannot make sense of may be fine at another server.
    fn get<T>(
        &self,
        path: &str,
        limit: u64,
        stop: &Stop,
        read: impl Fn(Vec<u8>) -> Result<T, String>,
    ) -> Result<T, Problem> {
        let mut last = String::new();
        for _ in 0..TRIES {
            if stop.is_set() {
                return Err(Problem::Stopped);
            }
            let current = self.current.load(Ordering::Relaxed);
            let server = &self.servers[current % self.servers.len()];
            match self.get_from(&format!("{server}{path}"), limit).and_then(&read) {
                Ok(result) => return Ok(result),
                Err(error) => last = error,
            }
            // Unless somebody else has done so in the meantime.
            let (next, order) = (current + 1, Ordering::Relaxed);
            let _ = self.current.compare_exchange(current, next, order, order);
        }
        Err(Problem::Other(format!("Could not download from Steam: {last}")))
    }

    fn get_from(&self, url: &str, limit: u64) -> Result<Vec<u8>, String> {
        let request = self.http.get(url).config().timeout_global(Some(PATIENCE)).build();
        let mut response = request.call().map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("the server answered with error {}", response.status().as_u16()));
        }
        response.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| e.to_string())
    }
}

fn fetch(
    http: &ureq::Agent,
    plan: &Plan,
    folder: &Path,
    stop: &Stop,
    progress: &mut dyn FnMut(f32),
) -> Result<(), Problem> {
    let mirrors = Mirrors { http, servers: &plan.servers, current: AtomicUsize::new(0) };
    let Plan { depot, key, manifest, code, .. } = plan;
    let path = format!("/depot/{depot}/manifest/{manifest}/5/{code}");
    let files = mirrors.get(&path, LARGEST_LIST, stop, |list| read_list(&list, *manifest, key))?;

    let failed = |path: &Path, error: std::io::Error| {
        Problem::Other(format!("Could not write {}: {error}", path.display()))
    };
    let mut chunks = Vec::new();
    for file in &files {
        let path = folder.join(inside(&file.name)?);
        let parent = if file.flags & IS_FOLDER != 0 { Some(&*path) } else { path.parent() };
        fs::create_dir_all(parent.unwrap_or(folder)).map_err(|e| failed(&path, e))?;
        if file.flags & (IS_FOLDER | IS_LINK) != 0 {
            continue;
        }
        File::create(&path).and_then(|f| f.set_len(file.size)).map_err(|e| failed(&path, e))?;
        for chunk in &file.chunks {
            let end = chunk.offset.checked_add(chunk.size.into());
            if chunk.size > LARGEST_CHUNK || end.is_none_or(|end| end > file.size) {
                return Err(Problem::Other("Steam sent a list that makes no sense.".into()));
            }
            chunks.push((path.clone(), chunk));
        }
    }

    let total: u64 = chunks.iter().map(|(_, chunk)| u64::from(chunk.size)).sum();
    let work = |(path, chunk): &(PathBuf, &Chunk)| {
        let name: String = chunk.sha.iter().map(|byte| format!("{byte:02x}")).collect();
        let address = format!("/depot/{depot}/chunk/{name}");
        // What is packed can be a bit larger if there is nothing to gain.
        let limit = u64::from(LARGEST_CHUNK) * 2;
        let data = mirrors.get(&address, limit, stop, |data| read_chunk(&data, chunk, key))?;
        let write = || {
            let mut file = File::options().write(true).open(path)?;
            file.seek(SeekFrom::Start(chunk.offset))?;
            file.write_all(&data)
        };
        write().map_err(|error| failed(path, error))
    };
    let (next, over) = (AtomicUsize::new(0), AtomicBool::new(false));
    let (sender, results) = channel();
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(chunks.len()) {
            let sender = sender.clone();
            let (next, over, chunks, work) = (&next, &over, &chunks, &work);
            scope.spawn(move || {
                while !over.load(Ordering::Relaxed) {
                    let Some(chunk) = chunks.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    let _ = sender.send(work(chunk).map(|()| chunk.1.size));
                }
            });
        }
        drop(sender);
        let mut done = 0;
        let mut result = Ok(());
        for size in results {
            match size {
                Ok(size) => {
                    done += u64::from(size);
                    progress(done as f32 / total.max(1) as f32);
                }
                Err(problem) => {
                    over.store(true, Ordering::Relaxed);
                    // The first one is what the others come from.
                    result = result.and(Err(problem));
                }
            }
        }
        result
    })
}

/// Names come from strangers, so they do not get to leave the folder.
fn inside(name: &str) -> Result<PathBuf, Problem> {
    let mut path = PathBuf::new();
    for part in name.split(['/', '\\']) {
        let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
        // Windows takes these for devices, whatever comes after the dot.
        let is_device = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
            || ((stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.len() == 4
                && stem.ends_with(|c: char| c.is_ascii_digit()));
        // This includes "." and "..", and nothing at all.
        let is_odd = part.trim_end_matches(['.', ' ']).len() != part.len()
            || part.is_empty()
            || part.contains(|c: char| c.is_control() || c == ':');
        if is_device || is_odd {
            return Err(Problem::Other(format!(
                "This wallpaper has a file with an odd name: {name:?}"
            )));
        }
        path.push(part);
    }
    Ok(path)
}

// ---- formats --------------------------------------------------------------

/// The files that a manifest lists.
fn read_list(packed: &[u8], manifest: u64, key: &[u8; 32]) -> Result<Vec<Listed>, String> {
    let odd = || "the list of files makes no sense".to_string();
    let list = unzip(packed, LARGEST_LIST)?;
    let mut rest = &list[..];
    let (mut listing, mut facts) = (None, None);
    loop {
        let part = number(&mut rest).ok_or_else(odd)?;
        if part == 0x32c4_15ab {
            break;
        }
        let length = number(&mut rest).ok_or_else(odd)? as usize;
        let (body, others) = rest.split_at_checked(length).ok_or_else(odd)?;
        rest = others;
        match part {
            0x71f6_17d0 => listing = Some(Listing::decode(body).map_err(|_| odd())?),
            0x1f48_12be => facts = Some(ListingFacts::decode(body).map_err(|_| odd())?),
            // There is a signature as well.
            _ => {}
        }
    }
    let (Some(Listing { mut files }), Some(facts)) = (listing, facts) else { return Err(odd()) };
    if facts.manifest != manifest {
        return Err(odd());
    }
    if facts.encrypted {
        for file in &mut files {
            // They are broken into lines.
            file.name.retain(|c| !c.is_whitespace());
            let name = BASE64_STANDARD.decode(&file.name).map_err(|_| odd())?;
            file.name = String::from_utf8(decrypt(&name, key)?).map_err(|_| odd())?;
        }
    }
    for file in &mut files {
        file.name.truncate(file.name.trim_end_matches('\0').len());
    }
    Ok(files)
}

fn read_chunk(data: &[u8], chunk: &Chunk, key: &[u8; 32]) -> Result<Vec<u8>, String> {
    let data = unpack(&decrypt(data, key)?, chunk.size)?;
    if Sha1::digest(&data)[..] != chunk.sha[..] {
        return Err("a part of it arrived damaged".into());
    }
    Ok(data)
}

/// The first block is what the others start with, and is encrypted on its own.
fn decrypt(data: &[u8], key: &[u8; 32]) -> Result<Vec<u8>, String> {
    let odd = "it cannot be decrypted";
    let (start, rest) = data.split_first_chunk::<16>().ok_or(odd)?;
    let mut start = (*start).into();
    aes::Aes256::new(key.into()).decrypt_block(&mut start);
    cbc::Decryptor::<aes::Aes256>::new(key.into(), &start)
        .decrypt_padded_vec::<Pkcs7>(rest)
        .map_err(|_| odd.into())
}

/// Tells how a chunk was packed by how it starts.
fn unpack(data: &[u8], size: u32) -> Result<Vec<u8>, String> {
    let odd = || "it cannot be unpacked".to_string();
    // One more shows that there is too much.
    let limit = u64::from(size) + 1;
    let mut all = Vec::with_capacity(size as usize);
    if let Some(rest) = data.strip_prefix(b"VSZa") {
        // A checksum before, and that, the size and "zsv" after it.
        let end = rest.len().checked_sub(15).filter(|end| *end >= 4).ok_or_else(odd)?;
        let from = ruzstd::decoding::StreamingDecoder::new(&rest[4..end]).map_err(|_| odd())?;
        from.take(limit).read_to_end(&mut all).map_err(|_| odd())?;
    } else if let Some(rest) = data.strip_prefix(b"VZa") {
        // The same, with "zv".
        let end = rest.len().checked_sub(10).filter(|end| *end >= 4).ok_or_else(odd)?;
        let options = lzma_rs::decompress::Options {
            unpacked_size: lzma_rs::decompress::UnpackedSize::UseProvided(Some(size.into())),
            memlimit: Some(LARGEST_CHUNK as usize),
            allow_incomplete: false,
        };
        lzma_rs::lzma_decompress_with_options(&mut &rest[4..end], &mut all, &options)
            .map_err(|_| odd())?;
    } else {
        all = unzip(data, limit)?;
    }
    if all.len() != size as usize {
        return Err(odd());
    }
    Ok(all)
}

/// The only file in an archive.
fn unzip(data: &[u8], limit: u64) -> Result<Vec<u8>, String> {
    let odd = || "it is no archive".to_string();
    let head = data.get(..30).filter(|head| head.starts_with(b"PK\x03\x04")).ok_or_else(odd)?;
    let short = |at: usize| usize::from(u16::from_le_bytes([head[at], head[at + 1]]));
    let body = data.get(30 + short(26) + short(28)..).ok_or_else(odd)?;
    let mut all = Vec::new();
    match short(8) {
        0 => {
            let size = number(&mut &head[18..]).ok_or_else(odd)? as usize;
            all.extend(body.get(..size).ok_or_else(odd)?);
        }
        8 => {
            let from = DeflateDecoder::new(body);
            from.take(limit).read_to_end(&mut all).map_err(|_| odd())?;
        }
        _ => return Err(odd()),
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::super::messages::Server;
    use super::*;
    use aes::cipher::{BlockCipherEncrypt, BlockModeEncrypt};
    use flate2::{write::DeflateEncoder, Compression};
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    const KEY: [u8; 32] = [7; 32];

    fn encrypt(data: &[u8]) -> Vec<u8> {
        let start = [9; 16];
        let mut first = start.into();
        aes::Aes256::new(&KEY.into()).encrypt_block(&mut first);
        let rest = cbc::Encryptor::<aes::Aes256>::new(&KEY.into(), &start.into())
            .encrypt_padded_vec::<Pkcs7>(data);
        [&first[..], &rest].concat()
    }

    fn zip(data: &[u8]) -> Vec<u8> {
        let mut body = DeflateEncoder::new(Vec::new(), Compression::fast());
        body.write_all(data).unwrap();
        let mut head = [0; 30];
        head[..4].copy_from_slice(b"PK\x03\x04");
        head[8] = 8;
        head[26] = 1;
        [&head[..], b"z", &body.finish().unwrap()].concat()
    }

    fn lzma(data: &[u8]) -> Vec<u8> {
        let mut body = Vec::new();
        let unpacked_size = lzma_rs::compress::UnpackedSize::SkipWritingToHeader;
        let options = lzma_rs::compress::Options { unpacked_size };
        lzma_rs::lzma_compress_with_options(&mut &data[..], &mut body, &options).unwrap();
        [b"VZa....", &body[..], b"....SIZEzv"].concat()
    }

    fn zstd(data: &[u8]) -> Vec<u8> {
        let level = ruzstd::encoding::CompressionLevel::Fastest;
        let body = ruzstd::encoding::compress_to_vec(data, level);
        [b"VSZa....", &body[..], b"....SIZE....zsv"].concat()
    }

    fn chunk(data: &[u8], offset: u64) -> Chunk {
        Chunk { sha: Sha1::digest(data).to_vec(), offset, size: data.len() as u32 }
    }

    fn file(name: &str, flags: u32, chunks: Vec<Chunk>) -> Listed {
        // In lines, as Steam does it.
        let mut name = BASE64_STANDARD.encode(encrypt(format!("{name}\0").as_bytes()));
        name.insert(5, '\n');
        let size = chunks.iter().map(|chunk| u64::from(chunk.size)).sum();
        Listed { name, size, flags, chunks }
    }

    fn list(manifest: u64, files: Vec<Listed>) -> Vec<u8> {
        let mut all = Vec::new();
        for (kind, body) in [
            (0x71f6_17d0_u32, Listing { files }.encode_to_vec()),
            (0x1f48_12be, ListingFacts { manifest, encrypted: true }.encode_to_vec()),
            (0x1b81_b817, vec![1, 2, 3]),
        ] {
            all.extend(kind.to_le_bytes());
            all.extend((body.len() as u32).to_le_bytes());
            all.extend(body);
        }
        all.extend(0x32c4_15ab_u32.to_le_bytes());
        zip(&all)
    }

    /// Has these files, for as long as the tests run.
    fn server(files: HashMap<String, Vec<u8>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = BufReader::new(stream.unwrap());
                let mut head = String::new();
                while stream.read_line(&mut head).unwrap() > 2 {}
                let file = files.get(head.split(' ').nth(1).unwrap());
                let (status, body) = file.map_or(("404 No", &[][..]), |file| ("200 OK", file));
                let length = body.len();
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n"
                );
                let _ = stream.get_mut().write_all(&[head.as_bytes(), body].concat());
            }
        });
        address
    }

    /// One wallpaper, with `files` in its list.
    fn plan(files: Vec<Listed>, chunks: &[(&Chunk, Vec<u8>)]) -> Plan {
        let mut have = HashMap::from([("/depot/5/manifest/6/5/7".to_string(), list(6, files))]);
        for (chunk, data) in chunks {
            let name: String = chunk.sha.iter().map(|byte| format!("{byte:02x}")).collect();
            have.insert(format!("/depot/5/chunk/{name}"), data.clone());
        }
        // The first one has nothing, and the second one only has damaged files.
        let damaged = have.keys().map(|name| (name.clone(), encrypt(b"what?"))).collect();
        let servers = vec![server(HashMap::new()), server(damaged), server(have)];
        Plan { servers, depot: 5, key: KEY, manifest: 6, code: 7 }
    }

    fn run(plan: &Plan, name: &str, stop: &Stop) -> (Result<(), Problem>, PathBuf, Vec<f32>) {
        let folder =
            std::env::temp_dir().join(format!("walltone-download-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        // Without the proxy that other tests set.
        let http = ureq::Agent::config_builder().proxy(None).http_status_as_error(false).build();
        let mut shares = Vec::new();
        let result = fetch(&http.into(), plan, &folder, stop, &mut |share| shares.push(share));
        (result, folder, shares)
    }

    #[test]
    fn files_are_put_together() {
        let (a, b, c) = (vec![b'a'; 5000], vec![b'b'; 3000], b"{}".to_vec());
        let (first, second, third) = (chunk(&a, 0), chunk(&b, 5000), chunk(&c, 0));
        let files = vec![
            file("materials", IS_FOLDER, Vec::new()),
            file("materials\\deep\\big.tex", 0, vec![second.clone(), first.clone()]),
            file("project.json", 0, vec![third.clone()]),
            file("empty", 0, Vec::new()),
            file("link", IS_LINK, Vec::new()),
        ];
        let chunks = [
            (&first, encrypt(&lzma(&a))),
            (&second, encrypt(&zstd(&b))),
            (&third, encrypt(&zip(&c))),
        ];
        let (result, folder, shares) = run(&plan(files, &chunks), "whole", &Stop::default());
        assert_eq!(result, Ok(()));
        let read = |name: &str| fs::read(folder.join(name)).unwrap();
        assert_eq!(read("materials/deep/big.tex"), [a, b].concat());
        assert_eq!(read("project.json"), c);
        assert_eq!(read("empty"), b"");
        assert!(!folder.join("link").exists());
        assert_eq!((shares.len(), shares.last()), (3, Some(&1.0)));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn things_that_go_wrong() {
        let data = b"nobody has this".to_vec();
        let missing = chunk(&data, 0);
        let files = || vec![file("a", 0, vec![missing.clone()])];
        let (result, folder, _) = run(&plan(files(), &[]), "missing", &Stop::default());
        assert!(matches!(result, Err(Problem::Other(why)) if why.contains("Could not download")));
        // Not what it says it is.
        let wrong = encrypt(&zip(b"nobody has THIS"));
        let (result, ..) = run(&plan(files(), &[(&missing, wrong)]), "missing", &Stop::default());
        assert!(matches!(result, Err(Problem::Other(_))));

        let stop = Stop::default();
        stop.set();
        let (result, ..) = run(&plan(files(), &[]), "missing", &stop);
        assert_eq!(result, Err(Problem::Stopped));

        // A chunk behind the end of its file.
        let mut odd = file("a", 0, vec![chunk(&data, 1)]);
        odd.size = data.len() as u64;
        let (result, ..) = run(&plan(vec![odd], &[]), "missing", &Stop::default());
        assert!(matches!(result, Err(Problem::Other(why)) if why.contains("no sense")));
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn nothing_gets_out_of_the_folder() {
        assert_eq!(inside("a\\b/c d.png"), Ok(PathBuf::from("a").join("b").join("c d.png")));
        assert_eq!(inside(".hidden"), Ok(".hidden".into()));
        for name in [
            "",
            "/etc/passwd",
            "..",
            "a/../../b",
            "..\\b",
            "a//b",
            "a/.",
            "C:\\b",
            "C:b",
            "a\0b",
            "a.",
            "a ",
            "a/ ",
            "NUL",
            "con.txt",
            "a/com1.json",
            "\\\\server\\b",
        ] {
            assert!(inside(name).is_err(), "{name:?}");
        }
        assert!(inside("common.json").is_ok() && inside("console").is_ok());
    }

    #[test]
    fn damaged_data_is_refused() {
        let data = vec![b'x'; 1000];
        for packed in [lzma(&data), zstd(&data), zip(&data)] {
            assert_eq!(unpack(&packed, 1000), Ok(data.clone()));
            for length in 0..packed.len() - 16 {
                assert!(unpack(&packed[..length], 1000).is_err(), "{length}");
            }
            let packed = encrypt(&packed);
            assert!(read_chunk(&packed, &chunk(&data, 0), &KEY).is_ok());
            assert!(read_chunk(&packed, &chunk(&data, 0), &[8; 32]).is_err());
            assert!(read_chunk(&packed[..40], &chunk(&data, 0), &KEY).is_err());
            for size in [0, 999, 1001] {
                let wrong = Chunk { size, ..chunk(&data, 0) };
                assert!(read_chunk(&packed, &wrong, &KEY).is_err(), "{size}");
            }
        }
        let whole = list(6, vec![file("a", 0, Vec::new())]);
        assert_eq!(read_list(&whole, 6, &KEY).unwrap()[0].name, "a");
        assert!(read_list(&whole, 5, &KEY).is_err(), "another one");
        assert!(read_list(&whole, 6, &[8; 32]).is_err(), "a wrong key");
        for length in 0..whole.len() - 8 {
            assert!(read_list(&whole[..length], 6, &KEY).is_err(), "{length}");
        }
    }

    #[test]
    fn picking_servers() {
        let server = |name: &str, change: fn(&mut Server)| {
            let mut server = Server { kind: "CDN".into(), host: name.into(), ..Server::default() };
            change(&mut server);
            server
        };
        let servers = vec![
            server("a", |s| s.kind = "OpenCache".into()),
            server("b", |s| s.only_china = true),
            server("c", |s| s.https = "unavailable".into()),
            server("d", |s| s.apps = vec![1]),
            server("e", |s| s.name = "e.example".into()),
            server("f", |s| s.apps = vec![1, 5]),
            server("", |_| ()),
        ];
        let found = addresses(Servers { servers }, 5);
        assert_eq!(found, ["https://e.example", "https://f"]);
    }
}

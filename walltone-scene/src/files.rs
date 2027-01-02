//! Where a scene's files come from: its package, then Wallpaper Engine's own assets.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::{Error, Result};

/// A set of files. Paths are relative and use `/`.
pub trait Files: Sync {
    fn read(&self, path: &str) -> Option<Cow<'_, [u8]>>;

    fn json(&self, path: &str) -> Result<serde_json::Value> {
        let bytes = self.read(path).ok_or_else(|| Error::new(format!("{path} is missing")))?;
        crate::json::parse(&bytes).map_err(|e| e.within(path))
    }
}

/// A `scene.pkg`. Only its table of contents stays in memory.
pub struct Package {
    file: Mutex<File>,
    entries: HashMap<String, Entry>,
}

#[derive(Clone, Copy)]
struct Entry {
    offset: u64,
    len: u32,
}

/// Longest file name and most files that are still believable.
const MAX_NAME: u32 = 4096;
const MAX_FILES: u32 = 1 << 20;

impl Package {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut r = BufReader::new(file);
        let tag = text(&mut r)?;
        if !tag.starts_with("PKGV") {
            return Err(Error::new("not a wallpaper package"));
        }
        let count = u32(&mut r)?;
        if count > MAX_FILES {
            return Err(Error::new(format!("package claims to hold {count} files")));
        }
        let mut entries = HashMap::new();
        for _ in 0..count {
            let name = text(&mut r)?;
            entries.insert(name, Entry { offset: u32(&mut r)?.into(), len: u32(&mut r)? });
        }
        let start = r.stream_position()?;
        for (name, entry) in &mut entries {
            entry.offset += start;
            if entry.offset + u64::from(entry.len) > size {
                return Err(Error::new(format!("{name} is cut off, the package is incomplete")));
            }
        }
        Ok(Package { file: Mutex::new(r.into_inner()), entries })
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }
}

impl Files for Package {
    fn read(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        // Written on Windows, where the case of a name doesn't matter.
        let entry = self.entries.get(path).or_else(|| {
            let same = |name: &&String| name.eq_ignore_ascii_case(path);
            self.entries.keys().find(same).and_then(|name| self.entries.get(name))
        })?;
        let mut data = vec![0; entry.len as usize];
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        file.seek(SeekFrom::Start(entry.offset)).ok()?;
        file.read_exact(&mut data).ok()?;
        Some(Cow::Owned(data))
    }
}

fn u32(r: &mut impl Read) -> Result<u32> {
    let mut b = [0; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn text(r: &mut impl Read) -> Result<String> {
    let len = u32(r)?;
    if len > MAX_NAME {
        return Err(Error::new("not a wallpaper package"));
    }
    let mut b = vec![0; len as usize];
    r.read_exact(&mut b)?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}

/// A plain directory, such as Wallpaper Engine's `assets`.
pub struct Folder(pub PathBuf);

impl Files for Folder {
    fn read(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        // Names come from downloaded wallpapers, so they must not lead out of the folder.
        let inside = |part: &str| !matches!(part, "" | "." | "..") && !part.contains(['\\', ':']);
        if !path.split('/').all(inside) {
            return None;
        }
        std::fs::read(self.0.join(path)).ok().map(Cow::Owned)
    }
}

/// Several sets of files; the first that has a file wins.
pub struct Layers<'a>(pub Vec<&'a dyn Files>);

impl Files for Layers<'_> {
    fn read(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        self.0.iter().find_map(|files| files.read(path))
    }
}

/// Files held in memory.
#[derive(Default)]
pub struct Memory(pub HashMap<String, Vec<u8>>);

impl Memory {
    pub fn insert(&mut self, path: impl Into<String>, content: impl Into<Vec<u8>>) {
        self.0.insert(path.into(), content.into());
    }
}

impl Files for Memory {
    fn read(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        self.0.get(path).map(|v| Cow::Borrowed(v.as_slice()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = b"\x08\0\0\0PKGV0023".to_vec();
        out.extend((files.len() as u32).to_le_bytes());
        let mut offset = 0u32;
        for (name, data) in files {
            out.extend((name.len() as u32).to_le_bytes());
            out.extend(name.as_bytes());
            out.extend(offset.to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            offset += data.len() as u32;
        }
        files.iter().for_each(|(_, data)| out.extend(*data));
        out
    }

    fn open(name: &str, bytes: &[u8]) -> Result<Package> {
        let path = std::env::temp_dir().join(format!("walltone-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let package = Package::open(&path);
        let _ = std::fs::remove_file(path);
        package
    }

    #[test]
    fn reads_files_from_a_package() {
        let bytes = package(&[("scene.json", b"{}"), ("materials/Sky.tex", b"sky")]);
        let p = open("whole.pkg", &bytes).unwrap();
        assert_eq!(p.read("scene.json").unwrap().as_ref(), b"{}");
        assert_eq!(p.read("materials/sky.tex").unwrap().as_ref(), b"sky");
        assert!(p.read("nothing").is_none());
    }

    #[test]
    fn refuses_a_package_that_is_cut_off() {
        let bytes = package(&[("scene.json", b"{\"a\": 1}")]);
        for len in 0..bytes.len() {
            assert!(open("cut.pkg", &bytes[..len]).is_err(), "{len} bytes");
        }
        assert!(open("other.pkg", b"\xff\xff\xff\xffnonsense").is_err());
    }

    #[test]
    fn stays_inside_its_folder() {
        let files = Folder(std::env::temp_dir());
        for path in ["../etc/passwd", "a/../../b", "/etc/passwd", "a\\..\\b", "C:/x", ""] {
            assert!(files.read(path).is_none(), "{path}");
        }
    }
}

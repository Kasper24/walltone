//! Files that somebody drags onto the window.

use crate::library::{self, Kind};
use crate::settings::Sources;
use std::fs;
use std::path::{Path, PathBuf};
use walltone_protocol::{IMAGE_EXTENSIONS, VIDEO_EXTENSIONS};

/// What has become of them.
#[derive(Debug, Default, PartialEq)]
pub struct Imported {
    /// Where they are now.
    pub files: Vec<(Kind, PathBuf)>,
    /// Folders to look for wallpapers in from now on.
    pub folders: Vec<(Kind, PathBuf)>,
    pub problems: Vec<String>,
}

/// Where single files go, from the internet or from elsewhere on this computer.
pub fn folder(kind: Kind, wishes: &crate::settings::SaveTo) -> PathBuf {
    let wish = match kind {
        Kind::Video => &wishes.videos,
        _ => &wishes.images,
    };
    let wish = library::expand_home(wish.trim());
    if wish.is_absolute() {
        wish
    } else {
        usual_folder(kind)
    }
}

/// Easy to find without this program too.
pub fn usual_folder(kind: Kind) -> PathBuf {
    let (folder, name) = match kind {
        Kind::Video => (dirs::video_dir(), "Videos"),
        _ => (dirs::picture_dir(), "Pictures"),
    };
    let folder = folder.unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(name));
    folder.join("Walltone")
}

/// Copies files, because they may come from a place that is cleaned up later.
/// Folders stay where they are.
pub fn import(paths: &[PathBuf], sources: &Sources, folder: impl Fn(Kind) -> PathBuf) -> Imported {
    let mut imported = Imported::default();
    for path in paths {
        if path.is_dir() {
            let kinds = kinds_in(path, 0);
            if kinds.is_empty() {
                imported.problems.push(format!("There are no wallpapers in {}.", path.display()));
            }
            imported.folders.extend(kinds.into_iter().map(|kind| (kind, path.clone())));
            continue;
        }
        let Some(kind) = kind_of(path) else {
            let problem = format!("{} is neither an image nor a video.", path.display());
            imported.problems.push(problem);
            continue;
        };
        let known = match kind {
            Kind::Video => &sources.video_folders,
            _ => &sources.image_folders,
        };
        if known.iter().any(|known| path.starts_with(library::expand_home(known))) {
            imported.files.push((kind, path.clone()));
            continue;
        }
        let folder = folder(kind);
        match copy(path, &folder) {
            Ok(copy) => {
                imported.files.push((kind, copy));
                let folder = (kind, folder);
                if !imported.folders.contains(&folder) {
                    imported.folders.push(folder);
                }
            }
            Err(error) => {
                imported.problems.push(format!("Could not copy {}: {error}", path.display()));
            }
        }
    }
    imported
}

fn kind_of(path: &Path) -> Option<Kind> {
    let extension = path.extension()?.to_string_lossy().to_lowercase();
    let is = |list: &[&str]| list.contains(&extension.as_str());
    match () {
        () if is(IMAGE_EXTENSIONS) => Some(Kind::Image),
        () if is(VIDEO_EXTENSIONS) => Some(Kind::Video),
        () => None,
    }
}

fn kinds_in(folder: &Path, depth: u32) -> Vec<Kind> {
    let mut kinds = Vec::new();
    for path in fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()) {
        let found = if path.join("project.json").is_file() {
            // They are only looked for right inside of a folder.
            if depth == 0 {
                vec![Kind::Project]
            } else {
                Vec::new()
            }
        } else if path.is_dir() && depth < 12 {
            kinds_in(&path, depth + 1).into_iter().filter(|k| *k != Kind::Project).collect()
        } else {
            kind_of(&path).into_iter().collect()
        };
        for kind in found {
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
    }
    kinds
}

/// Never replaces another file, and does not keep the same one twice.
fn copy(file: &Path, folder: &Path) -> std::io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let extension = file.extension().unwrap_or_default().to_string_lossy();
    for number in 1.. {
        let name = match number {
            1 => format!("{stem}.{extension}"),
            _ => format!("{stem} {number}.{extension}"),
        };
        let target = folder.join(name);
        // Fails if there is something already.
        match fs::File::options().write(true).create_new(true).open(&target) {
            Ok(mut output) => {
                let copied = fs::File::open(file)
                    .and_then(|mut input| std::io::copy(&mut input, &mut output));
                if let Err(error) = copied {
                    let _ = fs::remove_file(&target);
                    return Err(error);
                }
                return Ok(target);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if same(file, &target)? {
                    return Ok(target);
                }
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!("there is always another number")
}

fn same(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::io::{BufReader, Read};
    let (a, b) = (fs::File::open(a)?, fs::File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (BufReader::new(a).bytes(), BufReader::new(b).bytes());
    loop {
        match (a.next().transpose()?, b.next().transpose()?) {
            (None, None) => return Ok(true),
            (a, b) if a != b => return Ok(false),
            _ => {}
        }
    }
}

/// The files in a list of addresses, as defined by RFC 2483.
#[cfg(any(target_os = "linux", test))]
fn paths(list: &str) -> Vec<PathBuf> {
    let path = |line: &str| {
        let rest = line.trim().strip_prefix("file://")?;
        // There may be the name of this computer.
        let mut bytes = rest[rest.find('/')?..].bytes();
        let mut path = Vec::new();
        while let Some(byte) = bytes.next() {
            path.push(match byte {
                b'%' => {
                    let digit = |byte: Option<u8>| (byte? as char).to_digit(16);
                    (digit(bytes.next())? * 16 + digit(bytes.next())?) as u8
                }
                byte => byte,
            });
        }
        Some(PathBuf::from(String::from_utf8(path).ok()?))
    };
    list.lines().filter_map(path).collect()
}

/// The window library does not tell about files on Wayland, so this listens on the
/// same connection.
#[cfg(target_os = "linux")]
pub mod wayland {
    use crate::events::{Event, Jobs};
    use rustix::event::{poll, PollFd, PollFlags, Timespec};
    use std::io::Read;
    use std::os::fd::{AsFd, OwnedFd};
    use std::thread::JoinHandle;
    use std::time::Duration;
    use wayland_client::backend::Backend;
    use wayland_client::protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::{DndAction, WlDataDeviceManager},
        wl_data_offer::{self, WlDataOffer},
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
    };
    use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle};

    const FILES: &str = "text/uri-list";

    /// Listens until it is dropped, which has to happen before the window is gone.
    pub struct Listener {
        stop: Option<OwnedFd>,
        thread: Option<JoinHandle<()>>,
    }

    impl Listener {
        /// # Safety
        /// `display` has to be a `wl_display` that lives longer than this.
        pub unsafe fn new(display: *mut std::ffi::c_void, jobs: Jobs) -> Option<Self> {
            let backend = unsafe { Backend::from_foreign_display(display.cast()) };
            let connection = Connection::from_backend(backend);
            let (stopped, stop) = rustix::pipe::pipe().ok()?;
            let thread = std::thread::spawn(move || {
                // Without it nothing can be dropped here, and all else works.
                let _ = listen(&connection, &stopped, jobs);
            });
            Some(Self { stop: Some(stop), thread: Some(thread) })
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            // Closing its end wakes the thread up.
            self.stop = None;
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    struct State {
        jobs: Jobs,
        stopped: OwnedFd,
        seat: Option<WlSeat>,
        manager: Option<WlDataDeviceManager>,
        /// What is above the window, if it is files.
        files: Option<WlDataOffer>,
        /// Kinds of data that the newest offer has.
        offers_files: bool,
    }

    fn listen(
        connection: &Connection,
        stopped: &OwnedFd,
        jobs: Jobs,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut queue = connection.new_event_queue();
        let handle = queue.handle();
        connection.display().get_registry(&handle, ());
        let mut state = State {
            jobs,
            stopped: stopped.try_clone()?,
            seat: None,
            manager: None,
            files: None,
            offers_files: false,
        };
        let mut device = None;
        loop {
            queue.dispatch_pending(&mut state)?;
            if let (None, Some(seat), Some(manager)) = (&device, &state.seat, &state.manager) {
                device = Some(manager.get_data_device(seat, &handle, ()));
            }
            queue.flush()?;
            let Some(guard) = queue.prepare_read() else { continue };
            let socket = guard.connection_fd();
            let mut ready =
                [PollFd::new(&socket, PollFlags::IN), PollFd::new(stopped, PollFlags::IN)];
            match poll(&mut ready, None) {
                Err(rustix::io::Errno::INTR) => continue,
                result => result?,
            };
            if !ready[1].revents().is_empty() {
                break;
            }
            guard.read()?;
        }
        if let Some(device) = device.filter(|device| device.version() >= 2) {
            device.release();
        }
        Ok(queue.flush()?)
    }

    /// Reads what the other program sends, which may never finish.
    fn receive(offer: &WlDataOffer, connection: &Connection, stopped: &OwnedFd) -> Option<String> {
        const LIMIT: usize = 1 << 20;
        let (reader, writer) = rustix::pipe::pipe().ok()?;
        offer.receive(FILES.into(), writer.as_fd());
        drop(writer);
        connection.flush().ok()?;
        let mut reader = std::fs::File::from(reader);
        let (mut list, mut part) = (Vec::new(), [0; 4096]);
        let patience = Timespec::try_from(Duration::from_secs(3)).ok()?;
        while list.len() < LIMIT {
            let mut ready = [
                PollFd::new(&reader, PollFlags::IN | PollFlags::HUP),
                PollFd::new(stopped, PollFlags::IN),
            ];
            let count = poll(&mut ready, Some(&patience)).ok()?;
            if count == 0 || !ready[1].revents().is_empty() {
                return None;
            }
            match reader.read(&mut part).ok()? {
                0 => return String::from_utf8(list).ok(),
                count => list.extend(&part[..count]),
            }
        }
        None
    }

    impl Dispatch<WlDataDevice, ()> for State {
        fn event(
            state: &mut Self,
            _: &WlDataDevice,
            event: wl_data_device::Event,
            (): &(),
            connection: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use wl_data_device::Event as Drag;
            match event {
                Drag::DataOffer { .. } => state.offers_files = false,
                Drag::Enter { serial, id: Some(offer), .. } => {
                    if !state.offers_files {
                        offer.accept(serial, None);
                        return offer.destroy();
                    }
                    offer.accept(serial, Some(FILES.into()));
                    if offer.version() >= 3 {
                        offer.set_actions(DndAction::Copy, DndAction::Copy);
                    }
                    state.files = Some(offer);
                    state.jobs.send(Event::Dragging(true));
                }
                Drag::Leave => {
                    if let Some(offer) = state.files.take() {
                        offer.destroy();
                        state.jobs.send(Event::Dragging(false));
                    }
                }
                Drag::Drop => {
                    let Some(offer) = state.files.take() else { return };
                    let list = receive(&offer, connection, &state.stopped);
                    if list.is_some() && offer.version() >= 3 {
                        offer.finish();
                    }
                    offer.destroy();
                    state.jobs.send(Event::Dragging(false));
                    let paths = super::paths(&list.unwrap_or_default());
                    state.jobs.send(Event::Dropped(paths));
                }
                // The clipboard is none of our business.
                Drag::Selection { id: Some(offer) } => offer.destroy(),
                _ => {}
            }
        }

        event_created_child!(State, WlDataDevice, [
            wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
        ]);
    }

    impl Dispatch<WlDataOffer, ()> for State {
        fn event(
            state: &mut Self,
            _: &WlDataOffer,
            event: wl_data_offer::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_data_offer::Event::Offer { mime_type } = event {
                state.offers_files |= mime_type == FILES;
            }
        }
    }

    impl Dispatch<WlRegistry, ()> for State {
        fn event(
            state: &mut Self,
            registry: &WlRegistry,
            event: wl_registry::Event,
            (): &(),
            _: &Connection,
            handle: &QueueHandle<Self>,
        ) {
            let wl_registry::Event::Global { name, interface, version } = event else { return };
            if interface == WlSeat::interface().name && state.seat.is_none() {
                state.seat = Some(registry.bind(name, 1, handle, ()));
            } else if interface == WlDataDeviceManager::interface().name {
                state.manager = Some(registry.bind(name, version.min(3), handle, ()));
            }
        }
    }

    wayland_client::delegate_noop!(State: ignore WlSeat);
    wayland_client::delegate_noop!(State: WlDataDeviceManager);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_files() {
        let list = "# a comment\r\nfile:///home/a/My%20Pictures/%C3%A4.png\r\n\
                    file://computer/b.mp4\r\nhttps://example.org/c.png\r\nfile:///broken%2\r\n";
        assert_eq!(paths(list), [Path::new("/home/a/My Pictures/ä.png"), Path::new("/b.mp4")]);
    }

    #[test]
    fn files_are_copied_and_folders_are_not() {
        let root = std::env::temp_dir().join(format!("walltone-drops-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (file, text) in [
            ("a/one.png", "1"),
            ("b/one.png", "2"),
            ("b/clip.MP4", "3"),
            ("b/notes.txt", "4"),
            ("mixed/deep/x.jpg", "5"),
            ("mixed/y.webm", "6"),
            ("steam/123/project.json", "{}"),
            ("steam/123/preview.jpg", "7"),
            ("known/z.png", "8"),
            ("empty/notes.txt", "9"),
        ] {
            let file = root.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let known = root.join("known").to_str().unwrap().to_string();
        let sources = Sources { image_folders: vec![known], ..Sources::default() };
        let folder = |kind: Kind| root.join("to").join(kind.name());
        let drop = |names: &[&str]| {
            let paths: Vec<_> = names.iter().map(|name| root.join(name)).collect();
            import(&paths, &sources, folder)
        };

        let first = drop(&["a/one.png", "b/one.png", "b/clip.MP4", "b/notes.txt", "known/z.png"]);
        let (images, videos) = (folder(Kind::Image), folder(Kind::Video));
        let expected = [
            (Kind::Image, images.join("one.png")),
            (Kind::Image, images.join("one 2.png")),
            (Kind::Video, videos.join("clip.MP4")),
            (Kind::Image, root.join("known/z.png")),
        ];
        assert_eq!(first.files, expected);
        assert_eq!(first.folders, [(Kind::Image, images.clone()), (Kind::Video, videos)]);
        assert_eq!(first.problems.len(), 1);
        assert_eq!(fs::read(images.join("one 2.png")).unwrap(), b"2");

        // Once more does not make another copy.
        assert_eq!(drop(&["b/one.png"]).files, expected[1..2]);
        assert_eq!(fs::read_dir(&images).unwrap().count(), 2);

        let mut mixed = drop(&["mixed"]).folders;
        mixed.sort();
        assert_eq!(mixed, [(Kind::Image, root.join("mixed")), (Kind::Video, root.join("mixed"))]);
        assert_eq!(drop(&["steam"]).folders, [(Kind::Project, root.join("steam"))]);
        assert_eq!(drop(&["empty"]).problems.len(), 1);
        fs::remove_dir_all(&root).unwrap();
    }
}

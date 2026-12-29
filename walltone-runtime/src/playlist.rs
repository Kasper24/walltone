//! Rotating through wallpapers.

use crate::media;
use std::time::{Duration, Instant};
use walltone_protocol::{Playlist, Scene, Source};

pub struct Rotation {
    pub playlist: Playlist,
    items: Vec<String>,
    index: usize,
    pub next: Instant,
    failures: usize,
    forwards: bool,
    random: Random,
}

impl Rotation {
    /// Starts at `current` if it is still part of the playlist.
    pub fn new(playlist: Playlist, current: Option<&str>, now: Instant) -> Result<Self, String> {
        let mut random = Random::new();
        let mut items = media::expand(&playlist.items);
        if items.is_empty() {
            return Err("There are no wallpapers in that playlist.".into());
        }
        if playlist.shuffle {
            random.shuffle(&mut items);
        }
        let index =
            current.and_then(|path| items.iter().position(|item| item == path)).unwrap_or(0);
        let mut rotation =
            Self { playlist, items, index, next: now, failures: 0, forwards: true, random };
        rotation.schedule(now);
        Ok(rotation)
    }

    fn schedule(&mut self, now: Instant) {
        self.next = now + Duration::from_secs(self.playlist.interval_secs.max(1));
    }

    pub fn current(&self) -> &str {
        &self.items[self.index]
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn step(&mut self, forwards: bool, now: Instant) {
        self.schedule(now);
        self.forwards = forwards;
        if !forwards {
            self.index = self.index.checked_sub(1).unwrap_or(self.items.len() - 1);
            return;
        }
        self.index += 1;
        if self.index < self.items.len() {
            return;
        }
        // Once around: pick up files added since, and reshuffle.
        let previous = self.items[self.items.len() - 1].clone();
        let fresh = media::expand(&self.playlist.items);
        if !fresh.is_empty() {
            self.items = fresh;
        }
        if self.playlist.shuffle {
            self.random.shuffle(&mut self.items);
            // Do not show the same one twice in a row.
            if self.items.len() > 1 && self.items[0] == previous {
                self.items.swap(0, 1);
            }
        }
        self.index = 0;
    }

    pub fn succeeded(&mut self) {
        self.failures = 0;
    }

    /// Skips a broken file, in the direction we were going. Returns false once
    /// every file has turned out to be broken.
    pub fn failed(&mut self, now: Instant) -> bool {
        self.failures += 1;
        self.step(self.forwards, now);
        self.failures < self.items.len()
    }

    pub fn scene(&self) -> Scene {
        let style = &self.playlist.style;
        Scene {
            outputs: style.outputs.clone(),
            scaling: style.scaling,
            transition: style.transition.clone(),
            effects: style.effects.clone(),
            ..Scene::new(Source::Auto { path: self.current().to_string() })
        }
    }
}

/// xorshift64*. Nothing here needs better randomness than that.
pub struct Random(u64);

impl Random {
    pub fn new() -> Self {
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64);
        Self(time ^ u64::from(std::process::id()).rotate_left(32) | 1)
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        ((self.next() >> 32) as usize) % limit.max(1)
    }

    pub fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i + 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use walltone_protocol::PlaylistStyle;

    fn rotation(shuffle: bool, current: Option<&str>) -> Rotation {
        let playlist = Playlist {
            items: ["/a.png", "/b.png", "/c.png"].map(String::from).to_vec(),
            interval_secs: 60,
            shuffle,
            style: PlaylistStyle::default(),
        };
        Rotation::new(playlist, current, Instant::now()).unwrap()
    }

    #[test]
    fn steps_both_ways_and_wraps() {
        let mut r = rotation(false, None);
        let mut seen = vec![r.current().to_string()];
        for forwards in [true, true, true, false] {
            r.step(forwards, Instant::now());
            seen.push(r.current().to_string());
        }
        assert_eq!(seen, ["/a.png", "/b.png", "/c.png", "/a.png", "/c.png"]);
    }

    #[test]
    fn resumes_where_it_was() {
        assert_eq!(rotation(false, Some("/b.png")).current(), "/b.png");
        assert_eq!(rotation(false, Some("/deleted.png")).current(), "/a.png");
    }

    #[test]
    fn shuffle_never_repeats_across_rounds() {
        let mut r = rotation(true, None);
        for _ in 0..200 {
            let before = r.current().to_string();
            r.step(true, Instant::now());
            assert_ne!(before, r.current());
        }
    }

    #[test]
    fn going_back_skips_past_a_broken_file() {
        let mut r = rotation(false, Some("/c.png"));
        r.step(false, Instant::now());
        assert_eq!(r.current(), "/b.png");
        assert!(r.failed(Instant::now()));
        assert_eq!(r.current(), "/a.png");
    }

    #[test]
    fn gives_up_once_every_file_is_broken() {
        let mut r = rotation(false, None);
        assert!(r.failed(Instant::now()));
        assert!(r.failed(Instant::now()));
        assert!(!r.failed(Instant::now()));
    }
}

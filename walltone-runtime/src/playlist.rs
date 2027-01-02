//! Rotating through wallpapers.

use crate::media;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use walltone_protocol::{Playlist, Scene, Source};

pub struct Rotation {
    pub playlist: Playlist,
    items: Vec<String>,
    index: usize,
    /// The current one is not in the playlist any more, and goes when its time is up.
    leaving: bool,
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
        let mut rotation = Self {
            playlist,
            items,
            index,
            leaving: false,
            next: now,
            failures: 0,
            forwards: true,
            random,
        };
        rotation.schedule(now);
        Ok(rotation)
    }

    /// Goes on with other wallpapers or another timing, from the same place.
    pub fn update(&mut self, playlist: Playlist, now: Instant) -> Result<(), String> {
        let mut fresh = media::expand(&playlist.items);
        if fresh.is_empty() {
            return Err("There are no wallpapers in that playlist.".into());
        }
        let current = self.current().to_string();
        let left = {
            let there: HashSet<&str> = fresh.iter().map(String::as_str).collect();
            self.leaving = !there.contains(current.as_str());
            let is_left = |item: &&String| **item == current || there.contains(item.as_str());
            self.items.iter().filter(is_left).cloned().collect::<Vec<_>>()
        };
        if playlist.shuffle && self.playlist.shuffle {
            // Only what is new needs a place, among those that are still to come.
            let known: HashSet<&str> = left.iter().map(String::as_str).collect();
            fresh.retain(|item| !known.contains(item.as_str()));
            let mut items = left.clone();
            let next = items.iter().position(|item| *item == current).map_or(0, |i| i + 1);
            for item in fresh {
                let place = next + self.random.below(items.len() - next + 1);
                items.insert(place, item);
            }
            self.items = items;
        } else {
            if playlist.shuffle {
                self.random.shuffle(&mut fresh);
                fresh.retain(|item| *item != current);
                fresh.insert(0, current.clone());
            } else if self.leaving {
                // Before the one that was going to be next.
                let after = left.iter().skip_while(|item| **item != current).nth(1);
                let place = after.and_then(|after| fresh.iter().position(|item| item == after));
                fresh.insert(place.unwrap_or(fresh.len()), current.clone());
            }
            self.items = fresh;
        }
        self.index = self.items.iter().position(|item| *item == current).unwrap_or(0);
        let was = std::mem::replace(&mut self.playlist, playlist);
        if was.interval_secs != self.playlist.interval_secs {
            self.schedule(now);
        }
        Ok(())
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
        let gone = std::mem::take(&mut self.leaving) && self.items.len() > 1;
        if gone {
            self.items.remove(self.index);
        }
        if !forwards {
            self.index = self.index.checked_sub(1).unwrap_or(self.items.len() - 1);
            return;
        }
        self.index += usize::from(!gone);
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
        let path = self.current().to_string();
        let source = match self.playlist.properties.get(&path).cloned() {
            Some(properties) => Source::Scene { path, properties },
            None => Source::Auto { path },
        };
        Scene {
            outputs: style.outputs.clone(),
            scaling: style.scaling,
            transition: style.transition.clone(),
            effects: style.effects.clone(),
            ..Scene::new(source)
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
            properties: Default::default(),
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

    fn changed(rotation: &Rotation, items: &[&str], shuffle: bool) -> Playlist {
        let items = items.iter().map(ToString::to_string).collect();
        Playlist { items, shuffle, ..rotation.playlist.clone() }
    }

    #[test]
    fn changes_while_it_runs() {
        let now = Instant::now();
        let mut r = rotation(false, Some("/b.png"));
        let next = r.next;
        r.update(changed(&r, &["/d.png", "/c.png", "/b.png", "/a.png"], false), now).unwrap();
        assert_eq!((r.current(), r.next), ("/b.png", next));
        r.step(true, now);
        assert_eq!(r.current(), "/a.png");

        // What is on screen stays there, but does not come back.
        let mut r = rotation(false, Some("/b.png"));
        r.update(changed(&r, &["/a.png", "/c.png"], false), now).unwrap();
        assert_eq!(r.current(), "/b.png");
        for expected in ["/c.png", "/a.png", "/c.png"] {
            r.step(true, now);
            assert_eq!(r.current(), expected);
        }
        let mut r = rotation(false, Some("/c.png"));
        r.update(changed(&r, &["/a.png", "/b.png"], false), now).unwrap();
        r.step(false, now);
        assert_eq!(r.current(), "/b.png");

        assert!(r.update(changed(&r, &[], false), now).is_err());
        assert_eq!(r.current(), "/b.png");
    }

    #[test]
    fn what_is_new_comes_up_in_the_same_round() {
        let now = Instant::now();
        for _ in 0..50 {
            let mut r = rotation(true, None);
            let first = r.current().to_string();
            r.step(true, now);
            let current = r.current().to_string();
            let all = ["/a.png", "/b.png", "/c.png", "/d.png", "/e.png"];
            r.update(changed(&r, &all, true), now).unwrap();
            assert_eq!(r.current(), current);
            let mut seen = vec![first, current];
            for _ in 0..3 {
                r.step(true, now);
                seen.push(r.current().to_string());
            }
            seen.sort_unstable();
            assert_eq!(seen, all);
        }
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

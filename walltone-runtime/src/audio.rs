//! Sound for video wallpapers.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ffmpeg::format::sample::{Sample, Type};
use ffmpeg::ChannelLayout;
use ffmpeg_next as ffmpeg;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const CHANNELS: usize = 2;

struct Shared {
    queue: Mutex<VecDeque<f32>>,
    space: Condvar,
    stop: AtomicBool,
    volume: AtomicU32,
    /// Sample frames the sound card has taken so far.
    played: AtomicU64,
}

pub struct AudioPlayer {
    stream: cpal::Stream,
    shared: Arc<Shared>,
    started: Instant,
    start: f64,
    rate: f64,
    latency: f64,
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.space.notify_all();
    }
}

impl AudioPlayer {
    /// Plays the file's sound from `start` seconds, repeating every `length`.
    pub fn start(path: &str, start: f64, length: f64, volume: f32) -> Result<Self, String> {
        let device = cpal::default_host().default_output_device().ok_or("no sound output")?;
        let defaults = device.default_output_config().map_err(|e| e.to_string())?;
        let rate = defaults.sample_rate();
        let outputs = usize::from(defaults.channels());
        // The default favours low latency, which nobody needs from a wallpaper,
        // and crackles whenever the machine is busy.
        let buffer = match defaults.buffer_size() {
            cpal::SupportedBufferSize::Range { min, max } if *min <= *max => {
                cpal::BufferSize::Fixed((rate / 20).next_power_of_two().clamp(*min, *max))
            }
            _ => cpal::BufferSize::Default,
        };
        let shared = Arc::new(Shared {
            queue: Mutex::default(),
            space: Condvar::new(),
            stop: AtomicBool::new(false),
            volume: AtomicU32::new(volume.to_bits()),
            played: AtomicU64::new(0),
        });

        let open = |buffer_size| {
            let state = shared.clone();
            let mut gain = 0.0f32;
            device.build_output_stream(
                cpal::StreamConfig {
                    channels: defaults.channels(),
                    sample_rate: rate,
                    buffer_size,
                },
                move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    fill(out, outputs, &state, &mut gain);
                },
                |error| crate::log!("sound: {error}"),
                None,
            )
        };
        let stream =
            open(buffer).or_else(|_| open(cpal::BufferSize::Default)).map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        let latency =
            stream.buffer_size().map_or(0.0, |frames| f64::from(frames) / f64::from(rate));

        let state = shared.clone();
        let path = path.to_string();
        std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                if let Err(error) = decode(&path, start, length, rate, &state) {
                    crate::log!("{path}: sound stopped: {error}");
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { stream, shared, started: Instant::now(), start, rate: rate.into(), latency })
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared.volume.store(volume.to_bits(), Ordering::Relaxed);
    }

    pub fn set_paused(&self, paused: bool) {
        let result = if paused { self.stream.pause() } else { self.stream.play() };
        if let Err(error) = result {
            crate::log!("sound: {error}");
        }
    }

    /// Position in the video of what is being heard, once playback has settled.
    pub fn position(&self) -> Option<f64> {
        let played = self.shared.played.load(Ordering::Relaxed);
        (played > 0 && self.started.elapsed() > Duration::from_millis(300))
            .then_some(self.start + played as f64 / self.rate - self.latency)
    }
}

fn fill(out: &mut [f32], outputs: usize, shared: &Shared, gain: &mut f32) {
    let volume = f32::from_bits(shared.volume.load(Ordering::Relaxed)).clamp(0.0, 1.0);
    // Loudness is roughly logarithmic, so a squared slider feels even.
    let target = volume * volume;
    let mut queue = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
    let mut played = 0;
    for frame in out.chunks_mut(outputs) {
        // Glide to the new volume; jumping makes an audible click.
        *gain += (target - *gain) * 0.002;
        let mut pair = [0.0; CHANNELS];
        if queue.len() >= CHANNELS {
            for slot in &mut pair {
                *slot = queue.pop_front().unwrap_or(0.0) * *gain;
            }
            played += 1;
        }
        if outputs == 1 {
            frame[0] = (pair[0] + pair[1]) / 2.0;
        } else {
            for (i, sample) in frame.iter_mut().enumerate() {
                *sample = pair.get(i).copied().unwrap_or(0.0);
            }
        }
    }
    drop(queue);
    shared.played.fetch_add(played, Ordering::Relaxed);
    shared.space.notify_one();
}

fn decode(
    path: &str,
    start: f64,
    length: f64,
    rate: u32,
    shared: &Shared,
) -> Result<(), ffmpeg::Error> {
    let mut input = ffmpeg::format::input(path)?;
    let stream =
        input.streams().best(ffmpeg::media::Type::Audio).ok_or(ffmpeg::Error::StreamNotFound)?;
    let index = stream.index();
    let time_base = f64::from(stream.time_base());
    let context = ffmpeg::codec::context::Context::from_parameters(stream.parameters())?;
    let mut decoder = context.decoder().audio()?;
    let layout = if decoder.channel_layout().channels() == 0 {
        ChannelLayout::default(decoder.channels().into())
    } else {
        decoder.channel_layout()
    };
    let output = Sample::F32(Type::Packed);
    let mut resampler = ffmpeg::software::resampling::Context::get(
        decoder.format(),
        layout,
        decoder.rate(),
        output,
        ChannelLayout::STEREO,
        rate,
    )?;

    let source_rate = decoder.rate().max(1) as usize;
    let per_loop = (length * f64::from(rate)).round() as u64;
    // Sample frames into the current loop that have been queued.
    let mut written;
    let mut skip = if length > 0.0 { start % length } else { start };
    let mut packet = ffmpeg::Packet::empty();
    let mut decoded = ffmpeg::frame::Audio::empty();

    loop {
        if skip > 0.1 {
            let _ = input.seek((skip * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64, ..);
        }
        written = (skip * f64::from(rate)).round() as u64;
        let mut flushing = false;
        'file: loop {
            while decoder.receive_frame(&mut decoded).is_ok() {
                if decoded.channel_layout().channels() == 0 {
                    decoded.set_channel_layout(layout);
                }
                let begins = decoded
                    .timestamp()
                    .map(|t| (t as f64 * time_base * f64::from(rate)).max(0.0) as u64);
                // Left to itself, it makes room for as many samples as went in,
                // which is too few when the rate goes up.
                let waiting = resampler.delay().map_or(0, |delay| delay.output.max(0) as usize);
                let room = (decoded.samples() * rate as usize).div_ceil(source_rate) + waiting + 32;
                let mut resampled = ffmpeg::frame::Audio::new(output, room, ChannelLayout::STEREO);
                resampled.set_rate(rate);
                resampler.run(&decoded, &mut resampled)?;
                let bytes = resampled.data(0);
                let count = resampled.samples() * CHANNELS;
                let samples: &[f32] =
                    bytemuck::cast_slice(&bytes[..count * std::mem::size_of::<f32>()]);
                // Line up with the picture: drop what is early, pad what is late.
                let tolerance = u64::from(rate) / 20;
                let mut samples = samples;
                if let Some(begins) = begins {
                    if begins > written + tolerance {
                        let gap = (begins - written) as usize;
                        if !push_silence(shared, gap, rate) {
                            return Ok(());
                        }
                        written = begins;
                    } else if begins + tolerance < written {
                        let early = ((written - begins) as usize * CHANNELS).min(samples.len());
                        samples = &samples[early..];
                    }
                }
                let room = if per_loop > 0 {
                    (per_loop.saturating_sub(written)) as usize * CHANNELS
                } else {
                    samples.len()
                };
                let samples = &samples[..samples.len().min(room)];
                written += (samples.len() / CHANNELS) as u64;
                if !push(shared, samples, rate) {
                    return Ok(());
                }
                if per_loop > 0 && written >= per_loop {
                    break 'file;
                }
            }
            if flushing {
                break;
            }
            loop {
                match packet.read(&mut input) {
                    Ok(()) if packet.stream() == index => {
                        let _ = decoder.send_packet(&packet);
                        break;
                    }
                    Ok(()) => {}
                    Err(_) => {
                        let _ = decoder.send_eof();
                        flushing = true;
                        break;
                    }
                }
            }
        }
        // The sound may be shorter than the picture.
        if per_loop > written && !push_silence(shared, (per_loop - written) as usize, rate) {
            return Ok(());
        }
        decoder.flush();
        input.seek(0, ..)?;
        skip = 0.0;
    }
}

/// Queues samples, waiting for room. Returns false once playback has ended.
fn push(shared: &Shared, samples: &[f32], rate: u32) -> bool {
    let capacity = rate as usize * CHANNELS / 4;
    let mut queue = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
    while queue.len() >= capacity {
        if shared.stop.load(Ordering::Relaxed) {
            return false;
        }
        queue = shared
            .space
            .wait_timeout(queue, Duration::from_millis(500))
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    queue.extend(samples);
    !shared.stop.load(Ordering::Relaxed)
}

fn push_silence(shared: &Shared, frames: usize, rate: u32) -> bool {
    let block = vec![0.0; 1024 * CHANNELS];
    let mut left = frames * CHANNELS;
    while left > 0 {
        let count = left.min(block.len());
        if !push(shared, &block[..count], rate) {
            return false;
        }
        left -= count;
    }
    true
}

//! Video decoding on a thread of its own, and playback timing.

use crate::gpu::{Gpu, Picture, PixelLayout, Plane};
use ffmpeg::ffi;
use ffmpeg::format::Pixel;
use ffmpeg::software::scaling;
use ffmpeg_next as ffmpeg;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Decoded frames waiting to be shown. Each is a whole picture (12 MB at 4K),
/// so this stays just deep enough to ride out a slow frame.
const QUEUE: usize = 3;
/// Falling further behind than this means we were not being shown, or the
/// machine slept. Carry on from there instead of racing to catch up.
const MAX_LAG: f64 = 0.25;
/// Pixels per second above which hardware decoding is worth its setup cost:
/// anything beyond 1080p60.
const HARDWARE_THRESHOLD: f64 = 1920.0 * 1088.0 * 61.0;

pub struct Frame {
    /// Seconds since the first loop began.
    pts: f64,
    data: ffmpeg::frame::Video,
    layout: PixelLayout,
}

// SAFETY: the frame owns its reference-counted buffers and is only ever used by
// one thread at a time.
unsafe impl Send for Frame {}

struct Shared {
    stop: AtomicBool,
    /// The player ran dry and wants waking when the next frame arrives.
    starved: AtomicBool,
    hardware: AtomicU8,
}

/// A video being decoded. Dropping it stops the decoder.
pub struct VideoStream {
    path: String,
    frames: Receiver<Frame>,
    first: Option<Frame>,
    shared: Arc<Shared>,
    waker: Arc<OnceLock<crate::platform::Waker>>,
    rotation: u32,
    has_audio: bool,
    /// Seconds per loop.
    length: f64,
}

impl Drop for VideoStream {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

fn init() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        if let Err(error) = ffmpeg::init() {
            crate::log!("FFmpeg did not initialise: {error}");
        }
        ffmpeg::log::set_level(ffmpeg::log::Level::Fatal);
    });
}

/// How long one loop lasts. Sound and picture both use this, which is what
/// keeps them together after many repeats.
pub fn loop_length(input: &ffmpeg::format::context::Input) -> f64 {
    let stream = input.streams().best(ffmpeg::media::Type::Video);
    let from_stream = stream.map_or(0.0, |s| s.duration() as f64 * f64::from(s.time_base()));
    if from_stream > 0.0 {
        from_stream
    } else {
        (input.duration() as f64 / f64::from(ffi::AV_TIME_BASE)).max(0.0)
    }
}

struct Decoder {
    path: String,
    input: ffmpeg::format::context::Input,
    decoder: ffmpeg::decoder::Video,
    stream: usize,
    time_base: f64,
    start: f64,
    frame_time: f64,
    length: f64,
    using_hardware: bool,
}

impl Decoder {
    fn open(path: &str, allow_hardware: bool) -> Result<Self, String> {
        init();
        let describe = |error| format!("Could not open {path}: {error}");
        let input = ffmpeg::format::input(path).map_err(describe)?;
        let stream = input
            .streams()
            .best(ffmpeg::media::Type::Video)
            .ok_or_else(|| format!("{path} has no video in it."))?;
        let rate = Some(f64::from(stream.avg_frame_rate()))
            .filter(|rate| rate.is_finite() && *rate > 0.0)
            .unwrap_or(30.0);
        let mut context = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
            .map_err(describe)?;
        // Every extra thread holds on to more decoded frames.
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(4));
        // There is one more field before FFmpeg 6.
        #[allow(clippy::needless_update)]
        context.set_threading(ffmpeg::threading::Config {
            kind: ffmpeg::threading::Type::Frame,
            count: threads,
            ..Default::default()
        });
        // SAFETY: `context` is valid and has not been opened yet.
        let (width, height) = unsafe {
            let raw = context.as_ptr();
            ((*raw).width, (*raw).height)
        };
        let demanding = f64::from(width) * f64::from(height) * rate > HARDWARE_THRESHOLD;
        let hardware = match std::env::var("WALLTONE_HWDEC").as_deref() {
            Ok("off" | "0" | "no") => false,
            Ok("on" | "1" | "always") => allow_hardware,
            _ => allow_hardware && demanding,
        };
        let using_hardware = hardware && unsafe { attach_hardware(context.as_mut_ptr()) };
        let start = match stream.start_time() {
            ffi::AV_NOPTS_VALUE => 0.0,
            time => time as f64 * f64::from(stream.time_base()),
        };
        Ok(Self {
            path: path.into(),
            stream: stream.index(),
            time_base: stream.time_base().into(),
            start,
            frame_time: 1.0 / rate,
            length: loop_length(&input),
            decoder: context.decoder().video().map_err(describe)?,
            input,
            using_hardware,
        })
    }

    /// Reads one loop, handing each frame to `emit` until it returns false.
    fn run_once(&mut self, emit: &mut dyn FnMut(f64, Decoded) -> bool) -> Outcome {
        let mut frame = ffmpeg::frame::Video::empty();
        let mut next_pts = 0.0;
        let mut count = 0u64;
        let mut flushing = false;
        let mut packet = ffmpeg::Packet::empty();
        loop {
            match self.decoder.receive_frame(&mut frame) {
                Ok(()) => {
                    let pts = frame
                        .timestamp()
                        .map_or(next_pts, |t| (t as f64 * self.time_base - self.start).max(0.0));
                    next_pts = pts + self.frame_time;
                    count += 1;
                    let decoded = std::mem::replace(&mut frame, ffmpeg::frame::Video::empty());
                    if !emit(pts, decoded) {
                        return Outcome::Stopped;
                    }
                    continue;
                }
                Err(ffmpeg::Error::Eof) => return Outcome::Finished { count, end: next_pts },
                Err(ffmpeg::Error::Other { errno }) if errno == ffi::EAGAIN => {}
                Err(error) => {
                    crate::log!("{}: decoding failed: {error}", self.path);
                    return Outcome::Finished { count, end: next_pts };
                }
            }
            if flushing {
                return Outcome::Finished { count, end: next_pts };
            }
            loop {
                match packet.read(&mut self.input) {
                    Ok(()) if packet.stream() == self.stream => {
                        // Broken packets are common in downloaded clips, and the
                        // decoder recovers at the next keyframe.
                        let _ = self.decoder.send_packet(&packet);
                        break;
                    }
                    Ok(()) => {}
                    Err(_) => {
                        let _ = self.decoder.send_eof();
                        flushing = true;
                        break;
                    }
                }
            }
        }
    }

    fn rewind(&mut self) -> bool {
        self.decoder.flush();
        self.input.seek(0, ..).is_ok()
    }
}

type Scaler = Option<(Pixel, u32, u32, scaling::Context)>;
type Decoded = ffmpeg::frame::Video;

enum Outcome {
    Finished { count: u64, end: f64 },
    Stopped,
}

impl VideoStream {
    pub fn open(path: &str) -> Result<Self, String> {
        // Hardware decoders reject some files only once decoding starts.
        Self::open_with(path, true).or_else(|_| Self::open_with(path, false))
    }

    fn open_with(path: &str, allow_hardware: bool) -> Result<Self, String> {
        let decoder = Decoder::open(path, allow_hardware)?;
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            starved: AtomicBool::new(false),
            hardware: AtomicU8::new(0),
        });
        let waker = Arc::new(OnceLock::new());
        let (tx, frames) = sync_channel(QUEUE);
        let mut stream = Self {
            path: path.into(),
            frames,
            first: None,
            shared: shared.clone(),
            waker: waker.clone(),
            rotation: rotation(&decoder.input),
            has_audio: decoder.input.streams().best(ffmpeg::media::Type::Audio).is_some(),
            length: decoder.length,
        };
        std::thread::Builder::new()
            .name("video".into())
            .spawn(move || {
                decode_loop(decoder, tx, &shared, &waker);
                crate::memory::trim();
            })
            .map_err(|error| format!("Could not start the video decoder: {error}"))?;
        let first = stream.frames.recv().map_err(|_| format!("{path} could not be decoded."))?;
        stream.first = Some(first);
        Ok(stream)
    }
}

fn decode_loop(
    mut decoder: Decoder,
    tx: SyncSender<Frame>,
    shared: &Shared,
    waker: &OnceLock<crate::platform::Waker>,
) {
    let mut offset = 0.0;
    let mut scaler = None;
    loop {
        let using_hardware = decoder.using_hardware;
        let outcome = decoder.run_once(&mut |pts, decoded| {
            let was_hardware = is_hardware(&decoded);
            let (data, layout) = match prepare(decoded, &mut scaler) {
                Ok(prepared) => prepared,
                Err(error) => {
                    crate::log!("dropping a video frame: {error}");
                    return !using_hardware;
                }
            };
            shared.hardware.store(if was_hardware { 2 } else { 1 }, Ordering::Relaxed);
            let sent = tx.send(Frame { pts: offset + pts, data, layout }).is_ok();
            if sent && shared.starved.swap(false, Ordering::Relaxed) {
                if let Some(wake) = waker.get() {
                    wake();
                }
            }
            sent && !shared.stop.load(Ordering::Relaxed)
        });
        match outcome {
            // A still picture: one frame is all there will ever be.
            Outcome::Finished { count: 0 | 1, .. } | Outcome::Stopped => return,
            Outcome::Finished { end, .. } => {
                offset += if decoder.length > 0.0 { decoder.length } else { end };
            }
        }
        if !decoder.rewind() {
            // Some containers cannot seek, so start over with a new decoder.
            match Decoder::open(&decoder.path, decoder.using_hardware) {
                Ok(fresh) => decoder = fresh,
                Err(error) => return crate::log!("video stopped looping: {error}"),
            }
        }
    }
}

/// Decodes a single picture, for image formats only FFmpeg understands.
pub fn first_frame(path: &str) -> Result<image::RgbaImage, String> {
    frame_at(path, 0.0)
}

/// The frame showing at `seconds`, or the last one if the video is shorter.
pub fn frame_at(path: &str, seconds: f64) -> Result<image::RgbaImage, String> {
    let mut decoder = Decoder::open(path, false)?;
    let turns = rotation(&decoder.input);
    let mut best = None;
    decoder.run_once(&mut |pts, decoded| {
        best = Some(decoded);
        pts < seconds
    });
    let frame = best.ok_or_else(|| format!("{path} has no picture in it."))?;
    let rgba = convert(&frame, Pixel::RGBA, &mut None)?;
    let (width, height) = (rgba.width(), rgba.height());
    let row = width as usize * 4;
    let mut pixels = Vec::with_capacity(row * height as usize);
    for line in rgba.data(0).chunks(rgba.stride(0)).take(height as usize) {
        pixels.extend_from_slice(&line[..row]);
    }
    let picture =
        image::RgbaImage::from_raw(width, height, pixels).ok_or("The frame has a bad size.")?;
    Ok(match turns {
        1 => image::imageops::rotate90(&picture),
        2 => image::imageops::rotate180(&picture),
        3 => image::imageops::rotate270(&picture),
        _ => picture,
    })
}

// ---- frame preparation --------------------------------------------------

fn is_hardware(frame: &Decoded) -> bool {
    // SAFETY: `frame` is a valid AVFrame.
    unsafe { !(*frame.as_ptr()).hw_frames_ctx.is_null() }
}

/// Gets a frame into system memory in a layout the renderer understands.
fn prepare(frame: Decoded, scaler: &mut Scaler) -> Result<(Decoded, PixelLayout), String> {
    let frame = if is_hardware(&frame) { download(&frame)? } else { frame };
    match frame.format() {
        Pixel::YUV420P | Pixel::YUVJ420P => Ok((frame, PixelLayout::Yuv420)),
        Pixel::NV12 => Ok((frame, PixelLayout::Nv12)),
        other => {
            // Mostly 10-bit video, plus GIFs, which carry real transparency.
            // SAFETY: descriptors are static.
            let is_rgb = unsafe {
                let descriptor = ffi::av_pix_fmt_desc_get(other.into());
                !descriptor.is_null()
                    && (*descriptor).flags
                        & (ffi::AV_PIX_FMT_FLAG_RGB | ffi::AV_PIX_FMT_FLAG_PAL) as u64
                        != 0
            };
            let (pixel, layout) = if is_rgb {
                (Pixel::RGBA, PixelLayout::Rgba)
            } else {
                (Pixel::YUV420P, PixelLayout::Yuv420)
            };
            Ok((convert(&frame, pixel, scaler)?, layout))
        }
    }
}

fn convert(frame: &Decoded, to: Pixel, scaler: &mut Scaler) -> Result<Decoded, String> {
    let (from, width, height) = (frame.format(), frame.width(), frame.height());
    if !matches!(scaler, Some((f, w, h, _)) if (*f, *w, *h) == (from, width, height)) {
        let context =
            scaling::Context::get(from, width, height, to, width, height, scaling::Flags::BILINEAR)
                .map_err(|error| format!("cannot convert {from:?}: {error}"))?;
        *scaler = Some((from, width, height, context));
    }
    let context = &mut scaler.as_mut().expect("just set").3;
    let mut converted = ffmpeg::frame::Video::empty();
    context.run(frame, &mut converted).map_err(|error| format!("cannot convert: {error}"))?;
    converted.set_color_space(frame.color_space());
    converted.set_color_range(frame.color_range());
    Ok(converted)
}

fn download(frame: &Decoded) -> Result<Decoded, String> {
    let mut out = ffmpeg::frame::Video::empty();
    // SAFETY: both frames are valid, and FFmpeg allocates the destination.
    unsafe {
        let code = ffi::av_hwframe_transfer_data(out.as_mut_ptr(), frame.as_ptr(), 0);
        if code < 0 {
            return Err(format!("cannot read back from the GPU: {}", ffmpeg::Error::from(code)));
        }
        ffi::av_frame_copy_props(out.as_mut_ptr(), frame.as_ptr());
    }
    Ok(out)
}

// ---- hardware decoding --------------------------------------------------

const HARDWARE: &[(ffi::AVHWDeviceType, ffi::AVPixelFormat)] = &[
    #[cfg(target_os = "macos")]
    (
        ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VIDEOTOOLBOX,
        ffi::AVPixelFormat::AV_PIX_FMT_VIDEOTOOLBOX,
    ),
    #[cfg(target_os = "windows")]
    (ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA, ffi::AVPixelFormat::AV_PIX_FMT_D3D11),
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    (ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI, ffi::AVPixelFormat::AV_PIX_FMT_VAAPI),
    #[cfg(not(target_os = "macos"))]
    (ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_CUDA, ffi::AVPixelFormat::AV_PIX_FMT_CUDA),
];

/// Attaches the first hardware decoder that can handle this codec.
unsafe fn attach_hardware(context: *mut ffi::AVCodecContext) -> bool {
    let codec = ffi::avcodec_find_decoder((*context).codec_id);
    if codec.is_null() {
        return false;
    }
    for &(device_type, pixel) in HARDWARE {
        let supported = (0..)
            .map(|i| ffi::avcodec_get_hw_config(codec, i))
            .take_while(|config| !config.is_null())
            .any(|config| {
                (*config).device_type == device_type
                    && (*config).pix_fmt == pixel
                    && (*config).methods & ffi::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as i32 != 0
            });
        if !supported {
            continue;
        }
        let mut device = std::ptr::null_mut();
        let code = ffi::av_hwdevice_ctx_create(
            &mut device,
            device_type,
            std::ptr::null(),
            std::ptr::null_mut(),
            0,
        );
        if code >= 0 {
            // The codec context takes ownership of the reference.
            (*context).hw_device_ctx = device;
            (*context).get_format = Some(choose_format);
            return true;
        }
    }
    false
}

/// Called by FFmpeg with the formats it can decode this stream to, ending in
/// software ones. Falls through to those if the hardware cannot do it.
unsafe extern "C" fn choose_format(
    context: *mut ffi::AVCodecContext,
    mut formats: *const ffi::AVPixelFormat,
) -> ffi::AVPixelFormat {
    let device = (*(*context).hw_device_ctx).data as *const ffi::AVHWDeviceContext;
    let wanted =
        HARDWARE.iter().find(|(kind, _)| *kind == (*device).type_).map(|(_, pixel)| *pixel);
    let mut software = ffi::AVPixelFormat::AV_PIX_FMT_NONE;
    while *formats != ffi::AVPixelFormat::AV_PIX_FMT_NONE {
        if Some(*formats) == wanted {
            return *formats;
        }
        let descriptor = ffi::av_pix_fmt_desc_get(*formats);
        if software == ffi::AVPixelFormat::AV_PIX_FMT_NONE
            && !descriptor.is_null()
            && (*descriptor).flags & ffi::AV_PIX_FMT_FLAG_HWACCEL as u64 == 0
        {
            software = *formats;
        }
        formats = formats.add(1);
    }
    software
}

/// Quarter turns clockwise needed to show a phone video upright.
fn rotation(input: &ffmpeg::format::context::Input) -> u32 {
    let Some(stream) = input.streams().best(ffmpeg::media::Type::Video) else { return 0 };
    // SAFETY: the matrix, when present, is nine 32-bit integers.
    let degrees = unsafe {
        let parameters = (*stream.as_ptr()).codecpar;
        let data = ffi::av_packet_side_data_get(
            (*parameters).coded_side_data,
            (*parameters).nb_coded_side_data,
            ffi::AVPacketSideDataType::AV_PKT_DATA_DISPLAYMATRIX,
        );
        if data.is_null() || (*data).size < 36 {
            return 0;
        }
        ffi::av_display_rotation_get((*data).data as *const i32)
    };
    // FFmpeg reports counter-clockwise degrees.
    ((-degrees / 90.0).round() as i32).rem_euclid(4) as u32
}

// ---- colour -------------------------------------------------------------

/// Rows that turn `(y, u, v, 1)` into red, green and blue.
fn yuv_matrix(frame: &Decoded) -> [[f32; 4]; 3] {
    use ffmpeg::color::{Range, Space};
    let (kr, kb) = match frame.color_space() {
        Space::BT709 => (0.2126, 0.0722),
        Space::BT2020NCL | Space::BT2020CL => (0.2627, 0.0593),
        Space::BT470BG | Space::SMPTE170M => (0.299, 0.114),
        // Untagged: the convention is to go by size.
        _ if frame.height() >= 720 => (0.2126, 0.0722),
        _ => (0.299, 0.114),
    };
    let full = frame.color_range() == Range::JPEG || frame.format() == Pixel::YUVJ420P;
    matrix(kr, kb, full)
}

fn matrix(kr: f32, kb: f32, full: bool) -> [[f32; 4]; 3] {
    let kg = 1.0 - kr - kb;
    let (y_scale, y_offset, c_scale) =
        if full { (1.0, 0.0, 1.0) } else { (255.0 / 219.0, 16.0 / 255.0, 255.0 / 224.0) };
    let c_offset = 128.0 / 255.0;
    let row = |u: f32, v: f32| {
        let (u, v) = (u * c_scale, v * c_scale);
        [y_scale, u, v, -y_scale * y_offset - (u + v) * c_offset]
    };
    [
        row(0.0, 2.0 * (1.0 - kr)),
        row(-2.0 * kb * (1.0 - kb) / kg, -2.0 * kr * (1.0 - kr) / kg),
        row(2.0 * (1.0 - kb), 0.0),
    ]
}

// ---- playback -----------------------------------------------------------

/// Maps wall-clock time to a position in the video.
struct Clock {
    /// When `position` was current. `None` while paused.
    since: Option<Instant>,
    position: f64,
    speed: f64,
}

impl Clock {
    fn at(&self, now: Instant) -> f64 {
        self.position
            + self
                .since
                .map_or(0.0, |s| now.saturating_duration_since(s).as_secs_f64() * self.speed)
    }

    fn set(&mut self, position: f64, now: Instant) {
        self.position = position;
        if self.since.is_some() {
            self.since = Some(now);
        }
    }

    /// When the clock will reach `position`.
    fn when(&self, position: f64, now: Instant) -> Option<Instant> {
        self.since?;
        let wait = ((position - self.at(now)) / self.speed).clamp(0.0, 3600.0);
        Some(now + Duration::from_secs_f64(wait))
    }
}

pub struct Player {
    stream: VideoStream,
    next: Option<Frame>,
    clock: Clock,
    pub picture: Picture,
    /// The decoder has nothing more to give: this was a still picture.
    finished: bool,
    #[cfg(feature = "audio")]
    audio: Option<crate::audio::AudioPlayer>,
}

impl Player {
    pub fn new(
        gpu: &Gpu,
        mut stream: VideoStream,
        speed: f32,
        waker: crate::platform::Waker,
    ) -> Result<Self, String> {
        let _ = stream.waker.set(waker);
        let first = stream.first.take().ok_or("The video has no frames.")?;
        let mut picture = create_picture(gpu, &first);
        picture.rotation = stream.rotation;
        upload(gpu, &picture, &first);
        Ok(Self {
            stream,
            next: None,
            clock: Clock {
                since: Some(Instant::now()),
                position: first.pts,
                speed: f64::from(speed.clamp(0.1, 8.0)),
            },
            picture,
            finished: false,
            #[cfg(feature = "audio")]
            audio: None,
        })
    }

    pub fn decoder(&self) -> &'static str {
        match self.stream.shared.hardware.load(Ordering::Relaxed) {
            2 => "hardware",
            _ => "software",
        }
    }

    pub fn set_paused(&mut self, paused: bool, now: Instant) {
        if paused == self.clock.since.is_none() {
            return;
        }
        self.clock.position = self.clock.at(now);
        self.clock.since = (!paused).then_some(now);
        #[cfg(feature = "audio")]
        if let Some(audio) = &self.audio {
            audio.set_paused(paused);
        }
    }

    /// `volume` of `None` means silent. Silent videos do not decode their sound
    /// at all.
    #[cfg(feature = "audio")]
    pub fn set_volume(&mut self, volume: Option<f32>, now: Instant) {
        // Sound at another speed would need pitch correction.
        let audible = volume
            .filter(|v| *v > 0.0 && self.stream.has_audio && (self.clock.speed - 1.0).abs() < 0.01);
        match (audible, &self.audio) {
            (None, _) => self.audio = None,
            (Some(volume), Some(audio)) => audio.set_volume(volume),
            (Some(volume), None) => {
                let (path, length) = (&self.stream.path, self.stream.length);
                let start = self.clock.at(now);
                match crate::audio::AudioPlayer::start(path, start, length, volume) {
                    Ok(audio) => {
                        audio.set_paused(self.clock.since.is_none());
                        self.audio = Some(audio);
                    }
                    Err(error) => crate::log!("playing without sound: {error}"),
                }
            }
        }
    }

    #[cfg(not(feature = "audio"))]
    pub fn set_volume(&mut self, _: Option<f32>, _: Instant) {
        let _ = (&self.stream.path, self.stream.has_audio, self.stream.length);
    }

    pub fn is_audible(&self) -> bool {
        #[cfg(feature = "audio")]
        return self.audio.is_some();
        #[cfg(not(feature = "audio"))]
        false
    }

    /// Uploads the frame that should be showing now. Returns whether the
    /// picture changed.
    pub fn advance(&mut self, gpu: &Gpu, now: Instant) -> bool {
        if self.clock.since.is_none() || self.finished {
            return false;
        }
        #[cfg(feature = "audio")]
        if let Some(position) = self.audio.as_ref().and_then(|audio| audio.position()) {
            // Ears notice a skip far more than eyes do, so sound leads.
            if (position - self.clock.at(now)).abs() > 0.045 {
                self.clock.set(position, now);
            }
        }
        // A frame due within the next couple of milliseconds is due now;
        // otherwise rounding makes 60 fps video skip and repeat on a 60 Hz screen.
        let position = self.clock.at(now) + 0.002;
        let mut due = None;
        loop {
            if self.next.is_none() {
                self.next = match self.stream.frames.try_recv() {
                    Ok(frame) => Some(frame),
                    Err(TryRecvError::Empty) => {
                        self.stream.shared.starved.store(true, Ordering::Relaxed);
                        // It may have been delivered just before the flag was set.
                        self.stream.frames.try_recv().ok()
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.finished = true;
                        None
                    }
                };
            }
            match &self.next {
                Some(frame) if frame.pts <= position => due = self.next.take(),
                _ => break,
            }
        }
        let Some(frame) = due else { return false };
        if !self.is_audible() && position - frame.pts > MAX_LAG {
            self.clock.set(frame.pts, now);
        }
        let size = (frame.data.width(), frame.data.height());
        if !self.picture.matches(size.0, size.1, frame.layout) {
            self.picture = create_picture(gpu, &frame);
            self.picture.rotation = self.stream.rotation;
        }
        upload(gpu, &self.picture, &frame);
        true
    }

    /// When [`advance`](Self::advance) will next have something to do.
    pub fn next_change(&self, now: Instant) -> Option<Instant> {
        // Without a queued frame, the decoder wakes us.
        self.next.as_ref().and_then(|frame| self.clock.when(frame.pts, now))
    }
}

fn create_picture(gpu: &Gpu, frame: &Frame) -> Picture {
    let mut picture = gpu.create_picture(frame.data.width(), frame.data.height(), frame.layout);
    picture.yuv_to_rgb = yuv_matrix(&frame.data);
    picture
}

fn upload(gpu: &Gpu, picture: &Picture, frame: &Frame) {
    let count = match frame.layout {
        PixelLayout::Rgba => 1,
        PixelLayout::Nv12 => 2,
        PixelLayout::Yuv420 => 3,
    };
    let planes: Vec<_> = (0..count)
        .map(|i| Plane { data: frame.data.data(i), stride: frame.data.stride(i) as u32 })
        .collect();
    gpu.upload(picture, &planes);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(m: [[f32; 4]; 3], y: f32, u: f32, v: f32) -> [u8; 3] {
        let input = [y / 255.0, u / 255.0, v / 255.0, 1.0];
        m.map(|row| {
            let value: f32 = row.iter().zip(input).map(|(a, b)| a * b).sum();
            (value.clamp(0.0, 1.0) * 255.0).round() as u8
        })
    }

    #[test]
    fn limited_range_black_and_white_are_exact() {
        for (kr, kb) in [(0.2126, 0.0722), (0.299, 0.114), (0.2627, 0.0593)] {
            let m = matrix(kr, kb, false);
            assert_eq!(rgb(m, 16.0, 128.0, 128.0), [0, 0, 0]);
            assert_eq!(rgb(m, 235.0, 128.0, 128.0), [255, 255, 255]);
        }
    }

    #[test]
    fn bt709_red_decodes_to_red() {
        // Pure red as limited-range BT.709.
        let [r, g, b] = rgb(matrix(0.2126, 0.0722, false), 63.0, 102.0, 240.0);
        assert!(r >= 253 && g <= 2 && b <= 2, "{r} {g} {b}");
    }

    #[test]
    fn clock_pauses_and_resumes_in_place() {
        let start = Instant::now();
        let after = |s: f64| start + Duration::from_secs_f64(s);
        let mut clock = Clock { since: Some(start), position: 0.0, speed: 2.0 };
        assert!((clock.at(after(1.0)) - 2.0).abs() < 1e-6);
        let wait = clock.when(5.0, after(1.0)).unwrap() - after(1.0);
        assert!((wait.as_secs_f64() - 1.5).abs() < 1e-6);
        clock.position = clock.at(after(1.0));
        clock.since = None;
        assert!((clock.at(after(60.0)) - 2.0).abs() < 1e-6);
        assert!(clock.when(5.0, after(60.0)).is_none());
    }
}

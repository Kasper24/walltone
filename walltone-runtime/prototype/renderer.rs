use crate::presenter::RuntimePresenter;
use crate::compositor::compose_frame;
use crate::scene::{
    SceneDefinition, SceneEffect, SceneSource, SceneTransition, WallpaperEngineSceneOptions,
};
use std::collections::HashMap;
use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;
use std::time::Duration;
use std::time::Instant;

#[cfg(feature = "ffmpeg-video")]
use ffmpeg_next as ffmpeg;
#[cfg(feature = "ffmpeg-video")]
use ffmpeg_next::software::scaling::{context::Context as ScalingContext, flag::Flags};
#[cfg(feature = "ffmpeg-video")]
use ffmpeg_next::util::format::pixel::Pixel;
#[cfg(feature = "ffmpeg-video")]
use std::sync::Once;
use image::codecs::png::PngEncoder;
use image::{ColorType, ImageEncoder};

#[derive(Debug, Clone)]
struct NormalizedOutput {
    id: String,
    name: Option<String>,
    x: Option<i32>,
    y: Option<i32>,
    width: Option<u32>,
    height: Option<u32>,
    scaling_mode: String,
}

type SceneEffects = Vec<FrameEffect>;

#[derive(Debug, Clone)]
pub(crate) enum FrameEffect {
    Dim { intensity: f32 },
    Grayscale { intensity: f32 },
    Vignette { intensity: f32 },
    Sepia { intensity: f32 },
    Tint { intensity: f32, color: [f32; 3] },
    Blur { intensity: f32, radius: f32 },
}

#[derive(Debug, Clone, Copy)]
struct SceneTransitionConfig {
    kind: TransitionKind,
    duration: Duration,
    easing: TransitionEasing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransitionKind {
    Cut,
    Fade,
    WipeLeft,
    WipeRight,
}

#[derive(Debug, Clone, Copy)]
enum TransitionEasing {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
}

#[derive(Debug, Clone)]
struct ImageAsset {
    path: String,
    raster: RasterAsset,
}

struct VideoAsset {
    path: String,
    mute: bool,
    duration_ms: Option<u64>,
    frame_rate: Option<f64>,
    pixel_format: Option<String>,
    initial_frames: Vec<RasterAsset>,
    #[cfg(feature = "ffmpeg-video")]
    stream: StreamingVideoSource,
}

#[derive(Debug, Clone)]
pub(crate) struct RasterAsset {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) stride: usize,
    pub(crate) data: Vec<u8>,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct RenderedFrame {
    pub(crate) output_id: String,
    pub(crate) output_name: Option<String>,
    pub(crate) output_x: Option<i32>,
    pub(crate) output_y: Option<i32>,
    pub(crate) output_width: Option<u32>,
    pub(crate) output_height: Option<u32>,
    pub(crate) scaling_mode: String,
    pub(crate) raster: RasterAsset,
    pub(crate) previous_raster: Option<RasterAsset>,
    pub(crate) transition_kind: TransitionKind,
    pub(crate) transition_progress: f32,
    pub(crate) effects: Vec<FrameEffect>,
}

#[derive(Debug, Clone)]
struct WallpaperEngineAsset {
    wallpaper_path: String,
    assets_path: String,
    options: Option<WallpaperEngineSceneOptions>,
}

enum LoadedAsset {
    Image(ImageAsset),
    Video(VideoAsset),
    WallpaperEngine(WallpaperEngineAsset),
}

struct StaticSceneState {
    outputs: Vec<NormalizedOutput>,
    raster: RasterAsset,
    effects: SceneEffects,
}

struct VideoSceneState {
    outputs: Vec<NormalizedOutput>,
    current_frame: RasterAsset,
    queued_frames: VecDeque<RasterAsset>,
    frame_duration: Duration,
    last_advance_at: Instant,
    effects: SceneEffects,
    #[cfg(feature = "ffmpeg-video")]
    stream: StreamingVideoSource,
}

enum ActiveScene {
    Static(StaticSceneState),
    Video(VideoSceneState),
}

enum TransitionSource {
    Static(HashMap<String, RasterAsset>),
    Video(VideoTransitionState),
}

struct VideoTransitionState {
    outputs: Vec<NormalizedOutput>,
    current_frame: RasterAsset,
    queued_frames: VecDeque<RasterAsset>,
    frame_duration: Duration,
    last_advance_at: Instant,
    #[cfg(feature = "ffmpeg-video")]
    stream: StreamingVideoSource,
}

struct TransitionState {
    source: TransitionSource,
    kind: TransitionKind,
    started_at: Instant,
    duration: Duration,
    easing: TransitionEasing,
}

#[cfg(feature = "ffmpeg-video")]
struct StreamingVideoSource {
    path: String,
    input_context: ffmpeg::format::context::Input,
    decoder: ffmpeg::decoder::Video,
    video_stream_index: usize,
    queue_target: usize,
    pixel_format: Option<String>,
}

#[cfg(feature = "ffmpeg-video")]
impl StreamingVideoSource {
    fn new(path: &str, queue_target: usize) -> Result<Self, String> {
        let (input_context, video_stream_index, decoder) = open_ffmpeg_video_decoder(path)?;

        Ok(Self {
            path: path.to_string(),
            input_context,
            decoder,
            video_stream_index,
            queue_target,
            pixel_format: None,
        })
    }

    fn reset(&mut self) -> Result<(), String> {
        let (input_context, video_stream_index, decoder) = open_ffmpeg_video_decoder(&self.path)?;
        self.input_context = input_context;
        self.video_stream_index = video_stream_index;
        self.decoder = decoder;
        self.pixel_format = None;
        Ok(())
    }
}

pub struct SceneRenderer {
    active_scene: Option<ActiveScene>,
    active_frames: Vec<RenderedFrame>,
    transition_state: Option<TransitionState>,
    presenter: RuntimePresenter,
}

impl SceneRenderer {
    pub fn new() -> Self {
        Self {
            active_scene: None,
            active_frames: Vec::new(),
            transition_state: None,
            presenter: RuntimePresenter::new(),
        }
    }

    pub fn set_scene(&mut self, scene: SceneDefinition) -> Result<(), String> {
        if scene.outputs.is_empty() {
            return Err("Scene must target at least one output.".to_string());
        }

        let outputs = scene
            .outputs
            .into_iter()
            .map(|output| NormalizedOutput {
                id: output.id,
                name: output.name,
                x: output.x,
                y: output.y,
                width: output.width,
                height: output.height,
                scaling_mode: output.scaling_mode.unwrap_or_else(|| "crop".to_string()),
            })
            .collect::<Vec<_>>();

        let transition = normalize_transition(scene.transition.as_ref());
        let effects = normalize_effects(scene.effects.as_deref());
        let transition_kind = match transition.kind {
            TransitionKind::Cut => "cut",
            TransitionKind::Fade => "fade",
            TransitionKind::WipeLeft => "wipe-left",
            TransitionKind::WipeRight => "wipe-right",
        };
        let transition_duration_ms = transition.duration.as_millis() as u64;
        let effect_labels = effect_labels(&effects);

        let loaded_asset = self.load_asset(scene.source)?;

        let previous_scene = self.active_scene.take();

        match loaded_asset {
            LoadedAsset::Image(image) => self.set_static_scene(
                image,
                outputs,
                effects,
                transition,
                previous_scene,
            ),
            LoadedAsset::Video(video) => {
                self.set_video_scene(video, outputs, effects, transition, previous_scene)
            }
            LoadedAsset::WallpaperEngine(wallpaper) => Err(format!(
                "Wallpaper Engine renderer is not implemented yet: {wallpaper_path} ({assets_path}), outputs={}, transition={}#{}, effects={:?}, silent={}, volume={:?}, no_automute={}, no_audio_processing={}, fps={:?}, clamping={:?}, disable_mouse={}, disable_parallax={}, no_fullscreen_pause={}",
                outputs.len(),
                transition_kind,
                transition_duration_ms,
                effect_labels,
                wallpaper
                    .options
                    .as_ref()
                    .and_then(|value| value.silent)
                    .unwrap_or(false),
                wallpaper.options.as_ref().and_then(|value| value.volume),
                wallpaper
                    .options
                    .as_ref()
                    .and_then(|value| value.no_automute)
                    .unwrap_or(false),
                wallpaper
                    .options
                    .as_ref()
                    .and_then(|value| value.no_audio_processing)
                    .unwrap_or(false),
                wallpaper.options.as_ref().and_then(|value| value.fps),
                wallpaper
                    .options
                    .as_ref()
                    .and_then(|value| value.clamping.clone()),
                wallpaper
                    .options
                    .as_ref()
                    .and_then(|value| value.disable_mouse)
                    .unwrap_or(false),
                wallpaper
                    .options
                    .as_ref()
                    .and_then(|value| value.disable_parallax)
                    .unwrap_or(false),
                wallpaper
                    .options
                    .as_ref()
                    .and_then(|value| value.no_fullscreen_pause)
                    .unwrap_or(false),
                wallpaper_path = wallpaper.wallpaper_path,
                assets_path = wallpaper.assets_path,
            )),
        }
    }

    pub fn presenter_id(&self) -> &'static str {
        self.presenter.id()
    }

    pub fn render_preview(
        &mut self,
        scene: SceneDefinition,
        output_path: &str,
        width: u32,
        height: u32,
        output_id: Option<String>,
    ) -> Result<(), String> {
        if scene.outputs.is_empty() {
            return Err("Preview scene must target at least one output.".to_string());
        }
        if width == 0 || height == 0 {
            return Err("Preview size must be non-zero.".to_string());
        }

        let outputs = scene
            .outputs
            .into_iter()
            .map(|output| NormalizedOutput {
                id: output.id,
                name: output.name,
                x: output.x,
                y: output.y,
                width: output.width,
                height: output.height,
                scaling_mode: output.scaling_mode.unwrap_or_else(|| "crop".to_string()),
            })
            .collect::<Vec<_>>();
        let effects = normalize_effects(scene.effects.as_deref());
        let loaded_asset = self.load_asset(scene.source)?;
        let frames = match loaded_asset {
            LoadedAsset::Image(image) => Self::present_raster(&image.raster, &outputs, &effects)?,
            LoadedAsset::Video(video) => {
                let raster = video.initial_frames.first().cloned().ok_or_else(|| {
                    format!(
                        "Video preview needs at least one decoded frame: {}",
                        video.path
                    )
                })?;
                Self::present_raster(&raster, &outputs, &effects)?
            }
            LoadedAsset::WallpaperEngine(wallpaper) => Err(format!(
                "Wallpaper Engine preview is not implemented in walltone-runtime: {} ({})",
                wallpaper.wallpaper_path, wallpaper.assets_path
            ))?,
        };

        let frame = select_preview_frame(&frames, output_id.as_deref())
            .ok_or_else(|| "Preview renderer could not select an output frame.".to_string())?;
        let composed = compose_frame(frame, width, height)?;
        write_preview_png(&composed.raster, output_path)
    }

    pub fn stop(&mut self) -> Result<(), String> {
        self.active_scene = None;
        self.active_frames.clear();
        self.transition_state = None;
        self.presenter.clear()?;
        Ok(())
    }

    pub fn tick(&mut self) -> Result<(), String> {
        self.presenter.pump()?;

        let Some(active_scene) = self.active_scene.as_mut() else {
            return Ok(());
        };

        let mut should_refresh = self.transition_state.is_some();

        if let Some(transition) = self.transition_state.as_mut() {
            if let TransitionSource::Video(video) = &mut transition.source {
                Self::refill_transition_video_queue(video)?;
                if !video.frame_duration.is_zero()
                    && video.last_advance_at.elapsed() >= video.frame_duration
                {
                    advance_transition_video(video)?;
                    should_refresh = true;
                }
            }
        }

        match active_scene {
            ActiveScene::Static(_) => {}
            ActiveScene::Video(video) => {
                Self::refill_video_queue(video)?;
                if video.frame_duration.is_zero()
                    || video.last_advance_at.elapsed() < video.frame_duration
                {
                } else {
                    advance_video_scene(video)?;
                    should_refresh = true;
                }
            }
        }

        if should_refresh {
            self.refresh_scene(false)?;
        }

        Ok(())
    }

    fn load_image_asset(&self, image_path: &str) -> Result<ImageAsset, String> {
        let image = image::open(image_path)
            .map_err(|error| format!("Failed to load image asset {image_path}: {error}"))?;
        let rgba = image.to_rgba8();
        let (width, height) = rgba.dimensions();
        let stride = width as usize * 4;

        Ok(ImageAsset {
            path: image_path.to_string(),
            raster: RasterAsset {
                width,
                height,
                stride,
                data: rgba.into_raw(),
            },
        })
    }

    fn load_video_asset(&self, video_path: &str, mute: bool) -> Result<VideoAsset, String> {
        if video_path.trim().is_empty() {
            return Err("Video asset path cannot be empty.".to_string());
        }

        #[cfg(feature = "ffmpeg-video")]
        {
            return self.load_video_asset_with_ffmpeg(video_path, mute);
        }

        #[cfg(not(feature = "ffmpeg-video"))]
        {
            Ok(VideoAsset {
                path: video_path.to_string(),
                mute,
                duration_ms: None,
                frame_rate: None,
                pixel_format: None,
                initial_frames: Vec::new(),
            })
        }
    }

    #[cfg(feature = "ffmpeg-video")]
    fn load_video_asset_with_ffmpeg(
        &self,
        video_path: &str,
        mute: bool,
    ) -> Result<VideoAsset, String> {
        init_ffmpeg()?;
        let input_context = ffmpeg::format::input(video_path)
            .map_err(|error| format!("Failed to open video asset {video_path}: {error}"))?;

        let stream = input_context
            .streams()
            .best(ffmpeg::media::Type::Video)
            .ok_or_else(|| format!("No video stream found in asset {video_path}"))?;
        let frame_rate = rational_to_f64(stream.rate());
        let mut initial_frames = Vec::new();
        let max_frames = initial_video_frame_budget(frame_rate);
        let queue_target = streaming_video_queue_target(sanitize_frame_rate(frame_rate));
        let mut stream_source = StreamingVideoSource::new(video_path, queue_target)?;

        initial_frames.extend(Self::decode_streaming_video_frames(
            &mut stream_source,
            max_frames,
        )?);

        let duration_ms = if stream.duration() > 0 {
            let time_base = stream.time_base();
            let numerator = i128::from(time_base.numerator());
            let denominator = i128::from(time_base.denominator());
            let duration = i128::from(stream.duration());

            if denominator > 0 {
                Some(((duration * numerator * 1000) / denominator) as u64)
            } else {
                None
            }
        } else {
            None
        };

        Ok(VideoAsset {
            path: video_path.to_string(),
            mute,
            duration_ms,
            frame_rate,
            pixel_format: stream_source.pixel_format.clone(),
            initial_frames,
            stream: stream_source,
        })
    }

    #[cfg(feature = "ffmpeg-video")]
    fn extract_first_frame_buffer(
        frame: &ffmpeg::util::frame::Video,
    ) -> Result<RasterAsset, String> {
        let width = frame.width();
        let height = frame.height();

        if width == 0 || height == 0 {
            return Err("Decoded video frame has invalid size.".to_string());
        }

        let mut scaler = ScalingContext::get(
            frame.format(),
            width,
            height,
            Pixel::RGBA,
            width,
            height,
            Flags::BILINEAR,
        )
        .map_err(|error| format!("Failed to create FFmpeg scaler: {error}"))?;

        let mut rgba_frame = ffmpeg::util::frame::Video::new(Pixel::RGBA, width, height);
        scaler
            .run(frame, &mut rgba_frame)
            .map_err(|error| format!("Failed to convert decoded frame to RGBA: {error}"))?;

        let stride = rgba_frame.stride(0);
        let src = rgba_frame.data(0);
        let row_bytes = width as usize * 4;
        let mut data = Vec::with_capacity(row_bytes * height as usize);

        for row in 0..height as usize {
            let start = row * stride;
            let end = start + row_bytes;
            data.extend_from_slice(&src[start..end]);
        }

        Ok(RasterAsset {
            width,
            height,
            stride,
            data,
        })
    }

    fn load_wallpaper_engine_asset(
        &self,
        wallpaper_path: &str,
        assets_path: &str,
        options: Option<WallpaperEngineSceneOptions>,
    ) -> Result<WallpaperEngineAsset, String> {
        if wallpaper_path.trim().is_empty() {
            return Err("Wallpaper Engine wallpaper path cannot be empty.".to_string());
        }

        if assets_path.trim().is_empty() {
            return Err("Wallpaper Engine assets path cannot be empty.".to_string());
        }

        Ok(WallpaperEngineAsset {
            wallpaper_path: wallpaper_path.to_string(),
            assets_path: assets_path.to_string(),
            options,
        })
    }

    fn load_asset(&self, source: SceneSource) -> Result<LoadedAsset, String> {
        match source {
            SceneSource::Image { image_path } => {
                self.load_image_asset(&image_path).map(LoadedAsset::Image)
            }
            SceneSource::Video {
                video_path,
                options,
            } => self
                .load_video_asset(
                    &video_path,
                    options.and_then(|value| value.mute).unwrap_or(false),
                )
                .map(LoadedAsset::Video),
            SceneSource::WallpaperEngine {
                wallpaper_path,
                assets_path,
                options,
            } => self
                .load_wallpaper_engine_asset(&wallpaper_path, &assets_path, options)
                .map(LoadedAsset::WallpaperEngine),
        }
    }

    fn present_raster(
        raster: &RasterAsset,
        outputs: &[NormalizedOutput],
        effects: &[FrameEffect],
    ) -> Result<Vec<RenderedFrame>, String> {
        validate_raster(raster)?;
        Ok(outputs
            .iter()
            .map(|output| RenderedFrame {
                output_id: output.id.clone(),
                output_name: output.name.clone(),
                output_x: output.x,
                output_y: output.y,
                output_width: output.width,
                output_height: output.height,
                scaling_mode: output.scaling_mode.clone(),
                raster: raster.clone(),
                previous_raster: None,
                transition_kind: TransitionKind::Cut,
                transition_progress: 1.0,
                effects: effects.to_vec(),
            })
            .collect())
    }

    fn set_static_scene(
        &mut self,
        image: ImageAsset,
        outputs: Vec<NormalizedOutput>,
        effects: SceneEffects,
        transition: SceneTransitionConfig,
        previous_scene: Option<ActiveScene>,
    ) -> Result<(), String> {
        if image.raster.width == 0 || image.raster.height == 0 {
            return Err(format!("Image asset has invalid size: {}", image.path));
        }

        if image.raster.data.is_empty() {
            return Err(format!("Image asset has no pixel data: {}", image.path));
        }

        self.active_scene = Some(ActiveScene::Static(StaticSceneState {
            outputs,
            raster: image.raster,
            effects,
        }));
        self.begin_transition(transition, previous_scene);
        self.refresh_scene(true)
    }

    fn set_video_scene(
        &mut self,
        video: VideoAsset,
        outputs: Vec<NormalizedOutput>,
        effects: SceneEffects,
        transition: SceneTransitionConfig,
        previous_scene: Option<ActiveScene>,
    ) -> Result<(), String> {
        if video.initial_frames.is_empty() {
            return Err(format!(
                "Video renderer needs decoded frames for presentation: {} (mute={}, duration_ms={:?}, frame_rate={:?}, pixel_format={:?})",
                video.path, video.mute, video.duration_ms, video.frame_rate, video.pixel_format
            ));
        }

        let frame_rate = sanitize_frame_rate(video.frame_rate);
        let mut initial_frames = VecDeque::from(video.initial_frames);
        let current_frame = initial_frames.pop_front().ok_or_else(|| {
            format!(
                "Video renderer could not select an initial frame: {}",
                video.path
            )
        })?;
        let mut scene = VideoSceneState {
            outputs,
            current_frame,
            queued_frames: initial_frames,
            frame_duration: frame_duration_from_rate(frame_rate),
            last_advance_at: Instant::now(),
            effects,
            #[cfg(feature = "ffmpeg-video")]
            stream: video.stream,
        };
        Self::refill_video_queue(&mut scene)?;
        self.active_scene = Some(ActiveScene::Video(scene));
        self.begin_transition(transition, previous_scene);
        self.refresh_scene(true)
    }

    fn refresh_scene(&mut self, reset_video_clock: bool) -> Result<(), String> {
        let mut frames = match self.active_scene.as_mut() {
            Some(ActiveScene::Static(scene)) => {
                Self::present_raster(&scene.raster, &scene.outputs, &scene.effects)?
            }
            Some(ActiveScene::Video(scene)) => {
                if reset_video_clock {
                    scene.last_advance_at = Instant::now();
                }
                Self::present_raster(&scene.current_frame, &scene.outputs, &scene.effects)?
            }
            None => return Ok(()),
        };

        self.apply_transition(&mut frames);
        self.replace_active_frames(frames)
    }

    #[cfg(feature = "ffmpeg-video")]
    fn refill_video_queue(video: &mut VideoSceneState) -> Result<(), String> {
        Self::refill_video_like_queue(
            &mut video.queued_frames,
            video.stream.queue_target,
            &mut video.stream,
        )
    }

    #[cfg(not(feature = "ffmpeg-video"))]
    fn refill_video_queue(_video: &mut VideoSceneState) -> Result<(), String> {
        Ok(())
    }

    #[cfg(feature = "ffmpeg-video")]
    fn refill_transition_video_queue(video: &mut VideoTransitionState) -> Result<(), String> {
        Self::refill_video_like_queue(
            &mut video.queued_frames,
            video.stream.queue_target,
            &mut video.stream,
        )
    }

    #[cfg(not(feature = "ffmpeg-video"))]
    fn refill_transition_video_queue(_video: &mut VideoTransitionState) -> Result<(), String> {
        Ok(())
    }

    #[cfg(feature = "ffmpeg-video")]
    fn refill_video_like_queue(
        queued_frames: &mut VecDeque<RasterAsset>,
        queue_target: usize,
        stream: &mut StreamingVideoSource,
    ) -> Result<(), String> {
        if queued_frames.len() >= queue_target / 2 {
            return Ok(());
        }

        let missing = queue_target.saturating_sub(queued_frames.len());
        if missing == 0 {
            return Ok(());
        }

        let decoded = Self::decode_streaming_video_frames(stream, missing)?;
        queued_frames.extend(decoded);
        Ok(())
    }

    #[cfg(feature = "ffmpeg-video")]
    fn decode_streaming_video_frames(
        stream: &mut StreamingVideoSource,
        target_count: usize,
    ) -> Result<Vec<RasterAsset>, String> {
        if target_count == 0 {
            return Ok(Vec::new());
        }

        let mut decoded = Vec::with_capacity(target_count);
        let mut restarted = false;

        loop {
            let video_stream_index = stream.video_stream_index;
            let path = stream.path.clone();
            let input_context = &mut stream.input_context;
            let decoder = &mut stream.decoder;
            let pixel_format = &mut stream.pixel_format;

            for (packet_stream, packet) in input_context.packets() {
                if packet_stream.index() != video_stream_index {
                    continue;
                }

                decoder.send_packet(&packet).map_err(|error| {
                    format!("Failed to send streaming video packet for {path}: {error}")
                })?;

                Self::drain_stream_decoder_frames(
                    decoder,
                    pixel_format,
                    &mut decoded,
                    target_count,
                )?;
                if decoded.len() >= target_count {
                    return Ok(decoded);
                }
            }

            decoder.send_eof().map_err(|error| {
                format!("Failed to flush streaming video decoder for {path}: {error}")
            })?;
            Self::drain_stream_decoder_frames(decoder, pixel_format, &mut decoded, target_count)?;
            if decoded.len() >= target_count {
                return Ok(decoded);
            }

            if restarted {
                stream.reset()?;
                break;
            }

            stream.reset()?;
            restarted = true;
        }

        Ok(decoded)
    }

    #[cfg(feature = "ffmpeg-video")]
    fn drain_stream_decoder_frames(
        decoder: &mut ffmpeg::decoder::Video,
        pixel_format: &mut Option<String>,
        decoded: &mut Vec<RasterAsset>,
        target_count: usize,
    ) -> Result<(), String> {
        while decoded.len() < target_count {
            let mut frame = ffmpeg::util::frame::Video::empty();
            if decoder.receive_frame(&mut frame).is_err() {
                break;
            }

            if pixel_format.is_none() {
                *pixel_format = Some(format!("{:?}", frame.format()));
            }

            decoded.push(Self::extract_first_frame_buffer(&frame)?);
        }

        Ok(())
    }

    fn replace_active_frames(&mut self, frames: Vec<RenderedFrame>) -> Result<(), String> {
        if frames.is_empty() {
            return Err("Rendered frame list cannot be empty.".to_string());
        }

        for frame in &frames {
            validate_raster(&frame.raster)?;
        }

        self.active_frames = frames;
        self.presenter.present(&self.active_frames)?;
        Ok(())
    }

    fn begin_transition(
        &mut self,
        transition: SceneTransitionConfig,
        previous_scene: Option<ActiveScene>,
    ) {
        if transition.kind != TransitionKind::Fade
            || transition.duration.is_zero()
            || self.active_frames.is_empty()
        {
            self.transition_state = None;
            return;
        }

        let Some(source) = self.transition_source_from_previous(previous_scene) else {
            self.transition_state = None;
            return;
        };
        self.transition_state = Some(TransitionState {
            source,
            kind: transition.kind,
            started_at: Instant::now(),
            duration: transition.duration,
            easing: transition.easing,
        });
    }

    fn transition_source_from_previous(
        &self,
        previous_scene: Option<ActiveScene>,
    ) -> Option<TransitionSource> {
        match previous_scene {
            Some(ActiveScene::Video(video)) => {
                Some(TransitionSource::Video(VideoTransitionState {
                    outputs: video.outputs,
                    current_frame: video.current_frame,
                    queued_frames: video.queued_frames,
                    frame_duration: video.frame_duration,
                    last_advance_at: Instant::now(),
                    #[cfg(feature = "ffmpeg-video")]
                    stream: video.stream,
                }))
            }
            Some(ActiveScene::Static(_)) | None => {
                let frames = self
                    .active_frames
                    .iter()
                    .map(|frame| (frame.output_id.clone(), frame.raster.clone()))
                    .collect::<HashMap<_, _>>();
                if frames.is_empty() {
                    None
                } else {
                    Some(TransitionSource::Static(frames))
                }
            }
        }
    }

    fn apply_transition(&mut self, frames: &mut [RenderedFrame]) {
        let Some(transition) = self.transition_state.as_ref() else {
            return;
        };

        let duration_secs = transition.duration.as_secs_f32();
        let linear_progress = if duration_secs <= 0.0 {
            1.0
        } else {
            (transition.started_at.elapsed().as_secs_f32() / duration_secs).clamp(0.0, 1.0)
        };
        let progress = apply_transition_easing(linear_progress, transition.easing);
        let from_frames = transition_source_frames(&transition.source);

        for frame in frames {
            frame.transition_kind = transition.kind;
            frame.transition_progress = progress;
            frame.previous_raster = from_frames.get(&frame.output_id).cloned();
        }

        if progress >= 1.0 {
            self.transition_state = None;
        }
    }

    #[allow(dead_code)]
    fn active_frames(&self) -> &[RenderedFrame] {
        &self.active_frames
    }
}

fn select_preview_frame<'a>(
    frames: &'a [RenderedFrame],
    output_id: Option<&str>,
) -> Option<&'a RenderedFrame> {
    if frames.is_empty() {
        return None;
    }

    if let Some(output_id) = output_id {
        if let Some(frame) = frames.iter().find(|frame| {
            frame.output_id == output_id || frame.output_name.as_deref() == Some(output_id)
        }) {
            return Some(frame);
        }
    }

    frames.first()
}

fn write_preview_png(raster: &RasterAsset, output_path: &str) -> Result<(), String> {
    let path = Path::new(output_path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            format!(
                "Failed to create preview directory {}: {error}",
                parent.display()
            )
        })?;
    }

    let file = File::create(path)
        .map_err(|error| format!("Failed to create preview PNG {}: {error}", path.display()))?;
    let encoder = PngEncoder::new(file);
    encoder
        .write_image(
            &raster.data,
            raster.width,
            raster.height,
            ColorType::Rgba8.into(),
        )
        .map_err(|error| format!("Failed to write preview PNG {}: {error}", path.display()))
}

#[cfg(feature = "ffmpeg-video")]
fn rational_to_f64(rational: ffmpeg::Rational) -> Option<f64> {
    let numerator = rational.numerator();
    let denominator = rational.denominator();

    if denominator == 0 {
        None
    } else {
        Some(f64::from(numerator) / f64::from(denominator))
    }
}

#[cfg(feature = "ffmpeg-video")]
fn init_ffmpeg() -> Result<(), String> {
    static INIT: Once = Once::new();
    static mut INIT_RESULT: Option<Result<(), String>> = None;

    INIT.call_once(|| {
        let result =
            ffmpeg::init().map_err(|error| format!("Failed to initialize FFmpeg: {error}"));

        unsafe {
            INIT_RESULT = Some(result);
        }
    });

    unsafe {
        INIT_RESULT
            .clone()
            .unwrap_or_else(|| Err("FFmpeg initialization state was not recorded.".to_string()))
    }
}

#[cfg(feature = "ffmpeg-video")]
fn open_ffmpeg_video_decoder(
    video_path: &str,
) -> Result<
    (
        ffmpeg::format::context::Input,
        usize,
        ffmpeg::decoder::Video,
    ),
    String,
> {
    let input_context = ffmpeg::format::input(video_path)
        .map_err(|error| format!("Failed to open video asset {video_path}: {error}"))?;
    let stream = input_context
        .streams()
        .best(ffmpeg::media::Type::Video)
        .ok_or_else(|| format!("No video stream found in asset {video_path}"))?;
    let video_stream_index = stream.index();
    let context = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
        .map_err(|error| format!("Failed to read codec parameters for {video_path}: {error}"))?;
    let decoder = context
        .decoder()
        .video()
        .map_err(|error| format!("Failed to create video decoder for {video_path}: {error}"))?;

    Ok((input_context, video_stream_index, decoder))
}

fn sanitize_frame_rate(frame_rate: Option<f64>) -> f64 {
    match frame_rate {
        Some(value) if value.is_finite() && value > 0.0 => value,
        _ => 30.0,
    }
}

fn frame_duration_from_rate(frame_rate: f64) -> Duration {
    if !frame_rate.is_finite() || frame_rate <= 0.0 {
        return Duration::from_millis(33);
    }

    Duration::from_secs_f64(1.0 / frame_rate)
}

#[cfg(feature = "ffmpeg-video")]
fn initial_video_frame_budget(frame_rate: Option<f64>) -> usize {
    let sanitized = sanitize_frame_rate(frame_rate).round().clamp(12.0, 60.0) as usize;
    sanitized * 2
}

#[cfg(feature = "ffmpeg-video")]
fn streaming_video_queue_target(frame_rate: f64) -> usize {
    let sanitized = frame_rate.round().clamp(12.0, 60.0) as usize;
    sanitized * 3
}

fn advance_video_scene(video: &mut VideoSceneState) -> Result<(), String> {
    let mut advanced = false;

    while !video.frame_duration.is_zero() && video.last_advance_at.elapsed() >= video.frame_duration
    {
        let Some(next_frame) = video.queued_frames.pop_front() else {
            break;
        };

        video.current_frame = next_frame;
        video.last_advance_at += video.frame_duration;
        advanced = true;
    }

    if !advanced {
        return Ok(());
    }

    Ok(())
}

fn advance_transition_video(video: &mut VideoTransitionState) -> Result<(), String> {
    let mut advanced = false;

    while !video.frame_duration.is_zero() && video.last_advance_at.elapsed() >= video.frame_duration
    {
        let Some(next_frame) = video.queued_frames.pop_front() else {
            break;
        };

        video.current_frame = next_frame;
        video.last_advance_at += video.frame_duration;
        advanced = true;
    }

    if !advanced {
        return Ok(());
    }

    Ok(())
}

fn transition_source_frames(source: &TransitionSource) -> HashMap<String, RasterAsset> {
    match source {
        TransitionSource::Static(frames) => frames.clone(),
        TransitionSource::Video(video) => video
            .outputs
            .iter()
            .map(|output| (output.id.clone(), video.current_frame.clone()))
            .collect(),
    }
}

fn validate_raster(raster: &RasterAsset) -> Result<(), String> {
    let row_bytes = raster.width as usize * 4;
    if raster.data.len() != row_bytes * raster.height as usize {
        return Err(format!(
            "Raster byte length does not match dimensions: {}x{} stride={} bytes={}",
            raster.width,
            raster.height,
            raster.stride,
            raster.data.len()
        ));
    }

    Ok(())
}

fn normalize_transition(transition: Option<&SceneTransition>) -> SceneTransitionConfig {
    let kind = match transition.map(|value| value.kind.trim().to_ascii_lowercase()) {
        Some(kind) if kind == "fade" || kind == "crossfade" => TransitionKind::Fade,
        Some(kind) if kind == "wipe-left" || kind == "wipeleft" => TransitionKind::WipeLeft,
        Some(kind) if kind == "wipe-right" || kind == "wiperight" => TransitionKind::WipeRight,
        _ => TransitionKind::Cut,
    };
    let easing = match transition
        .and_then(|value| value.easing.as_ref())
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("ease-in") | Some("easein") => TransitionEasing::EaseIn,
        Some("ease-out") | Some("easeout") => TransitionEasing::EaseOut,
        Some("ease-in-out") | Some("easeinout") => TransitionEasing::EaseInOut,
        _ => TransitionEasing::Linear,
    };
    let duration = Duration::from_millis(
        transition
            .and_then(|value| value.duration_ms)
            .unwrap_or_default(),
    );

    SceneTransitionConfig {
        kind,
        duration,
        easing,
    }
}

fn normalize_effects(effects: Option<&[SceneEffect]>) -> SceneEffects {
    let mut normalized: SceneEffects = Vec::new();

    for effect in effects.unwrap_or_default() {
        let intensity = effect.intensity.unwrap_or(1.0).clamp(0.0, 1.0);
        match effect.kind.trim().to_ascii_lowercase().as_str() {
            "dim" | "darken" => normalized.push(FrameEffect::Dim { intensity }),
            "grayscale" | "desaturate" => normalized.push(FrameEffect::Grayscale { intensity }),
            "vignette" => normalized.push(FrameEffect::Vignette { intensity }),
            "sepia" => normalized.push(FrameEffect::Sepia { intensity }),
            "tint" => {
                normalized.push(FrameEffect::Tint {
                    intensity,
                    color: effect
                        .color
                        .as_deref()
                        .and_then(parse_hex_color)
                        .unwrap_or([1.0, 1.0, 1.0]),
                });
            }
            "blur" => {
                let radius = effect.radius.unwrap_or((intensity * 12.0).max(1.0));
                normalized.push(FrameEffect::Blur {
                    intensity,
                    radius: radius.clamp(0.0, 64.0),
                });
            }
            _ => {}
        }
    }

    normalized
}

fn effect_labels(effects: &[FrameEffect]) -> Vec<String> {
    effects
        .iter()
        .map(|effect| match effect {
            FrameEffect::Dim { intensity } => format!("dim@{intensity}"),
            FrameEffect::Grayscale { intensity } => format!("grayscale@{intensity}"),
            FrameEffect::Vignette { intensity } => format!("vignette@{intensity}"),
            FrameEffect::Sepia { intensity } => format!("sepia@{intensity}"),
            FrameEffect::Tint { intensity, color } => format!(
                "tint@{}#{:02x}{:02x}{:02x}",
                intensity,
                (color[0] * 255.0).round().clamp(0.0, 255.0) as u8,
                (color[1] * 255.0).round().clamp(0.0, 255.0) as u8,
                (color[2] * 255.0).round().clamp(0.0, 255.0) as u8
            ),
            FrameEffect::Blur { intensity, radius } => format!("blur@{}r{}", intensity, radius),
        })
        .collect()
}

fn apply_transition_easing(progress: f32, easing: TransitionEasing) -> f32 {
    let progress = progress.clamp(0.0, 1.0);
    match easing {
        TransitionEasing::Linear => progress,
        TransitionEasing::EaseIn => progress * progress,
        TransitionEasing::EaseOut => 1.0 - (1.0 - progress) * (1.0 - progress),
        TransitionEasing::EaseInOut => {
            if progress < 0.5 {
                2.0 * progress * progress
            } else {
                1.0 - ((-2.0 * progress + 2.0).powi(2) / 2.0)
            }
        }
    }
}

fn parse_hex_color(value: &str) -> Option<[f32; 3]> {
    let normalized = value.trim().trim_start_matches('#');
    let expanded = match normalized.len() {
        6 => normalized.to_string(),
        3 => normalized
            .chars()
            .flat_map(|ch| [ch, ch])
            .collect::<String>(),
        _ => return None,
    };

    let red = u8::from_str_radix(&expanded[0..2], 16).ok()?;
    let green = u8::from_str_radix(&expanded[2..4], 16).ok()?;
    let blue = u8::from_str_radix(&expanded[4..6], 16).ok()?;
    Some([
        red as f32 / 255.0,
        green as f32 / 255.0,
        blue as f32 / 255.0,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_raster(width: u32, height: u32, rgba: [u8; 4]) -> RasterAsset {
        let mut data = Vec::with_capacity(width as usize * height as usize * 4);
        for _ in 0..(width as usize * height as usize) {
            data.extend_from_slice(&rgba);
        }
        RasterAsset {
            width,
            height,
            stride: width as usize * 4,
            data,
        }
    }

    #[test]
    fn normalize_effects_preserves_order() {
        let effects = vec![
            SceneEffect {
                kind: "tint".to_string(),
                intensity: Some(0.4),
                color: Some("#336699".to_string()),
                radius: None,
            },
            SceneEffect {
                kind: "blur".to_string(),
                intensity: Some(0.6),
                color: None,
                radius: Some(8.0),
            },
            SceneEffect {
                kind: "dim".to_string(),
                intensity: Some(0.2),
                color: None,
                radius: None,
            },
        ];

        let normalized = normalize_effects(Some(&effects));
        assert!(matches!(normalized[0], FrameEffect::Tint { .. }));
        assert!(matches!(normalized[1], FrameEffect::Blur { .. }));
        assert!(matches!(normalized[2], FrameEffect::Dim { .. }));
    }

    #[test]
    fn transition_source_frames_maps_video_outputs() {
        let raster = solid_raster(2, 2, [10, 20, 30, 255]);
        let source = TransitionSource::Video(VideoTransitionState {
            outputs: vec![
                NormalizedOutput {
                    id: "HDMI-A-1".to_string(),
                    name: Some("HDMI-A-1".to_string()),
                    x: Some(0),
                    y: Some(0),
                    width: Some(1920),
                    height: Some(1080),
                    scaling_mode: "fill".to_string(),
                },
                NormalizedOutput {
                    id: "eDP-1".to_string(),
                    name: Some("eDP-1".to_string()),
                    x: Some(1920),
                    y: Some(0),
                    width: Some(2560),
                    height: Some(1600),
                    scaling_mode: "fill".to_string(),
                },
            ],
            current_frame: raster.clone(),
            queued_frames: VecDeque::new(),
            frame_duration: Duration::from_millis(16),
            last_advance_at: Instant::now(),
            #[cfg(feature = "ffmpeg-video")]
            stream: panic!("ffmpeg stream should not be constructed in this test"),
        });

        let mapped = transition_source_frames(&source);
        assert_eq!(mapped.len(), 2);
        assert_eq!(mapped["HDMI-A-1"].data, raster.data);
        assert_eq!(mapped["eDP-1"].data, raster.data);
    }

    #[test]
    fn transition_source_from_previous_video_keeps_video_state() {
        let mut renderer = SceneRenderer::new();
        renderer.active_frames = vec![RenderedFrame {
            output_id: "HDMI-A-1".to_string(),
            output_name: Some("HDMI-A-1".to_string()),
            output_x: Some(0),
            output_y: Some(0),
            output_width: Some(1920),
            output_height: Some(1080),
            scaling_mode: "fill".to_string(),
            raster: solid_raster(1, 1, [1, 2, 3, 255]),
            previous_raster: None,
            transition_kind: TransitionKind::Cut,
            transition_progress: 1.0,
            effects: Vec::new(),
        }];

        let previous = ActiveScene::Video(VideoSceneState {
            outputs: vec![NormalizedOutput {
                id: "HDMI-A-1".to_string(),
                name: Some("HDMI-A-1".to_string()),
                x: Some(0),
                y: Some(0),
                width: Some(1920),
                height: Some(1080),
                scaling_mode: "fill".to_string(),
            }],
            current_frame: solid_raster(1, 1, [4, 5, 6, 255]),
            queued_frames: VecDeque::from(vec![solid_raster(1, 1, [7, 8, 9, 255])]),
            frame_duration: Duration::from_millis(33),
            last_advance_at: Instant::now(),
            effects: Vec::new(),
            #[cfg(feature = "ffmpeg-video")]
            stream: panic!("ffmpeg stream should not be constructed in this test"),
        });

        let source = renderer
            .transition_source_from_previous(Some(previous))
            .expect("video transition source should exist");

        assert!(matches!(source, TransitionSource::Video(_)));
    }

    #[test]
    fn normalize_transition_supports_wipe_variants() {
        let left = normalize_transition(Some(&SceneTransition {
            kind: "wipe-left".to_string(),
            duration_ms: Some(300),
            easing: None,
        }));
        let right = normalize_transition(Some(&SceneTransition {
            kind: "wipe-right".to_string(),
            duration_ms: Some(300),
            easing: None,
        }));

        assert!(matches!(left.kind, TransitionKind::WipeLeft));
        assert!(matches!(right.kind, TransitionKind::WipeRight));
    }
}

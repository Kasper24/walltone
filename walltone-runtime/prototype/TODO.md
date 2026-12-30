# walltone-runtime TODO

This backlog is ordered by dependency, but grouped around the product tracks that make `walltone-runtime` shippable:
- renderer and scene model
- video decode/playback
- platform presenters
- output identity

## 1. Renderer clock and scene runtime

Status: `completed`

Plan:
- move from request/response-only execution to a persistent render loop
- keep scene state alive inside the renderer instead of only caching the last rendered frame
- advance animated sources on each tick without making Electron the clock

Implementation tranche:
- add a background render loop in `main.rs`
- add renderer `tick()` support
- keep static and video scenes as active runtime state

## 2. Video playback foundation

Status: `completed`

Plan:
- decode more than one frame for FFmpeg-backed video scenes
- keep decoded frames in the renderer’s raster asset format
- advance the active video frame from renderer time state

Implementation tranche:
- decode a bounded preview frame set with FFmpeg
- use frame-rate metadata to select the current frame
- loop decoded frames for now instead of introducing full streaming decode immediately

## 3. Wayland presenter event loop

Status: `completed`

Plan:
- keep dispatching compositor events after `set_scene`
- refresh output surfaces when animated frames change
- improve output/frame assignment when monitor ids do not exactly match Wayland names

Implementation tranche:
- add a non-blocking Wayland `pump()`
- pump Wayland from the renderer loop
- keep the current per-output `wl_shm` path, but make it refreshable
- add a native `wgpu::Surface` path for Wayland layer-shell surfaces when the GPU compositor is enabled

## 4. Output identity normalization

Status: `in progress`

Plan:
- unify runtime output ids across Electron monitor discovery and platform presenters
- stop relying on best-effort string matching in platform backends
- define one canonical output identity model per OS

Implementation tranche:
- carry richer output identity through the Electron -> runtime scene contract
- stop emitting blank monitor ids by falling back to stable Electron display ids
- let the Wayland presenter match outputs by connector/name first, then compositor-space position, then unique size
- let the Windows presenter normalize Windows monitor names before falling back to compositor-space position and size
- let the macOS presenter match `NSScreenNumber` first, then screen origin, then unique size
- later: harden cross-platform output identity so Electron can emit one canonical display identity shape for Windows, macOS, and Wayland

## 5. GPU render backend

Status: `in progress`

Plan:
- introduce a GPU-backed compositor with `wgpu`
- move scaling, transitions, and effects out of CPU blit code
- keep the presenter layer thin by handing it ready-to-present surfaces/buffers

Implementation tranche:
- move output scaling/composition into a dedicated compositor module
- make platform presenters consume compositor output instead of raw scene rasters
- add an opt-in `wgpu` compositor backend behind the same boundary
- bind Wayland `linux-dmabuf` feedback so presenters can detect whether a zero-copy path is even available
- add direct Wayland `wgpu::Surface` presentation so the layer-shell presenter no longer depends on GPU readback in `wgpu` mode
- thread scene-level fade transitions and basic effect uniforms through both the software compositor and the direct Wayland `wgpu` presenter
- keep platform presentation behind a runtime presenter boundary so Wayland, Windows, and macOS can share the renderer core instead of embedding platform logic in `SceneRenderer`
- later: add equivalent native GPU presentation paths for Windows and macOS

## 6. Transition and effect expansion

Status: `in progress`

Plan:
- keep the new transition/effect model renderer-owned instead of presenter-owned
- expand beyond entry fades and simple color transforms
- make animated/video scenes transition cleanly without resetting behavior across platforms

Implementation tranche:
- support scene-entry `fade` transitions using the previous rendered frame set
- keep outgoing video scenes alive inside transition state so video-to-image and video-to-video fades advance both sides instead of freezing the old frame
- support bounded directional wipe transitions with shared software and `wgpu` behavior
- support basic `dim` / `darken`, `grayscale` / `desaturate`, `vignette`, and `sepia` effects in compositor output
- add transition easing and parameterized effect input, with `tint.color` as the first implemented parameterized effect
- make `blur.radius` real across software composition and the native Wayland `wgpu` presenter
- preserve scene effect order through the renderer and apply ordered effect chains in the software compositor
- bring the direct `wgpu` path to ordered-stack parity using multi-pass GPU composition
- later: add stronger blur controls and deeper transition types beyond `fade` / `wipe-left` / `wipe-right`

## 7. GPU effect-stack parity

Status: `completed`

Plan:
- keep the direct Wayland `wgpu` presenter aligned with the software compositor
- stop collapsing ordered effect chains into one aggregated state on the GPU path
- move toward one shared effect execution model across software and GPU backends

Implementation tranche:
- renderer preserves ordered effect chains
- software compositor applies them in order
- `wgpu` compositor now runs base composition plus ordered effect passes instead of collapsing the chain
- native Wayland `wgpu` presentation now uses the same ordered multi-pass effect execution model
- neighborhood effects like `blur` now run as effect passes instead of single-pass aggregate approximations

## 8. Streaming video decode

Status: `in progress`

Plan:
- replace bounded preview-frame decode with a real decode pipeline
- support long videos without preloading large frame sets into memory
- coordinate decode, timing, and presentation across platforms

Implementation tranche:
- keep only a bounded in-memory queue in the renderer
- refill that queue by decoding additional frames on demand
- loop video by reopening decode from frame zero when the queue reaches EOF
- keep a persistent decoder/demuxer session per active video scene
- later: replace software frame conversion and simple EOF looping with a fuller streaming pipeline

## 9. Cross-platform presenters

Status: `in progress`

Plan:
- keep Wayland as the first native presenter
- add Windows and macOS background-surface presenters behind the same renderer
- reuse the same scene/runtime logic and renderer outputs on all platforms

Implementation tranche:
- extract a runtime presenter boundary so the renderer no longer owns Wayland directly
- keep Wayland as the first real implementation behind that boundary
- add Windows/macOS placeholder presenters so runtime selection and product shape are in place before native implementations land
- implement the first native Windows background presentation path with desktop-hosted wallpaper windows and shared renderer frame blits
- implement the first native macOS desktop-level presentation path with borderless per-screen AppKit windows and shared renderer frame updates
- next: harden Windows/macOS output identity and move both desktop presenters toward native GPU paths

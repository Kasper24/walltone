# walltone-runtime

`walltone-runtime` is the planned native wallpaper backend for Walltone.

It will eventually own:

- a cross-platform scene renderer for wallpapers
- image/video scene loading
- transition and effect rendering
- output composition and presentation
- IPC between the Electron app and the runtime

## Current status

This crate now exposes the native runtime daemon used by the Electron app for image and video wallpapers. Wallpaper Engine remains an explicit command-driven exception on the Electron side for now.

For manual runtime testing without hand-writing IPC JSON, the binary also exposes direct scene commands:

```sh
cargo run --manifest-path walltone-runtime/Cargo.toml -- show-image --path /absolute/path/to/image.png
cargo run --manifest-path walltone-runtime/Cargo.toml -- show-video --path /absolute/path/to/video.mp4 --mute
```

The manual CLI now mirrors the IPC `scene.outputs` array model:

- repeat `--output` to target multiple runtime output ids
- repeat `--output-name` to target multiple compositor/display connector names
- if you only pass `--output-name`, the CLI reuses that value as the output id
- explicit output targets do not spill onto unmatched outputs

You can add output and transition hints:

```sh
WALLTONE_COMPOSITOR=wgpu cargo run \
  --manifest-path walltone-runtime/Cargo.toml \
  --features 'wayland-layer-shell wgpu-compositor' \
  -- show-image \
  --path /absolute/path/to/image.png \
  --output HDMI-A-1 \
  --output-name HDMI-A-1 \
  --scaling fill \
  --transition wipe-left \
  --duration-ms 800
```

You can also target multiple outputs in one command:

```sh
cargo run \
  --manifest-path walltone-runtime/Cargo.toml \
  --features 'wayland-layer-shell' \
  -- show-image \
  --path /absolute/path/to/image.png \
  --output-name DP-3 \
  --output-name HDMI-A-1 \
  --scaling fill
```

The current milestone wires scene requests through the daemon. Right now:

- image scenes are supported
- image scenes are decoded into in-memory RGBA raster frames owned by the runtime
- the runtime now owns a persistent render loop instead of only reacting synchronously to requests
- video scenes now use a bounded renderer-owned frame queue instead of assuming the whole clip stays resident in memory
- with `ffmpeg-video`, that queue is refilled from a persistent FFmpeg demuxer/decoder session owned by the active scene
- scene-level `fade` transitions are now implemented in the renderer and carried through both the software compositor and the native Wayland `wgpu` path
- when a fade starts from a video scene, the outgoing video now keeps advancing inside transition state instead of freezing on one stale raster
- bounded directional `wipe-left` and `wipe-right` transitions now run through the same shared software and `wgpu` compositor model
- transition configs can now carry easing, and fade transitions honor `linear`, `ease-in`, `ease-out`, and `ease-in-out`
- effect configs can now carry parameters, with `tint` supporting a `color` parameter and `blur` supporting a `radius` parameter
- scene-level `dim` / `darken`, `grayscale` / `desaturate`, `vignette`, `sepia`, parameterized `tint`, and radius-based `blur` effects now affect composed output instead of being ignored as metadata
- the renderer now preserves effect order from the scene definition instead of collapsing effects immediately into one fixed bucket
- the software compositor now applies those effects as an ordered chain
- the `wgpu` compositor and native Wayland `wgpu` presenter now apply that same ordered chain through explicit GPU base/effect passes instead of an aggregated one-shot approximation
- Wallpaper Engine scenes still return explicit not-implemented errors inside the runtime, so the Electron app still dispatches those through `linux-wallpaperengine`
- the runtime has been simplified to `ipc`, `scene`, and `renderer`
- the renderer currently owns validation, normalization, decoding, active scene state, and in-memory frame state
- output scaling/composition now goes through a dedicated compositor module instead of living in the Wayland presenter
- platform presentation now goes through a runtime presenter boundary instead of being hard-wired to Wayland inside the renderer
- an opt-in `wgpu` compositor backend now exists behind the `wgpu-compositor` Cargo feature
- with `wayland-layer-shell`, the runtime can present rendered frames through native `wl_shm` + `layer-shell`
- with both `wayland-layer-shell` and `wgpu-compositor`, Wayland can also render directly into native layer-shell `wgpu::Surface`s instead of forcing GPU readback through `wl_shm`
- Windows presentation now has a native runtime path on Windows: the presenter enumerates monitors, normalizes Windows display identities, creates WorkerW-hosted wallpaper windows, and blits renderer-owned RGBA frames into them with GDI
- macOS presentation now has a first native runtime path on macOS: the presenter enumerates `NSScreen`s, creates desktop-level borderless windows per screen, and pushes renderer-owned frames into `NSImageView`s without shelling out to another wallpaper tool
- the Wayland presenter now also binds `linux-dmabuf` feedback where the compositor supports it, so the runtime can track whether a future zero-copy import path is available per surface
- the Wayland presenter now creates per-output layer surfaces, pumps compositor events from the render loop, and matches outputs by connector/name, compositor-space position, and size hints before falling back positionally

## NixOS / FFmpeg

The optional FFmpeg-backed video path is behind the `ffmpeg-video` Cargo feature.
When enabled, the renderer can inspect video metadata, decode RGBA frames, and refill its in-memory playback queue on demand.

On NixOS, use the repo dev shell first so `pkg-config`, `clang`, `libclang`, `ffmpeg`, and Wayland development libraries are available:

```sh
nix develop
cargo check --manifest-path walltone-runtime/Cargo.toml --features ffmpeg-video
cargo check --manifest-path walltone-runtime/Cargo.toml --features wayland-layer-shell
cargo check --manifest-path walltone-runtime/Cargo.toml --features wgpu-compositor
cargo check --manifest-path walltone-runtime/Cargo.toml --features 'wayland-layer-shell wgpu-compositor'
```

If `nix develop` fails before Cargo runs, that is currently a local Nix cache permission issue rather than a `walltone-runtime` compile error.

To force the GPU compositor path when the feature is enabled:

```sh
WALLTONE_COMPOSITOR=wgpu npm run start
```

Current limitation: the direct Wayland `wgpu` path is only implemented for native Wayland surfaces. Other presenters still need their own native GPU presentation paths, and the older `wl_shm` fallback still exists for non-`wgpu` or unsupported cases.
Current limitation: the first Windows presenter path is software-presented through desktop-hosted GDI windows. It uses the shared renderer output, but it does not yet have a native `wgpu` presentation path or Windows-specific output identity hardening.
Current limitation: the first macOS presenter path uses AppKit windows and in-memory PNG-backed `NSImage` updates. It still needs macOS-specific output identity hardening, stronger event-loop coverage, and a native GPU presentation path.
Current limitation: transitions are still intentionally bounded to `fade`, `wipe-left`, and `wipe-right`; the next renderer milestone is deeper streaming/decode work and then broader transition families.

## Planned architecture

- `walltone-runtime` runs as a long-lived sidecar process
- Electron talks to it over a scene-based IPC boundary
- the render core stays cross-platform
- platform-specific presentation stays behind the renderer as an implementation detail

The current implementation backlog lives in [TODO.md](./TODO.md).

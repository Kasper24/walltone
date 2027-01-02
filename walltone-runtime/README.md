# walltone-runtime

Walltone's wallpaper program. It shows images, videos, shaders and the scenes of Wallpaper
Engine behind your windows, on Wayland, X11, Windows and macOS, and is one program with two halves:

- a **daemon**, which owns the wallpaper and draws it with the GPU
- a **command line**, which tells the daemon what to do and starts it when needed

Walltone's own windows are clients like any other. Closing them does not touch the wallpaper.

## Trying it

```sh
cargo run --release -p walltone-runtime -- set ~/Pictures/lake.jpg
```

or, with the program installed:

```sh
walltone-runtime set lake.jpg                               # on every screen
walltone-runtime set lake.jpg -o DP-1 -o HDMI-A-1=fit       # on some, each with its own scaling
walltone-runtime set pan.png --scaling span                 # one picture across all screens
walltone-runtime set rain.mp4 --sound --speed 0.8
walltone-runtime set builtin:aurora                         # `shaders` lists the built-in ones
walltone-runtime set '#1e1e2e'

walltone-runtime set lake.jpg -t circle --origin 0,1 -d 1500
walltone-runtime set lake.jpg --blur 12 --dim 0.3 --vignette 0.4

walltone-runtime playlist ~/Pictures/Wallpapers --every 15m --shuffle -t random
walltone-runtime next

walltone-runtime pause
walltone-runtime config --volume 40 --pause-on-battery true
walltone-runtime outputs
walltone-runtime status
walltone-runtime preview rain.mp4 still.png --size 2560x1440
```

`walltone-runtime help set` has the rest.

- **Scaling:** `fill`, `fit`, `stretch`, `center`, `tile`, `span`
- **Transitions:** `cut`, `fade`, `wipe`, `slide`, `circle`, `circle-close`, `diamond`, `wave`,
  `zoom`, `pixelate`, `dissolve`, `burn`, `blinds`, `ripple`, `glitch`, `random`
- **Effects:** blur, brightness, contrast, saturation, sepia, tint, dim, vignette, grain

## Starting it when you log in

The daemon remembers what it was showing and brings it back, so run
`walltone-runtime daemon` when you log in. For niri:

```kdl
spawn-at-startup "walltone-runtime" "daemon"
```

## Scenes from Wallpaper Engine

The folder of a scene is a wallpaper too. Scenes share files that come with Wallpaper Engine, so
say where yours is. The Walltone app does this by itself.

```sh
walltone-runtime config --scene-assets ~/.local/share/Steam/steamapps/common/wallpaper_engine/assets
walltone-runtime set ~/.local/share/Steam/steamapps/workshop/content/431960/3154020975
```

[What they cannot do yet](../ROADMAP.md#wallpaper-engine) is on the roadmap. Scenes are drawn as
often as shaders.

## Your own shaders

A `.wgsl` file with this function is a wallpaper:

```wgsl
// uv goes from 0,0 (top left) to 1,1 (bottom right), size is in pixels, time in seconds.
fn wallpaper(uv: vec2f, size: vec2f, time: f32) -> vec3f {
  return 0.5 + 0.5 * cos(time * 0.2 + uv.xyx * 3.0 + vec3f(0.0, 2.0, 4.0));
}
```

Mistakes are reported with their line number. Shaders are drawn 30 times a second, which
`config --shader-fps` changes.

## Platforms

| | Draws on | Needs |
| --- | --- | --- |
| Wayland | a layer-shell surface | a compositor with `wlr-layer-shell`, such as niri, Hyprland, Sway, KDE or COSMIC |
| X11 | a desktop window | |
| GNOME on Wayland | the same, through Xwayland | |
| Windows | a window behind the desktop icons | |
| macOS | a window below the desktop icons | |

**Wayland (Sway) and X11 are tested. The Windows part has only been run in Wine, with a stand-in
for Explorer's desktop. The macOS part compiles, but has never been run, and GNOME has not been
tried either.**

Drawing uses Vulkan, Direct3D 12 or Metal, with OpenGL as a fallback. Large videos
are decoded by the graphics card if FFmpeg can use it, and small ones by the processor, which
takes less memory. Nothing is drawn while
the picture stands still, while playback is paused, or while a screen is off.

## Building

Needs Rust 1.89, FFmpeg's development files, `pkg-config` and `libclang`, and on Linux also
ALSA's development files. `nix develop` provides all of that.

| Feature | Default | |
| --- | --- | --- |
| `video` | on | Video wallpapers. Needs FFmpeg |
| `audio` | on | Sound for them |

## Talking to it from other programs

The daemon listens on `$XDG_RUNTIME_DIR/walltone.sock` on Linux,
`~/Library/Application Support/walltone/walltone.sock` on macOS and
`\\.\pipe\walltone-<user>` on Windows. Requests and answers are JSON, one per line:

```sh
echo '{"id":"1","method":"set","source":{"kind":"auto","path":"/home/me/lake.jpg"},"transition":{"kind":"wave"}}' \
  | socat - UNIX-CONNECT:$XDG_RUNTIME_DIR/walltone.sock
```

```json
{"id":"1","ok":true}
```

[`walltone-protocol`](../walltone-protocol/src/lib.rs) describes every message, and is a client
library for Rust.

| Variable | |
| --- | --- |
| `WALLTONE_SOCKET` | Where the daemon listens |
| `WALLTONE_RUNTIME_BIN` | The daemon that clients start |
| `WALLTONE_GPU` | Part of the name of the graphics card to use |
| `WALLTONE_HWDEC` | `on` or `off`, to have all videos decoded by the graphics card, or none |
| `WALLTONE_PLATFORM` | `wayland` or `x11`, instead of trying both |

The log is in `~/.local/state/walltone/daemon.log`, next to what the daemon remembers.

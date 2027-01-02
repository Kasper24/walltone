<img src="./assets/icon.svg" alt="" width="96" align="right">

# Walltone

**Walltone** is a modern wallpaper and theme manager for Linux, supporting images, videos, and dynamic Wallpaper Engine content.
It automatically generates beautiful color themes from your wallpapers, and lets you browse, download, and apply wallpapers from popular online sources.

![Walltone Screenshot](./assets/screenshot.png)

Walltone comes as two programs, both written in Rust. They are also meant for Windows and macOS, but have [hardly been tried there](./walltone-runtime/README.md#platforms) yet.

| | |
| --- | --- |
| `walltone-app` | The window, to find wallpapers and set them |
| [`walltone-runtime`](./walltone-runtime) | The wallpaper itself, which keeps running when the window is closed. It has a command line of its own |

---

## 🚀 Features

- **Multi-Format Wallpapers:**
  - Static images (JPG, PNG, WebP, etc.)
  - Video wallpapers (MP4, MKV, WebM), with sound if you want it
  - Shaders, built in or your own
  - Scenes and videos from Wallpaper Engine, drawn by Walltone itself

- **Transitions and effects:**
  - Fade, wipe, slide, circle, wave, burn, ripple, glitch and more between wallpapers
  - Blur, dim, tint, vignette, grain and colour adjustments

- **Online Sources:**
  - Browse and download from [Pexels](https://pexels.com), [Unsplash](https://unsplash.com), [Pixabay](https://pixabay.com), [Wallhaven](https://wallhaven.cc), and [Wallpaper Engine](https://www.wallpaperengine.io)'s part of the Steam Workshop

- **Theme Generation:**
  - Auto-generates Base16 and Material You color schemes (light & dark) from any wallpaper
  - Fine-tune colors with a built-in color picker
  - Export themes for use in other apps

- **Template Engine:**
  - Use templates with placeholders like `${theme.base16.dark.base00}`
  - Change colors on the way (e.g. `${chroma.color(theme.material.dark.primary).darken(0.3)}`), see [what templates can do](#templates)

- **A Look That Follows Your Wallpaper:**
  - The window takes its colors from what is on your screen, or from what you are looking at
  - See the exact effects, colors and transitions on a wallpaper before you set it

- **Wallpaper Engine:**
  - Search the Steam Workshop without an API key or an account
  - Previews move when you point at them, and everything you already have is marked
  - What you subscribe to in Steam shows up in the library by itself
  - Change what the creator of a scene lets you change, such as its colors
  - Transitions, effects and every way of scaling work with scenes too
  - Download wallpapers without any other program: log in once by scanning a code with the Steam app on your phone

- **Multi-Monitor Support:**
  - Configure wallpapers per display
  - Scaling options, and one picture across all of them

- **Dynamic Controls:**
  - Sound, speed, scaling and the frame rate
  - Remembered for each wallpaper

- **Playlists:**
  - Wallpapers that change every few minutes or hours, shuffled or in order, also when the window is closed
  - Mix pictures, videos, shaders and Wallpaper Engine scenes, or add whole folders
  - Drag wallpapers into the order you like. Changes count right away, also while it plays
  - Your favorites are a playlist too

- **Advanced Organization:**
  - Favorites, tag-based filtering, search, and sorting
  - Right-click a wallpaper for everything that can be done with it
  - Drop files from anywhere onto the window. Images are copied to `Pictures/Walltone`, videos to `Videos/Walltone`, and folders stay where they are

- **Keys:**
  - Arrows to move, Enter to open a wallpaper and again to set it, Escape to go back
  - `F` for favorites, `Delete` for the trash, `F5` to look for new files
  - Ctrl or Shift and a click to select several, `Ctrl+A` for all of them

- **A Picture of Every Wallpaper:**
  - Saves what you set as a PNG wherever you want, also for videos, shaders and Wallpaper Engine
  - Use it for login managers, lock screens, GRUB, etc.

---

## 🛠️ Installation

### Downloads

The [releases](https://github.com/Kasper24/walltone/releases) have everything in them, FFmpeg included:

| | |
| --- | --- |
| Debian 13, Ubuntu 24.04 and newer | `.deb`, with `sudo apt install ./walltone-*.deb` |
| Fedora, openSUSE Tumbleweed | `.rpm`, with `sudo dnf install ./walltone-*.rpm` or `sudo zypper install --allow-unsigned-rpm ./walltone-*.rpm` |
| Other Linux distributions | `.tar.gz`, unpack it anywhere and start `walltone-app` |
| Windows 10 and 11 | `-setup.exe`, or the `.zip` to do without installing |
| macOS 15 and newer, with an Apple processor | `.dmg`. On an Intel Mac, build it [from source](#from-source) |

Windows and macOS warn about programs from people who do not pay for a certificate. On Windows, choose
`More info` → `Run anyway`. On macOS, open it once, and then allow it in `System Settings` → `Privacy & Security`.

On Linux it needs X11, or a Wayland compositor with `wlr-layer-shell` (niri, Hyprland, Sway, KDE Plasma and others).
Scenes from Wallpaper Engine need files from your own copy of it, and some of what they can do
[is still missing](ROADMAP.md#wallpaper-engine). Its web pages cannot be shown yet.

---

### Arch Linux (AUR)

Walltone is available as [`walltone-git`](https://aur.archlinux.org/packages/walltone-git) on the AUR.

```sh
# With an AUR helper (yay, paru, etc.)
yay -S walltone-git

# Or manually
git clone https://aur.archlinux.org/walltone-git.git
cd walltone-git
makepkg -si
```

---

### Nix (Flake)

Walltone provides a Nix flake for easy installation.

```sh
# Install for your user
nix profile install github:Kasper24/walltone

# Or run directly
nix run github:Kasper24/walltone
```

#### Using the flake in your own configuration

Add to your `flake.nix` inputs:

```nix
inputs.walltone.url = "github:Kasper24/walltone";
```

Then use in your configuration:

```nix
environment.systemPackages = [
  # `walltone-app`, and `walltone-runtime` for the command line
  inputs.walltone.packages.${pkgs.system}.default
];
```

Do not add `inputs.nixpkgs.follows` with a nixpkgs older than your system. Graphics drivers come
from the system, and programs built with an older glibc cannot load them.

---

### From Source

This needs Rust 1.89 or newer, `clang`, `pkg-config`, and the development files of FFmpeg, ALSA and Wayland.

```sh
# Debian and Ubuntu
sudo apt install clang pkg-config libasound2-dev libavcodec-dev libavformat-dev libavutil-dev \
  libswresample-dev libswscale-dev libwayland-dev

git clone https://github.com/Kasper24/walltone.git
cd walltone
cargo build --release   # walltone-app and walltone-runtime, in target/release
```

---

## 📖 Usage Guide

### 1. Initial Setup

To get the most out of Walltone, a one-time setup is recommended:

- **Add Local Folders**: Go to `Settings` → `Folders` to add directories where your wallpapers are stored.
- **Downloads**: What you download in `Discover` or drop onto the window is saved to `Pictures/Walltone` and `Videos/Walltone`, and is part of your library right away. `Settings` → `Folders` has other places for them.
- **Configure Online Sources**: In `Settings` → `Accounts`, add your API keys for Pexels, Pixabay, and Unsplash to unlock their vast libraries. Wallhaven and Wallpaper Engine need none.
- **Enable Wallpaper Engine** (Optional):
    1. First, buy and install Wallpaper Engine on Steam. In its properties there, turn on Proton under `Compatibility`, or Steam will not install it on Linux.
    2. Walltone finds Steam, Wallpaper Engine and what you have subscribed to by itself, and `Settings` → `Folders` shows what it has found. If Steam is in an unusual place, pick its folder there.
    3. To download more in `Discover`, log in once by scanning a code with the Steam app on your phone.

### 2. Core Workflow: Find, Apply, and Theme

Your daily workflow is a simple three-step process:

1. **Find Your Wallpaper**:
    - **Browse** your local library or online sources using the main tabs.
    - **Search and filter** to quickly find what you're looking for.

2. **Preview and Configure**:
    - **Click** any wallpaper to open it.
    - **Assign** the wallpaper to specific monitors and adjust scaling options.
    - **Tweak** what moves, such as its speed, or the sound of a video.
    - **Switch** to `Options` for what only this scene has.

3. **Apply and Generate a Theme**:
    - **Apply** the wallpaper to your selected displays.
    - **Switch** to `Colors` to see the auto-generated color scheme.
    - **Customize** colors with the built-in color picker and export the theme for your other applications.

### 3. After Logging In

The wallpaper has to be started again when you log in. Either turn on `Settings` →
`Bring the wallpaper back when I log in`, or have your compositor run one of these:

- `walltone-runtime daemon` brings back whatever was showing
- `walltone-app restore` does the same, and also works with scenes that were set up with a version before Walltone drew them itself

### Templates

| | |
| --- | --- |
| Colours | `${theme.base16.dark.base00}`, `${theme.material.light.primary}` |
| Changing them | `.darken(1)`, `.brighten(1)`, `.saturate(1)`, `.desaturate(1)`, `.alpha(0.5)` |
| Writing them | `.hex()`, `.hex("rgba")`, `.hex("argb")`, `.css()`, `.css("hsl")`, `.rgb()`, `.rgba()`, `.hsl()`, `.luminance()`, `.r`, `.g`, `.b`, `.a` |
| Text | `.slice()`, `.replace()`, `.replaceAll()`, `.toUpperCase()`, `.toLowerCase()`, `.trim()`, `.join()` |
| Numbers | `+ - * /`, `.toFixed()`, `Math.round()`, `floor`, `ceil`, `abs`, `min`, `max` |
| The wallpaper | `${wallpaper.id}`, `${wallpaper.name}` |
| Other colours | `${chroma.color("#3a7bd5").darken(1)}` |

`$${` is a plain `${`. Anything else that JavaScript could do is refused with a message that says what and where.

---

## 🏗️ Development

### Project Structure

```text
├── walltone-app/                # The window, made with egui
├── walltone-protocol/           # Messages between the app and the daemon
├── walltone-runtime/            # The wallpaper daemon and its command line
├── walltone-scene/              # Reads and draws the scenes of Wallpaper Engine
├── packaging/                   # Packages for Linux, Windows and macOS
└── README.md                    # This file
```

### Development Commands

`nix develop` has everything needed, including the libraries that are opened at run time.

```bash
# The app, and the daemon next to it, which it starts by itself
cargo build && cargo run -p walltone-app

# Checks
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

### Releasing

Change the version in `Cargo.toml`, commit, and push a tag with the same version:

```bash
git tag v0.2.0 && git push origin v0.2.0
```

GitHub then builds all packages and publishes them. Pull requests only run the tests, so try the packages first: run the `Packages` workflow by hand, on the `Actions` page or with `gh workflow run packages.yml`.

### 🛠️ Built With

- **[egui](https://github.com/emilk/egui)** - User interface
- **[wgpu](https://wgpu.rs)** - Draws the wallpapers
- **[Lucide](https://lucide.dev)** and **[Geist](https://vercel.com/font)** - Icons and fallback font

---

## 🤝 Contributing

Contributions and feedback are welcome!
Open an issue or pull request, or join the discussion.
The [roadmap](ROADMAP.md) has what is missing and ideas for later.

The earlier Electron app is kept in the branch [`legacy-electron`](https://github.com/Kasper24/walltone/tree/legacy-electron).

---

## 📬 Support

- 🐛 **Bug Reports**: [GitHub Issues](https://github.com/Kasper24/walltone/issues)
- 💬 **Discussions**: [GitHub Discussions](https://github.com/Kasper24/walltone/discussions)

---

## 📝 License

This project is licensed under the GPL License - see the [LICENSE](LICENSE) file for details.
What translates the shaders of scenes comes from [Lumenwall](https://github.com/simnJS/lumenwall), under the
[MIT license](walltone-scene/src/shader/LICENSE-MIT).

Walltone is not related to Wallpaper Engine or its makers.

# Walltone

**Walltone** is a modern wallpaper and theme manager for Linux, supporting images, videos, and dynamic Wallpaper Engine content.
It automatically generates beautiful color themes from your wallpapers, and lets you browse, download, and apply wallpapers from popular online sources.

![Walltone Screenshot](./assets//screenshot.png)

Walltone comes as three programs. `walltone-app` and `walltone-runtime` are also meant for Windows and macOS, but have [hardly been tried there](./walltone-runtime/README.md#platforms) yet.

| | |
| --- | --- |
| `walltone` | The original app, made with Electron and React |
| `walltone-app` | A native version of it, made with Rust, which uses less memory |
| [`walltone-runtime`](./walltone-runtime) | The wallpaper itself, which both of them control and which keeps running without them. It has a command line of its own |

Both apps use the same settings, so you can switch between them.

---

## 🚀 Features

- **Multi-Format Wallpapers:**
  - Static images (JPG, PNG, WebP, etc.)
  - Video wallpapers (MP4, MKV, WebM), with sound if you want it
  - Shaders, built in or your own (`walltone-app` and `walltone-runtime`)
  - Animated wallpapers from Wallpaper Engine (Steam Workshop)

- **Transitions and effects** (`walltone-app` and `walltone-runtime`):
  - Fade, wipe, slide, circle, wave, burn, ripple, glitch and more between wallpapers
  - Blur, dim, tint, vignette, grain and colour adjustments
  - Slideshows of folders

- **Online Sources:**
  - Browse and download from [Pexels](https://pexels.com), [Unsplash](https://unsplash.com), [Wallhaven](https://wallhaven.cc), and Wallpaper Engine

- **Theme Generation:**
  - Auto-generates Base16 and Material You color schemes (light & dark) from any wallpaper
  - Fine-tune colors with a built-in color picker
  - Export themes for use in other apps

- **Template Engine:**
  - Use templates with placeholders like `${theme.base16.dark.base00}`
  - Supports full JS evaluation (e.g. `${chroma.color(theme.material.dark.primary).darken(0.3)}`)
  - `walltone-app` has no JS engine, and supports [what templates commonly use](#templates-in-walltone-app)

- **A Look That Follows Your Wallpaper** (`walltone-app`):
  - The window takes its colors from what is on your screen, or from what you are looking at
  - See the exact effects, colors and transitions on a wallpaper before you set it

- **Steam Workshop** (`walltone-app`):
  - Search it without an API key or an account
  - Previews move when you point at them, and everything you already have is marked
  - What you subscribe to in Steam shows up in the library by itself
  - Downloads show how far they are, can be stopped, and only ask for your account once

- **Multi-Monitor Support:**
  - Configure wallpapers per display
  - Visual monitor layout and scaling options

- **Dynamic Controls:**
  - Video: mute, scaling, etc.
  - Wallpaper Engine: volume, FPS, audio, parallax, fullscreen pause, texture clamping

- **Advanced Organization:**
  - Tag-based filtering, search, and sorting
  - Boolean filters for complex queries

- **Screenshot Utility:**
  - Automatically takes a screenshot of video or animated wallpapers
  - Use static images for login managers, GRUB, etc.

---

## 🛠️ Installation

### Prerequisites

**System Requirements:**

- Linux distribution
- Node.js 18+ and npm/yarn - for building `walltone`
- Rust 1.89+, `clang` and the development files of FFmpeg and ALSA - for building `walltone-app` and `walltone-runtime`
- [`linux-wallpaperengine`](https://github.com/catsout/wallpaper-engine-kde-plugin) - for Wallpaper Engine
- [`ffmpeg`](https://github.com/FFmpeg/FFmpeg) - video wallpapers, and thumbnails for video files
- [`steamcmd`](https://developer.valvesoftware.com/wiki/SteamCMD) - for download wallpaper engine wallpapers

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
# Install system-wide (NixOS)
nix profile install github:Kasper24/walltone

# Or run directly
nix run github:Kasper24/walltone

# The native app
nix run github:Kasper24/walltone#walltone-native
```

#### Using the flake in your own configuration

Add to your `flake.nix` inputs:

```nix
inputs.walltone.url = "github:Kasper24/walltone";
```

Then use in your configuration:

```nix
environment.systemPackages = [
  inputs.walltone.packages.${pkgs.system}.default
  # The native app, and `walltone-runtime` for the command line
  inputs.walltone.packages.${pkgs.system}.walltone-native
];
```

Do not add `inputs.nixpkgs.follows` with a nixpkgs older than your system. Graphics drivers come
from the system, and programs built with an older glibc cannot load them.

---

## 🐧 Other Distributions

Walltone can be built from source on any Linux system:

```sh
git clone https://github.com/Kasper24/walltone.git
cd walltone
cargo build --release   # walltone-app and walltone-runtime, in target/release
npm install
npm run make            # walltone, which takes walltone-runtime from target/release
```

---

## 📖 Usage Guide

### 1. Initial Setup

To get the most out of Walltone, a one-time setup is recommended:

- **Add Local Folders**: Go to `Settings` → `Library` to add directories where your wallpapers are stored.
- **Configure Online Sources**: In `Settings`, add your API keys for Pexels, Unsplash, and Wallhaven to unlock their vast libraries.
- **Enable Wallpaper Engine** (Optional):
    1. First, install Wallpaper Engine on Steam.
    2. Get a [Steam Web API Key](https://steamcommunity.com/dev/apikey). `walltone-app` does not need one, so you can skip this and the next step there.
    3. In `Settings` → `Wallpaper Engine`, enter your API key.
    4. Set the paths for your Steam workshop folder (`~/.steam/steam/steamapps/workshop/content/431960`) and Wallpaper Engine assets folder (`~/.steam/steam/steamapps/common/wallpaper_engine/assets`).

### 2. Core Workflow: Find, Apply, and Theme

Your daily workflow is a simple three-step process:

1. **Find Your Wallpaper**:
    - **Browse** your local library or online sources using the main tabs.
    - **Search and filter** to quickly find what you're looking for.

2. **Preview and Configure**:
    - **Click** any wallpaper to open the detailed preview dialog.
    - **Assign** the wallpaper to specific monitors and adjust scaling options.
    - **Tweak** dynamic controls like volume or FPS for video and Wallpaper Engine content.

3. **Apply and Generate a Theme**:
    - **Apply** the wallpaper to your selected displays.
    - **Switch** to the `Base16` or `Material You` tabs in the preview dialog to see the auto-generated color scheme.
    - **Customize** colors with the built-in color picker and export the theme for your other applications.

### 3. After Logging In

The wallpaper has to be started again when you log in. Either turn on `Settings` →
`Bring the wallpaper back when I log in` in `walltone-app`, or have your compositor run one of these:

- `walltone-app restore` brings back whatever was showing, including Wallpaper Engine
- `walltone-runtime daemon` does the same without Wallpaper Engine

### Templates in `walltone-app`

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
├── src/
│   ├── electron/                # Main process & backend logic
│   │   ├── main/                # Electron entry point & main logic
│   │   │   └── trpc/            # tRPC API routes and procedures
│   │   └── preload/             # Scripts that run before the web page is loaded
│   └── renderer/                # React frontend (UI)
│       ├── assets/              # Static assets (icons, fonts)
│       ├── components/          # Reusable UI components
│       ├── hooks/               # Custom React hooks
│       ├── lib/                 # Frontend utility functions
│       ├── styles/              # Global styles and Tailwind CSS config
│       └── tabs/                # Components for each main application tab
├── walltone-app/                # Native app, made with egui
├── walltone-protocol/           # Messages between the apps and the daemon
├── walltone-runtime/            # The wallpaper daemon and its command line
├── packaging/                   # Nix and Arch Linux packages
├── forge.config.ts              # Electron Forge build & packaging config
├── vite.*.config.ts             # Vite configurations for different parts of the app
├── package.json                 # Project dependencies and scripts
└── README.md                    # This file
```

### Development Commands

```bash
# Start development server
npm run start

# Build for production
npm run package

# Formatting checks
npm run format:check

# Linting checks
npm run lint:check

# Typing checks
npm run ts:check
```

### The Rust Side

`nix develop` has everything needed, including the libraries that are opened at run time.

```bash
# The native app, and the daemon next to it, which it starts by itself
cargo build && cargo run -p walltone-app

# Checks
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

`npm run start` uses `walltone-runtime` from `target/release` or `target/debug` if it is there, and the installed one otherwise.

### 🛠️ Built With

- **[Electron](https://electronjs.org)** - Desktop application framework
- **[React](https://reactjs.org)** - User interface library
- **[TailwindCSS](https://tailwindcss.com)** - Utility-first CSS framework
- **[Shadcn/ui](https://ui.shadcn.com)** - Beautiful component library
- **[TypeScript](https://typescriptlang.org)** - Type safety
- **[tRPC](https://trpc.io)** - End-to-end typesafe APIs
- **[egui](https://github.com/emilk/egui)** - User interface of the native app
- **[wgpu](https://wgpu.rs)** - Draws the wallpapers
- **[Lucide](https://lucide.dev)** and **[Geist](https://vercel.com/font)** - Icons and fallback font of the native app

---

## 🤝 Contributing

Contributions and feedback are welcome!
Open an issue or pull request, or join the discussion.

---

## 📬 Support

- 🐛 **Bug Reports**: [GitHub Issues](https://github.com/your-username/walltone/issues)
- 💬 **Discussions**: [GitHub Discussions](https://github.com/your-username/walltone/discussions)

---

## 📝 License

This project is licensed under the GPL License - see the [LICENSE](LICENSE) file for details.

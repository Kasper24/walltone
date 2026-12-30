# Roadmap

What does not work yet, what nobody has tried, and ideas for later. The ideas are not promises.

## Known gaps

### GNOME

GNOME has no layer-shell, so Walltone puts X11 windows behind everything through Xwayland. That needs no extension, and worked with images on GNOME 51 with two screens. Still missing, in this order:

1. **Wallpaper Engine scenes.** `linux-wallpaperengine` stops with "Failed to bind to required interfaces".
    - Start it without `WAYLAND_DISPLAY`, with `XDG_SESSION_TYPE=x11` and `--window`, one process for each screen. Then mark its window as `_NET_WM_WINDOW_TYPE_DESKTOP`, remove the state "above", make it sticky and move it into place. This worked by hand on GNOME 51.
    - Open: the window may flash at the start, two screens at once, and scenes that react to the mouse.
2. **The overview** shows GNOME's own background. Walltone could set a still picture of the wallpaper there (`picture-uri` and `picture-uri-dark`), and put the old one back when it stops. The old one has to be saved to disk first.
3. **Desktop icons**, as on Ubuntu and Zorin, may end up behind the wallpaper. Not tested. The state "below" together with the desktop type is known to cause it.

Others who have solved parts of this:

- [linux-wallpaper-engine-gnome-xorg](https://github.com/berelels/linux-wallpaper-engine-gnome-xorg): scenes, overview and icons, on X11 only
- [Hidamari](https://github.com/jeffshee/hidamari): videos through Xwayland, with a still for the overview
- [Hanabi](https://github.com/jeffshee/gnome-ext-hanabi): videos with a GNOME extension, which also covers the overview

An extension only for scenes is the way out if Xwayland turns out unreliable.

### Wallpaper Engine

- Scenes and web pages need Linux. There is no such engine for Windows and macOS here yet.
- Web pages have no options, because `linux-wallpaperengine` cannot pass them on.
- Some scenes are drawn wrong. See [a second engine](#bigger) below.

### Never tried for real

- A Windows PC (only Wine) and a Mac (only automatic tests, and the `.dmg` has only a build script)
- Finding Steam on Windows and macOS
- Dropping files on X11, Windows and macOS, and the trash on Windows and macOS
- Pexels, Pixabay and Unsplash with real API keys
- Pictures of scenes on X11
- GNOME's lock screen
- The release workflow

## Ideas

### Bigger

- **Quick picker**: a strip of wallpapers opened with a keyboard shortcut, arrow keys and Enter to switch. Fits niri and other tiling compositors well.
- **"All" tab in Discover** that searches every site with a working key at once. Sites take turns, pictures already shown never move, and it searches on Enter only, because Unsplash allows few requests an hour.
- **A second engine**: [we-layerd](https://github.com/Aromatic05/we-layerd) for scenes where it is installed, and `linux-wallpaperengine` for web pages, X11 and everything else. In a test with 44 scenes it broke none, against 4, and drew more details right. It says it also runs on Windows and macOS. It is GPL-2.0, so it has to stay a separate program.
- **Tell which Workshop wallpapers work on Linux** before downloading them.

### Looks

- Own videos play when pointed at, as previews from the Workshop do
- Filter by color
- "More like this" below an opened wallpaper
- Hold a button to try a wallpaper on the real desktop, and let go to get the old one back
- A large preview with slices for the library, and rows by theme in Discover

### Smaller

- The theme follows the wallpaper by itself
- Wallpapers by time of day
- Shaders that react to sound or the mouse, and own `.wgsl` files in the "Animated" tab
- A lock screen that matches
- Lighter playback of 4K videos

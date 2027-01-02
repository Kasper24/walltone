# Roadmap

What does not work yet, what nobody has tried, and ideas for later. The ideas are not promises.

## Known gaps

### GNOME

GNOME has no layer-shell, so Walltone puts X11 windows behind everything through Xwayland. That needs no extension, and worked with images on GNOME 51 with two screens. Still missing, in this order:

1. **The overview** shows GNOME's own background. Walltone could set a still picture of the wallpaper there (`picture-uri` and `picture-uri-dark`), and put the old one back when it stops. The old one has to be saved to disk first.
2. **Desktop icons**, as on Ubuntu and Zorin, may end up behind the wallpaper. Not tested. The state "below" together with the desktop type is known to cause it.

Others who have solved parts of this:

- [linux-wallpaper-engine-gnome-xorg](https://github.com/berelels/linux-wallpaper-engine-gnome-xorg): scenes, overview and icons, on X11 only
- [Hidamari](https://github.com/jeffshee/hidamari): videos through Xwayland, with a still for the overview
- [Hanabi](https://github.com/jeffshee/gnome-ext-hanabi): videos with a GNOME extension, which also covers the overview

### Wallpaper Engine

Walltone draws scenes itself. Compared with Wallpaper Engine, these parts are still missing, roughly in this order:

- Particles such as snow, rain and dust
- Characters that move with bones ("puppets")
- Text, clocks and everything else that is done with scripts
- Sound, and what moves with music
- What follows the mouse
- Cameras that move or shake
- Lights
- Videos inside scenes
- Pictures that people can put into a scene
- The glow of the "Ultra" setting

**Web pages** cannot be shown at all. They need a browser, which should not become a part of everybody's wallpaper.

### Never tried for real

- A Windows PC (only Wine) and a Mac (only automatic tests, and the `.dmg` has only a build script)
- Finding Steam on Windows and macOS
- Dropping files on X11, Windows and macOS, and the trash on Windows and macOS
- Pexels, Pixabay and Unsplash with real API keys
- Scenes on Windows and macOS
- GNOME's lock screen
- The release workflow

## Ideas

### Bigger

- **Quick picker**: a strip of wallpapers opened with a keyboard shortcut, arrow keys and Enter to switch. Fits niri and other tiling compositors well.
- **"All" tab in Discover** that searches every site with a working key at once. Sites take turns, pictures already shown never move, and it searches on Enter only, because Unsplash allows few requests an hour.
- **Live previews**: scenes that play in the window itself, in the viewer and where the mouse points.
- **Tell which Workshop wallpapers Walltone can show**, and what would be missing, before downloading them.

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

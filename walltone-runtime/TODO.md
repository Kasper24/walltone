# What is left

The plan for the first version is in [prototype/TODO.md](./prototype/TODO.md), and is done apart
from what is listed here.

- [ ] Run it on a real Windows, and not only in Wine: placement behind the desktop icons, several
      screens with different scaling, sleep and wake, Explorer restarting
- [ ] Run it on macOS: the same, and Spaces
- [ ] Try GNOME on Wayland, where it draws through Xwayland
- [ ] Hand frames from the video decoder to the GPU without copying them. Hardware decoding
      copies each frame to the processor and back, which is most of what a 4K video costs
- [ ] Draw Wallpaper Engine scenes in the daemon. They are left to `linux-wallpaperengine`

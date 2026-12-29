// Wrapped around shader wallpapers, which only define `wallpaper`.

struct WalltoneFrame {
  size: vec2f,
  time: f32,
  _pad: f32,
}

@group(0) @binding(0) var<uniform> walltone_frame: WalltoneFrame;

@fragment
fn walltone_fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
  let size = walltone_frame.size;
  return vec4f(saturate(wallpaper(position.xy / size, size, walltone_frame.time)), 1.0);
}

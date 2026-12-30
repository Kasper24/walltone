// One direction of a separable Gaussian blur.

struct Blur {
  step: vec2f,   // distance between samples, in texture coordinates
  size: vec2f,   // target size in pixels
  sigma: f32,
  _pad0: f32,
  _pad1: vec2f,
}

@group(0) @binding(0) var<uniform> blur: Blur;
@group(0) @binding(1) var smooth_sampler: sampler;
@group(0) @binding(2) var source: texture_2d<f32>;

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
  let uv = position.xy / blur.size;
  let reach = i32(ceil(blur.sigma * 2.5));
  var total = vec3f(0.0);
  var weights = 0.0;
  for (var i = -reach; i <= reach; i++) {
    let x = f32(i);
    let weight = exp(-0.5 * x * x / (blur.sigma * blur.sigma));
    total += textureSampleLevel(source, smooth_sampler, uv + blur.step * x, 0.0).rgb * weight;
    weights += weight;
  }
  return vec4f(total / weights, 1.0);
}

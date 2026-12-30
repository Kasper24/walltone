// Places a picture on an output and applies the per-pixel effects.

struct Effect {
  kind: u32,
  amount: f32,
  _pad: vec2f,
  color: vec4f,
}

struct Layer {
  rect: vec4f,        // picture position and size, in output pixels
  size: vec2f,        // output size in pixels
  format: u32,        // 0 RGBA, 1 planar YUV, 2 luma + interleaved chroma
  tile: u32,
  background: vec4f,
  yuv_to_rgb: array<vec4f, 3>,
  rotation: u32,      // quarter turns clockwise
  effect_count: u32,
  seed: f32,
  _pad: f32,
  effects: array<Effect, 8>,
}

@group(0) @binding(0) var<uniform> layer: Layer;
@group(0) @binding(1) var smooth_sampler: sampler;
@group(0) @binding(2) var plane0: texture_2d<f32>;
@group(0) @binding(3) var plane1: texture_2d<f32>;
@group(0) @binding(4) var plane2: texture_2d<f32>;

fn picture(at: vec2f) -> vec4f {
  var uv = at;
  switch layer.rotation {
    case 1u: { uv = vec2f(at.y, 1.0 - at.x); }
    case 2u: { uv = 1.0 - at; }
    case 3u: { uv = vec2f(1.0 - at.y, at.x); }
    default: {}
  }
  let first = textureSampleLevel(plane0, smooth_sampler, uv, 0.0);
  if layer.format == 0u {
    return first;
  }
  var chroma = textureSampleLevel(plane1, smooth_sampler, uv, 0.0).rg;
  if layer.format == 1u {
    chroma.g = textureSampleLevel(plane2, smooth_sampler, uv, 0.0).r;
  }
  let yuv = vec4f(first.r, chroma, 1.0);
  let rgb = vec3f(
    dot(layer.yuv_to_rgb[0], yuv),
    dot(layer.yuv_to_rgb[1], yuv),
    dot(layer.yuv_to_rgb[2], yuv),
  );
  return vec4f(saturate(rgb), 1.0);
}

fn luminance(rgb: vec3f) -> f32 {
  return dot(rgb, vec3f(0.2126, 0.7152, 0.0722));
}

fn noise(p: vec2f) -> f32 {
  let q = fract(p * vec2f(0.1031, 0.1030));
  let r = q + dot(q, q.yx + 33.33);
  return fract((r.x + r.y) * r.x);
}

fn apply(effect: Effect, rgb: vec3f, pixel: vec2f) -> vec3f {
  switch effect.kind {
    case 1u: { return rgb * (1.0 - effect.amount); }
    case 2u: { return rgb * effect.amount; }
    case 3u: { return (rgb - 0.5) * effect.amount + 0.5; }
    case 4u: { return mix(vec3f(luminance(rgb)), rgb, effect.amount); }
    case 5u: {
      let sepia = vec3f(
        dot(rgb, vec3f(0.393, 0.769, 0.189)),
        dot(rgb, vec3f(0.349, 0.686, 0.168)),
        dot(rgb, vec3f(0.272, 0.534, 0.131)),
      );
      return mix(rgb, sepia, effect.amount);
    }
    case 6u: {
      let centred = pixel / layer.size * 2.0 - 1.0;
      return rgb * (1.0 - effect.amount * smoothstep(0.35, 1.45, length(centred)));
    }
    case 7u: { return mix(rgb, effect.color.rgb, effect.amount); }
    case 8u: { return rgb + (noise(pixel + layer.seed * 61.7) - 0.5) * effect.amount; }
    default: { return rgb; }
  }
}

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
  var uv = (position.xy - layer.rect.xy) / layer.rect.zw;
  if layer.tile == 1u {
    uv = fract(uv);
  }
  var rgb = layer.background.rgb;
  if all(uv >= vec2f(0.0)) && all(uv <= vec2f(1.0)) {
    let sampled = picture(uv);
    rgb = mix(rgb, sampled.rgb, sampled.a);
  }
  for (var i = 0u; i < layer.effect_count; i++) {
    rgb = saturate(apply(layer.effects[i], rgb, position.xy));
  }
  return vec4f(rgb, 1.0);
}

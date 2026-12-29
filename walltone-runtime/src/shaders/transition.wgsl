// Mixes two finished pictures. At progress 0 every kind shows exactly `before`,
// and at progress 1 exactly `after`.

struct Transition {
  size: vec2f,
  origin: vec2f,
  direction: vec2f,
  progress: f32,
  seed: f32,
  kind: u32,
  _pad0: u32,
  _pad1: vec2u,
}

@group(0) @binding(0) var<uniform> t: Transition;
@group(0) @binding(1) var smooth_sampler: sampler;
@group(0) @binding(2) var before_tex: texture_2d<f32>;
@group(0) @binding(3) var after_tex: texture_2d<f32>;

fn before(uv: vec2f) -> vec3f {
  return textureSampleLevel(before_tex, smooth_sampler, uv, 0.0).rgb;
}

fn after(uv: vec2f) -> vec3f {
  return textureSampleLevel(after_tex, smooth_sampler, uv, 0.0).rgb;
}

fn hash(p: vec2f) -> f32 {
  var q = fract(vec3f(p.xyx) * 0.1031);
  q += dot(q, q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}

fn value_noise(p: vec2f) -> f32 {
  let cell = floor(p);
  let f = fract(p);
  let s = f * f * (3.0 - 2.0 * f);
  return mix(
    mix(hash(cell), hash(cell + vec2f(1.0, 0.0)), s.x),
    mix(hash(cell + vec2f(0.0, 1.0)), hash(cell + vec2f(1.0, 1.0)), s.x),
    s.y,
  );
}

fn clouds(p: vec2f) -> f32 {
  let sum = value_noise(p) * 0.5 + value_noise(p * 2.1 + 17.0) * 0.27
    + value_noise(p * 4.3 + 41.0) * 0.15 + value_noise(p * 8.9 + 73.0) * 0.08;
  return saturate((sum - 0.2) / 0.6);
}

// How far a front that sweeps from 0 to 1 has passed `at`, with a soft edge.
fn front(at: f32, softness: f32) -> f32 {
  return saturate((t.progress * (1.0 + softness) - at) / softness);
}

// 0 where a sweep in the chosen direction starts, 1 where it ends.
fn along(uv: vec2f) -> f32 {
  let extent = abs(t.direction.x) + abs(t.direction.y);
  return dot(uv - 0.5, t.direction) / extent + 0.5;
}

fn from_origin(uv: vec2f) -> vec2f {
  return (uv - t.origin) * vec2f(t.size.x / t.size.y, 1.0);
}

fn farthest_corner() -> vec2f {
  return max(t.origin, 1.0 - t.origin) * vec2f(t.size.x / t.size.y, 1.0);
}

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
  return vec4f(blend(position.xy / t.size, position.xy), 1.0);
}

fn blend(uv: vec2f, pixel: vec2f) -> vec3f {
  let p = t.progress;
  // Peaks halfway through, for effects that build up and settle again.
  let peak = 1.0 - abs(2.0 * p - 1.0);

  switch t.kind {
    case 2u: { // wipe
      return mix(before(uv), after(uv), front(along(uv), 0.08));
    }
    case 3u: { // slide: the new picture pushes the old one out
      let axis = select(
        vec2f(0.0, sign(t.direction.y)),
        vec2f(sign(t.direction.x), 0.0),
        abs(t.direction.x) >= abs(t.direction.y),
      );
      let incoming = uv + axis * (1.0 - p);
      if all(incoming >= vec2f(0.0)) && all(incoming <= vec2f(1.0)) {
        return after(incoming);
      }
      return before(uv - axis * p);
    }
    case 4u: { // circle
      let radius = length(from_origin(uv)) / length(farthest_corner());
      return mix(before(uv), after(uv), front(radius, 0.02));
    }
    case 5u: { // circle-close
      let radius = length(from_origin(uv)) / length(farthest_corner());
      return mix(before(uv), after(uv), front(1.0 - radius, 0.02));
    }
    case 6u: { // diamond
      let corner = farthest_corner();
      let offset = abs(from_origin(uv));
      return mix(before(uv), after(uv), front((offset.x + offset.y) / (corner.x + corner.y), 0.02));
    }
    case 7u: { // wave
      let across = dot(uv - 0.5, vec2f(-t.direction.y, t.direction.x));
      let ripple = sin(across * 18.0 + p * 7.0) * 0.04 + sin(across * 7.0 - p * 4.0) * 0.05;
      return mix(before(uv), after(uv), front((along(uv) + ripple + 0.09) / 1.18, 0.02));
    }
    case 8u: { // zoom: fly into the old picture and out into the new one
      let old_uv = (uv - t.origin) / (1.0 + 0.8 * p) + t.origin;
      let new_uv = (uv - t.origin) / (1.0 + 0.3 * (1.0 - p)) + t.origin;
      return mix(before(old_uv), after(new_uv), smoothstep(0.0, 1.0, p));
    }
    case 9u: { // pixelate
      let block = max(peak * peak * t.size.y / 14.0, 1.0);
      let snapped = select((floor(pixel / block) + 0.5) * block / t.size, uv, block <= 1.0);
      return mix(before(snapped), after(snapped), smoothstep(0.4, 0.6, p));
    }
    case 10u: { // dissolve
      return mix(before(uv), after(uv), front(hash(floor(pixel / 3.0) + t.seed * 97.0), 0.1));
    }
    case 11u: { // burn
      let at = clouds(uv * vec2f(t.size.x / t.size.y, 1.0) * 4.0 + t.seed * 50.0);
      let ember = 0.14;
      let edge = (p * (1.0 + ember) - at) / ember;
      if edge >= 1.0 {
        return after(uv);
      }
      if edge <= 0.0 {
        return before(uv);
      }
      let char_black = before(uv) * (1.0 - edge) * (1.0 - edge);
      let glow = vec3f(1.6, 0.55, 0.12) * pow(edge, 3.0) * smoothstep(1.0, 0.85, edge) * 1.6;
      return saturate(mix(char_black, after(uv), smoothstep(0.85, 1.0, edge)) + glow);
    }
    case 12u: { // blinds
      let slat = fract(along(uv) * 11.999);
      return mix(before(uv), after(uv), front(slat, 0.05));
    }
    case 13u: { // ripple
      let offset = from_origin(uv);
      let distance = max(length(offset), 0.0001);
      let push = offset / distance * sin(distance * 34.0 - p * 22.0) * 0.022 * peak;
      return mix(before(uv + push), after(uv + push), front(distance / length(farthest_corner()), 0.5));
    }
    case 14u: { // glitch
      let tick = floor(p * 16.0) + t.seed * 31.0;
      let row = floor(uv.y * 26.0);
      let shift = (hash(vec2f(row, tick)) - 0.5) * 0.16 * peak * step(0.45, hash(vec2f(tick, row + 9.0)));
      let split = 0.012 * peak;
      let swap = p >= 1.0 || (p > 0.0 && hash(vec2f(row + 3.0, tick + 5.0)) < p);
      let at = vec2f(fract(uv.x + shift), uv.y);
      let at_red = vec2f(fract(at.x + split), uv.y);
      let at_blue = vec2f(fract(at.x - split + 1.0), uv.y);
      if peak <= 0.0 {
        return select(before(uv), after(uv), p >= 1.0);
      }
      if swap {
        return vec3f(after(at_red).r, after(at).g, after(at_blue).b);
      }
      return vec3f(before(at_red).r, before(at).g, before(at_blue).b);
    }
    default: { // fade
      return mix(before(uv), after(uv), p);
    }
  }
}

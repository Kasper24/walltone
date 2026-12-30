fn aurora_hash(p: vec2f) -> f32 {
  var q = fract(vec3f(p.xyx) * 0.1031);
  q += dot(q, q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}

fn aurora_noise(p: vec2f) -> f32 {
  let cell = floor(p);
  let f = fract(p);
  let s = f * f * (3.0 - 2.0 * f);
  return mix(
    mix(aurora_hash(cell), aurora_hash(cell + vec2f(1.0, 0.0)), s.x),
    mix(aurora_hash(cell + vec2f(0.0, 1.0)), aurora_hash(cell + vec2f(1.0, 1.0)), s.x),
    s.y,
  );
}

fn wallpaper(uv: vec2f, size: vec2f, time: f32) -> vec3f {
  let aspect = size.x / size.y;
  let up = 1.0 - uv.y;
  var color = mix(vec3f(0.02, 0.05, 0.10), vec3f(0.01, 0.01, 0.05), up);

  let star_cell = floor(uv * size / 3.0);
  let star = step(0.9985, aurora_hash(star_cell));
  let twinkle = 0.6 + 0.4 * sin(time * 1.5 + aurora_hash(star_cell + 7.0) * 40.0);
  color += vec3f(0.7, 0.8, 1.0) * star * twinkle * smoothstep(0.2, 0.9, up);

  for (var i = 0; i < 4; i++) {
    let n = f32(i);
    let x = uv.x * aspect * (1.1 + n * 0.25) + n * 5.3;
    let drift = time * (0.035 + n * 0.012);
    let base = 0.34 + n * 0.09 + (aurora_noise(vec2f(x + drift, n * 3.0)) - 0.5) * 0.42;
    let rays = 0.55 + 0.45 * aurora_noise(vec2f(x * 14.0 + drift * 9.0, time * 0.12 + n));
    let above = up - base;
    let curtain = smoothstep(0.0, 0.035, above) * exp(-max(above, 0.0) * (5.5 - n * 0.6));
    let tone = mix(vec3f(0.10, 0.95, 0.55), vec3f(0.45, 0.25, 0.95), saturate(above * 2.6 + n * 0.12));
    color += tone * curtain * rays * (0.42 - n * 0.06);
  }
  return color;
}

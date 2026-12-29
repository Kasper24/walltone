fn star_hash(p: vec2f) -> vec2f {
  let q = fract(vec3f(p.xyx) * vec3f(0.1031, 0.1030, 0.0973));
  let r = q + dot(q, q.yzx + 33.33);
  return fract((r.xx + r.yz) * r.zy);
}

fn wallpaper(uv: vec2f, size: vec2f, time: f32) -> vec3f {
  let p = (uv - 0.5) * vec2f(size.x / size.y, 1.0);
  var color = mix(vec3f(0.010, 0.012, 0.035), vec3f(0.045, 0.025, 0.085), saturate(0.7 - length(p)));
  for (var i = 0; i < 6; i++) {
    let depth = fract(f32(i) / 6.0 + time * 0.018);
    let grid = p * mix(26.0, 2.0, depth) + f32(i) * 17.3;
    let cell = floor(grid);
    let random = star_hash(cell);
    let offset = fract(grid) - 0.5 - (random - 0.5) * 0.7;
    let glow = 0.0011 / (dot(offset, offset) + 0.0004);
    let visible = step(0.55, random.x) * smoothstep(0.0, 0.25, depth) * smoothstep(1.0, 0.8, depth);
    color += mix(vec3f(0.65, 0.78, 1.0), vec3f(1.0, 0.86, 0.7), random.y) * min(glow, 1.2) * visible;
  }
  return color;
}

fn wallpaper(uv: vec2f, size: vec2f, time: f32) -> vec3f {
  var p = (uv - 0.5) * vec2f(size.x / size.y, 1.0) * 1.7;
  let t = time * 0.12;
  for (var i = 1; i < 5; i++) {
    let n = f32(i);
    p += vec2f(
      sin(p.y * n * 1.3 + t * 1.7 + n) * 0.42 / n,
      cos(p.x * n * 1.1 - t * 1.3 + n * 2.0) * 0.42 / n,
    );
  }
  let fold = 0.5 + 0.5 * sin(p.x * 2.2 + p.y * 1.4);
  let sheen = pow(0.5 + 0.5 * sin(p.x * 3.1 - p.y * 2.3 + t), 6.0);
  let deep = mix(vec3f(0.05, 0.04, 0.16), vec3f(0.24, 0.10, 0.42), fold);
  let warm = mix(deep, vec3f(0.93, 0.42, 0.45), smoothstep(0.45, 1.0, fold) * 0.62);
  return warm + vec3f(1.0, 0.82, 0.75) * sheen * 0.16;
}

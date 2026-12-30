//! Material Design colour extraction and schemes.

use super::color::Color;
use super::variance;
use material_colors::color::{Argb, Lab};
use material_colors::palette::{CorePalette, TonalPalette};
use material_colors::score::Score;
use std::collections::HashMap;

const MAX_ITERATIONS: usize = 10;
const MIN_MOVEMENT: f64 = 3.0;

fn argb(color: [u8; 3]) -> Argb {
    Argb::new(255, color[0], color[1], color[2])
}

/// Colours in the picture and how often they occur, in a stable order.
///
/// The original assigns pixels to random clusters at first, so its results
/// vary slightly from one run to the next. This uses the same sequence always.
pub fn quantize(pixels: &[[u8; 3]], colors: usize) -> Vec<([u8; 3], u32)> {
    let mut seen: HashMap<[u8; 3], usize> = HashMap::new();
    let mut points: Vec<([f64; 3], u32)> = Vec::new();
    for pixel in pixels {
        let next = points.len();
        let index = *seen.entry(*pixel).or_insert(next);
        if index == next {
            points.push((lab(argb(*pixel)), 0));
        }
        points[index].1 += 1;
    }

    let mut clusters: Vec<[f64; 3]> =
        variance::quantize(pixels, colors).into_iter().map(|c| lab(argb(c))).collect();
    let count = colors.min(points.len()).min(clusters.len());
    if count == 0 {
        return Vec::new();
    }
    clusters.truncate(count);
    let mut random = 0x9E37_79B9_7F4A_7C15u64;
    let mut membership: Vec<usize> = points
        .iter()
        .map(|_| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            // Between 0 and 1, like the original.
            ((random >> 33) as f64 / f64::from(1u32 << 31) * count as f64) as usize
        })
        .collect();
    let mut populations = vec![0u32; count];

    for iteration in 0..MAX_ITERATIONS {
        let between: Vec<Vec<f64>> =
            clusters.iter().map(|a| clusters.iter().map(|b| distance(a, b)).collect()).collect();
        let mut moved = 0;
        for ((point, _), member) in points.iter().zip(&mut membership) {
            let current = distance(point, &clusters[*member]);
            let (mut best, mut nearest) = (None, current);
            for (i, cluster) in clusters.iter().enumerate() {
                // Too far from the current one to be any nearer.
                if between[*member][i] >= 4.0 * current {
                    continue;
                }
                let candidate = distance(point, cluster);
                if candidate < nearest {
                    (best, nearest) = (Some(i), candidate);
                }
            }
            if let Some(best) = best {
                if (nearest.sqrt() - current.sqrt()).abs() > MIN_MOVEMENT {
                    moved += 1;
                    *member = best;
                }
            }
        }
        if moved == 0 && iteration != 0 {
            break;
        }
        let mut sums = vec![[0.0; 3]; count];
        populations.fill(0);
        for ((point, weight), member) in points.iter().zip(&membership) {
            populations[*member] += weight;
            for (sum, value) in sums[*member].iter_mut().zip(point) {
                *sum += value * f64::from(*weight);
            }
        }
        for (cluster, (sum, population)) in clusters.iter_mut().zip(sums.iter().zip(&populations)) {
            *cluster =
                if *population == 0 { [0.0; 3] } else { sum.map(|v| v / f64::from(*population)) };
        }
    }

    let mut result: Vec<([u8; 3], u32)> = Vec::new();
    for (cluster, population) in clusters.iter().zip(populations) {
        let color = Argb::from(Lab::new(cluster[0], cluster[1], cluster[2]));
        let color = [color.red, color.green, color.blue];
        if population > 0 && !result.iter().any(|(existing, _)| *existing == color) {
            result.push((color, population));
        }
    }
    result
}

fn lab(color: Argb) -> [f64; 3] {
    let lab = Lab::from(color);
    [lab.l, lab.a, lab.b]
}

fn distance(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum()
}

/// The colour best suited as the basis of a theme.
pub fn primary(palette: &[([u8; 3], u32)]) -> [u8; 3] {
    let populations = palette.iter().map(|(color, count)| (argb(*color), *count)).collect();
    let best = Score::score(&populations, None, None, None)[0];
    [best.red, best.green, best.blue]
}

/// The dark and light schemes for a primary colour.
pub fn schemes(primary: Color) -> [Vec<(&'static str, Color)>; 2] {
    let core = CorePalette::of(argb(primary.to_bytes()));
    // Name, palette, and the tone in the dark and the light scheme.
    let roles: [(&'static str, &TonalPalette, i32, i32); 29] = [
        ("primary", &core.primary, 80, 40),
        ("onPrimary", &core.primary, 20, 100),
        ("primaryContainer", &core.primary, 30, 90),
        ("onPrimaryContainer", &core.primary, 90, 10),
        ("secondary", &core.secondary, 80, 40),
        ("onSecondary", &core.secondary, 20, 100),
        ("secondaryContainer", &core.secondary, 30, 90),
        ("onSecondaryContainer", &core.secondary, 90, 10),
        ("tertiary", &core.tertiary, 80, 40),
        ("onTertiary", &core.tertiary, 20, 100),
        ("tertiaryContainer", &core.tertiary, 30, 90),
        ("onTertiaryContainer", &core.tertiary, 90, 10),
        ("error", &core.error, 80, 40),
        ("onError", &core.error, 20, 100),
        ("errorContainer", &core.error, 30, 90),
        ("onErrorContainer", &core.error, 80, 10),
        ("background", &core.neutral, 10, 99),
        ("onBackground", &core.neutral, 90, 10),
        ("surface", &core.neutral, 10, 99),
        ("onSurface", &core.neutral, 90, 10),
        ("surfaceVariant", &core.neutral_variant, 30, 90),
        ("onSurfaceVariant", &core.neutral_variant, 80, 30),
        ("outline", &core.neutral_variant, 60, 50),
        ("outlineVariant", &core.neutral_variant, 30, 80),
        ("shadow", &core.neutral, 0, 0),
        ("scrim", &core.neutral, 0, 0),
        ("inverseSurface", &core.neutral, 90, 20),
        ("inverseOnSurface", &core.neutral, 20, 95),
        ("inversePrimary", &core.primary, 40, 80),
    ];
    let color = |palette: &TonalPalette, tone| {
        let argb = palette.tone(tone);
        Color::new(argb.red, argb.green, argb.blue)
    };
    [
        roles.iter().map(|(name, palette, dark, _)| (*name, color(palette, *dark))).collect(),
        roles.iter().map(|(name, palette, _, light)| (*name, color(palette, *light))).collect(),
    ]
}

//! Colour arithmetic. Gives the same results as the chroma.ts library, which
//! templates and saved settings were tuned against.

use std::f64::consts::PI;

/// Channels from 0 to 255. They are neither rounded nor clamped until printed,
/// so that adjustments can be chained without losing anything.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

const LAB_STEP: f64 = 18.0;
const LAB_X: f64 = 0.95047;
const LAB_Z: f64 = 1.08883;
const LAB_DELTA: f64 = 0.206_896_552;
const LAB_SLOPE: f64 = 0.128_418_55;
const LAB_DELTA_CUBED: f64 = 0.008_856_452;

/// Rounds halves up, like JavaScript.
pub fn round(value: f64) -> f64 {
    (value + 0.5).floor()
}

impl Color {
    pub fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r: r.into(), g: g.into(), b: b.into(), a: 1.0 }
    }

    /// `#rgb` or `#rrggbb`.
    pub fn parse(hex: &str) -> Option<Self> {
        let [r, g, b] = walltone_protocol::parse_color(hex)?.map(|c| (c * 255.0).round() as u8);
        Some(Self::new(r, g, b))
    }

    pub fn to_bytes(self) -> [u8; 3] {
        [self.r, self.g, self.b].map(|c| round(c).clamp(0.0, 255.0) as u8)
    }

    pub fn hex(self) -> String {
        let [r, g, b] = self.to_bytes();
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    /// Relative luminance, from 0 to 1.
    pub fn luminance(self) -> f64 {
        self.xyz()[1]
    }

    // ---- hue, saturation and lightness ----------------------------------

    pub fn hsl(self) -> [f64; 3] {
        let [r, g, b] = [self.r, self.g, self.b].map(|c| c / 255.0);
        let low = r.min(g).min(b);
        let high = r.max(g).max(b);
        let range = high - low;
        let hue = if high == low {
            0.0
        } else if r == high {
            let turn = (g - b) / range;
            if turn < 0.0 {
                turn + 6.0
            } else {
                turn
            }
        } else if g == high {
            2.0 + (b - r) / range
        } else {
            4.0 + (r - g) / range
        };
        let lightness = (high + low) / 2.0;
        let saturation = if high == low {
            0.0
        } else if lightness < 0.5 {
            range / (high + low)
        } else {
            range / (2.0 - high - low)
        };
        [hue * 60.0, saturation, lightness]
    }

    pub fn from_hsl([hue, saturation, lightness]: [f64; 3]) -> Self {
        let hue = hue.rem_euclid(360.0);
        let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
        let second = chroma * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
        let floor = lightness - chroma / 2.0;
        let (c, x, m) = ((chroma + floor) * 255.0, (second + floor) * 255.0, floor * 255.0);
        let (r, g, b) = match hue {
            h if h < 60.0 => (c, x, m),
            h if h < 120.0 => (x, c, m),
            h if h < 180.0 => (m, c, x),
            h if h < 240.0 => (m, x, c),
            h if h < 300.0 => (x, m, c),
            _ => (c, m, x),
        };
        Self { r, g, b, a: 1.0 }
    }

    // ---- perceptual adjustments -----------------------------------------

    fn xyz(self) -> [f64; 3] {
        let [r, g, b] = [self.r, self.g, self.b].map(|c| {
            let c = c / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        [
            0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b,
            0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b,
            0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b,
        ]
    }

    fn lab(self) -> [f64; 3] {
        let [x, y, z] = self.xyz();
        let f = |t: f64| {
            if t > LAB_DELTA_CUBED {
                t.cbrt()
            } else {
                t / LAB_SLOPE + 4.0 / 29.0
            }
        };
        let (x, y, z) = (f(x / LAB_X), f(y), f(z / LAB_Z));
        [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
    }

    fn from_lab([l, a, b]: [f64; 3], alpha: f64) -> Self {
        let f = |t: f64| if t > LAB_DELTA { t.powi(3) } else { LAB_SLOPE * (t - 4.0 / 29.0) };
        let middle = (l + 16.0) / 116.0;
        let (x, y, z) = (LAB_X * f(middle + a / 500.0), f(middle), LAB_Z * f(middle - b / 200.0));
        let encode = |c: f64| {
            255.0 * if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
        };
        Self {
            r: encode(3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z),
            g: encode(-0.969_266 * x + 1.876_010_8 * y + 0.041_556 * z),
            b: encode(0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z),
            a: alpha,
        }
    }

    pub fn darker(self, amount: f64) -> Self {
        let [l, a, b] = self.lab();
        Self::from_lab([l - LAB_STEP * amount, a, b], self.a)
    }

    pub fn brighter(self, amount: f64) -> Self {
        self.darker(-amount)
    }

    pub fn saturate(self, amount: f64) -> Self {
        let [l, a, b] = self.lab();
        let chroma = (a.hypot(b) + amount * LAB_STEP).max(0.0);
        let hue = b.atan2(a) * 180.0 / PI;
        let hue = (hue + 360.0) % 360.0 * PI / 180.0;
        Self::from_lab([l, hue.cos() * chroma, hue.sin() * chroma], self.a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsl_round_trips() {
        for hex in ["#000000", "#ffffff", "#ff0000", "#3a7bd5", "#0a0b0c", "#fe01fd"] {
            let color = Color::parse(hex).unwrap();
            assert_eq!(Color::from_hsl(color.hsl()).hex(), hex);
        }
    }

    /// Values printed by chroma.ts.
    #[test]
    fn adjustments_match_the_original_library() {
        let color = Color::parse("#3a7bd5").unwrap();
        assert_eq!(color.darker(1.0).hex(), "#0050a3");
        assert_eq!(color.brighter(1.0).hex(), "#75aaff");
        assert_eq!(color.saturate(1.0).hex(), "#007cf4");
        assert!((color.luminance() - 0.198_67).abs() < 1e-3);
    }
}

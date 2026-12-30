//! Generating colour themes from pictures.

pub mod color;
mod material;
mod median_cut;
pub mod template;
mod variance;

use crate::settings::{Base16, Quantizer, ThemeGeneration};
use color::Color;

pub const BASE16_NAMES: [&str; 16] = [
    "base00", "base01", "base02", "base03", "base04", "base05", "base06", "base07", "base08",
    "base09", "base0A", "base0B", "base0C", "base0D", "base0E", "base0F",
];

/// Saturation and lightness of the eight background shades.
const DARK_LEVELS: [(f64, f64); 8] = [
    (0.2, 0.05),
    (0.2, 0.07),
    (0.2, 0.15),
    (0.2, 0.3),
    (0.2, 0.6),
    (0.2, 0.7),
    (0.2, 0.8),
    (0.1, 0.9),
];
const LIGHT_LEVELS: [(f64, f64); 8] = [
    (1.0, 0.9),
    (1.0, 0.85),
    (0.4, 0.7),
    (0.2, 0.5),
    (0.2, 0.4),
    (0.2, 0.3),
    (0.2, 0.2),
    (0.1, 0.1),
];

/// Named colours, in the order they are shown.
pub type Scheme = Vec<(&'static str, Color)>;

#[derive(Debug, Clone, PartialEq)]
pub struct Variants {
    pub dark: Scheme,
    pub light: Scheme,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub base16: Variants,
    pub material: Variants,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Base16,
    Material,
}

impl Theme {
    pub fn scheme(&self, family: Family, dark: bool) -> &Scheme {
        let variants = match family {
            Family::Base16 => &self.base16,
            Family::Material => &self.material,
        };
        if dark {
            &variants.dark
        } else {
            &variants.light
        }
    }

    pub fn scheme_mut(&mut self, family: Family, dark: bool) -> &mut Scheme {
        let variants = match family {
            Family::Base16 => &mut self.base16,
            Family::Material => &mut self.material,
        };
        if dark {
            &mut variants.dark
        } else {
            &mut variants.light
        }
    }
}

/// Works out a theme from RGBA pixels.
pub fn generate(rgba: &[u8], settings: &ThemeGeneration) -> Result<Theme, String> {
    let (pixels, _) = rgba.as_chunks::<4>();
    let mut useful: Vec<[u8; 3]> = pixels
        .iter()
        // Transparent and almost white areas say little about the picture.
        .filter(|[r, g, b, a]| *a >= 125 && !(*r > 250 && *g > 250 && *b > 250))
        .map(|[r, g, b, _]| [*r, *g, *b])
        .collect();
    if useful.is_empty() {
        useful = pixels.iter().map(|[r, g, b, _]| [*r, *g, *b]).collect();
    }
    if useful.is_empty() {
        return Err("The picture is empty.".into());
    }

    let color = |[r, g, b]: [u8; 3]| Color::new(r, g, b);
    let (primary, palette): (Color, Vec<Color>) = match settings.quantize_library {
        Quantizer::Material => {
            let palette = material::quantize(&useful, 128);
            (
                color(material::primary(&palette)),
                palette.into_iter().map(|(c, _)| color(c)).collect(),
            )
        }
        Quantizer::Quantize => {
            let first = median_cut::quantize(&useful, 4);
            let palette = median_cut::quantize(&useful, 128);
            (color(first[0]), palette.into_iter().map(color).collect())
        }
    };
    let [dark, light] = material::schemes(primary);
    Ok(Theme {
        base16: base16(primary, &palette, &settings.base16),
        material: Variants { dark, light },
    })
}

fn base16(primary: Color, palette: &[Color], settings: &Base16) -> Variants {
    let hue = primary.hsl()[0];
    let background = |(saturation, lightness): (f64, f64)| {
        Color::from_hsl([hue, saturation, lightness])
            .saturate(settings.background_saturation)
            .darker(settings.background_darken)
            .brighter(settings.background_lighten)
    };
    let suitable = |color: &&Color| {
        let saturation = color.hsl()[1];
        let luminance = color.luminance();
        (settings.accent_min_saturation..=settings.accent_max_saturation).contains(&saturation)
            && (settings.accent_min_luminance..=settings.accent_max_luminance).contains(&luminance)
    };
    let mut chosen: Vec<Color> = palette.iter().filter(suitable).copied().collect();
    if chosen.len() < 8 {
        chosen = palette.to_vec();
    }
    // Pictures with very few colours have to use some of them twice.
    let accents: Vec<Color> = chosen
        .iter()
        .cycle()
        .take(8)
        .map(|color| {
            color
                .saturate(settings.accent_saturation)
                .darker(settings.accent_darken)
                .brighter(settings.accent_lighten)
        })
        .collect();
    let scheme = |levels: [(f64, f64); 8]| {
        let colors = levels.into_iter().map(background).chain(accents.iter().copied());
        // Printed and stored with whole channels, so round them here already.
        let rounded = colors.map(|c| {
            let [r, g, b] = c.to_bytes();
            Color::new(r, g, b)
        });
        BASE16_NAMES.into_iter().zip(rounded).collect()
    };
    Variants { dark: scheme(DARK_LEVELS), light: scheme(LIGHT_LEVELS) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_pictures_still_get_a_full_theme() {
        for library in [Quantizer::Material, Quantizer::Quantize] {
            let settings = ThemeGeneration { quantize_library: library, ..Default::default() };
            for pixel in [[255u8, 255, 255, 255], [0, 0, 0, 255], [90, 40, 10, 255], [9, 9, 9, 0]] {
                let theme = generate(&pixel.repeat(1000), &settings).unwrap();
                assert_eq!(theme.base16.dark.len(), 16);
                assert_eq!(theme.material.light.len(), 29);
            }
            assert!(generate(&[], &settings).is_err());
        }
    }

    /// The expected colours were printed by the generator of the Electron app.
    #[test]
    fn matches_the_original_generator() {
        let (width, height) = (160i32, 90i32);
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let spot = (x - 120).pow(2) + (y - 30).pow(2) < 300;
                let [r, g, b] = if spot {
                    [240, 160 - y, 40]
                } else {
                    [x * 90 / width + 20, y * 120 / height + 30, 200 - x * 60 / width - y]
                };
                pixels.extend([r as u8, g as u8, b as u8, if x < 4 { 100 } else { 255 }]);
            }
        }
        let settings =
            ThemeGeneration { quantize_library: Quantizer::Quantize, ..Default::default() };
        let theme = generate(&pixels, &settings).unwrap();
        let print = |scheme: &Scheme| {
            scheme.iter().map(|(_, c)| c.hex()[1..].to_string()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(
            print(&theme.base16.dark),
            "0a0c0f 0e1115 1f252e 3d495c 8595ad a3afc2 c2cad6 e3e5e8 \
             f8811f 687544 007c80 698737 716351 546d59 258265 005e9b"
        );
        assert_eq!(
            print(&theme.base16.light),
            "cce0ff b2d1ff 94acd1 667a99 52627a 3d495c 29313d 17191c \
             f8811f 687544 007c80 698737 716351 546d59 258265 005e9b"
        );
        assert_eq!(
            print(&theme.material.dark),
            "a8c8ff 003061 004689 d5e3ff bdc7dc 273141 3d4758 d9e3f8 dbbce1 3e2845 563e5d f8d8fe \
             ffb4ab 690005 93000a ffb4ab 1a1c1e e3e2e6 1a1c1e e3e2e6 43474e c4c6cf 8e9199 43474e \
             000000 000000 e3e2e6 2f3033 245fa6"
        );
        assert_eq!(
            print(&theme.material.light),
            "245fa6 ffffff d5e3ff 001b3c 555f71 ffffff d9e3f8 121c2b 6f5675 ffffff f8d8fe 28132f \
             ba1a1a ffffff ffdad6 410002 fdfbff 1a1c1e fdfbff 1a1c1e e0e2ec 43474e 74777f c4c6cf \
             000000 000000 2f3033 f1f0f4 a8c8ff"
        );
    }

    /// Prints themes for the pictures in `THEMES_OF`, to compare them.
    #[test]
    #[ignore = "a tool for development"]
    fn print_themes() {
        let folder = std::env::var("THEMES_OF").unwrap();
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let pixels = image::open(entry.path()).unwrap().into_rgba8();
            let tuned = Base16 {
                accent_min_saturation: 0.2,
                accent_min_luminance: 0.2,
                accent_saturation: 1.5,
                accent_darken: 0.7,
                accent_lighten: 0.2,
                background_saturation: 0.5,
                background_darken: 0.3,
                background_lighten: 0.8,
                ..Base16::default()
            };
            for quantize_library in [Quantizer::Material, Quantizer::Quantize] {
                for (name, base16) in [("base", Base16::default()), ("tuned", tuned.clone())] {
                    let settings = ThemeGeneration { quantize_library, base16 };
                    let theme = generate(&pixels, &settings).unwrap();
                    for (family, scheme) in [
                        ("base16.dark", &theme.base16.dark),
                        ("base16.light", &theme.base16.light),
                        ("material.dark", &theme.material.dark),
                        ("material.light", &theme.material.light),
                    ] {
                        let file = entry.file_name();
                        let library = format!("{quantize_library:?}").to_lowercase();
                        print!("THEME {}|{library}|{name} {family}", file.display());
                        scheme.iter().for_each(|(key, color)| print!(" {key}={}", color.hex()));
                        println!();
                    }
                }
            }
        }
    }

    #[test]
    fn the_same_picture_always_gives_the_same_theme() {
        let pixels: Vec<u8> = (0..40_000u32)
            .flat_map(|i| [(i % 251) as u8, (i / 7 % 241) as u8, (i / 31 % 199) as u8, 255])
            .collect();
        let settings = ThemeGeneration::default();
        assert_eq!(generate(&pixels, &settings), generate(&pixels, &settings));
    }
}

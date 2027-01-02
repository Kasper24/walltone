//! Numbers that look random, and noise that changes smoothly from place to place.

use glam::{IVec3, Vec3};

/// Gives the same numbers every time it starts with the same seed.
#[derive(Clone, Debug)]
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Random(seed)
    }

    /// From 0 up to, but not including, 1.
    pub fn next(&mut self) -> f32 {
        // SplitMix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1 << 24) as f32
    }

    pub fn between(&mut self, [min, max]: [f32; 2]) -> f32 {
        min + self.next() * (max - min)
    }

    /// Anywhere from -1 to 1 on each axis.
    pub fn cube(&mut self) -> Vec3 {
        Vec3::from_array(std::array::from_fn(|_| self.next() * 2.0 - 1.0))
    }

    /// Anywhere in a ball of size 1.
    pub fn ball(&mut self) -> Vec3 {
        // More than half of the cube is in the ball.
        let tries = std::iter::repeat_with(|| self.cube()).take(64);
        tries.into_iter().find(|v| v.length_squared() <= 1.0).unwrap_or(Vec3::ZERO)
    }
}

/// The table of Ken Perlin's reference code.
const TABLE: [u8; 256] = [
    151, 160, 137, 91, 90, 15, 131, 13, 201, 95, 96, 53, 194, 233, 7, 225, 140, 36, 103, 30, 69,
    142, 8, 99, 37, 240, 21, 10, 23, 190, 6, 148, 247, 120, 234, 75, 0, 26, 197, 62, 94, 252, 219,
    203, 117, 35, 11, 32, 57, 177, 33, 88, 237, 149, 56, 87, 174, 20, 125, 136, 171, 168, 68, 175,
    74, 165, 71, 134, 139, 48, 27, 166, 77, 146, 158, 231, 83, 111, 229, 122, 60, 211, 133, 230,
    220, 105, 92, 41, 55, 46, 245, 40, 244, 102, 143, 54, 65, 25, 63, 161, 1, 216, 80, 73, 209, 76,
    132, 187, 208, 89, 18, 169, 200, 196, 135, 130, 116, 188, 159, 86, 164, 100, 109, 198, 173,
    186, 3, 64, 52, 217, 226, 250, 124, 123, 5, 202, 38, 147, 118, 126, 255, 82, 85, 212, 207, 206,
    59, 227, 47, 16, 58, 17, 182, 189, 28, 42, 223, 183, 170, 213, 119, 248, 152, 2, 44, 154, 163,
    70, 221, 153, 101, 155, 167, 43, 172, 9, 129, 22, 39, 253, 19, 98, 108, 110, 79, 113, 224, 232,
    178, 185, 112, 104, 218, 246, 97, 228, 251, 34, 242, 193, 238, 210, 144, 12, 191, 179, 162,
    241, 81, 51, 145, 235, 249, 14, 239, 107, 49, 192, 214, 31, 181, 199, 106, 157, 184, 84, 204,
    176, 115, 121, 50, 45, 127, 4, 150, 254, 138, 236, 205, 93, 222, 114, 67, 29, 24, 72, 243, 141,
    128, 195, 78, 66, 215, 61, 156, 180,
];

fn hash(i: i32) -> i32 {
    i32::from(TABLE[(i & 255) as usize])
}

/// Simplex noise along a line, from -1 to 1.
pub fn noise1(x: f32) -> f32 {
    let i = x.floor();
    let part = |cell: f32| {
        let d = x - cell;
        let h = hash(cell as i32);
        let slope = (1 + (h & 7)) as f32 * if h & 8 == 0 { 1.0 } else { -1.0 };
        (1.0 - d * d).max(0.0).powi(4) * slope * d
    };
    0.395 * (part(i) + part(i + 1.0))
}

/// Simplex noise in space, from -1 to 1.
pub fn noise3(at: Vec3) -> f32 {
    let cell = (at + at.element_sum() / 3.0).floor();
    let first = at - cell + cell.element_sum() / 6.0;
    // Which of the six tetrahedrons of the cell it's in.
    let largest = match first {
        v if v.x >= v.y && v.x >= v.z => IVec3::X,
        v if v.y >= v.z => IVec3::Y,
        _ => IVec3::Z,
    };
    let smallest = match first {
        v if v.z < v.x && v.z <= v.y => IVec3::Z,
        v if v.y < v.x => IVec3::Y,
        _ => IVec3::X,
    };
    let cell = cell.as_ivec3();
    let corners = [IVec3::ZERO, largest, IVec3::ONE - smallest, IVec3::ONE];
    let parts = corners.into_iter().zip(0..).map(|(corner, n)| {
        let d = first - corner.as_vec3() + n as f32 / 6.0;
        let c = cell + corner;
        let near = (0.6 - d.length_squared()).max(0.0);
        let h = hash(c.x + hash(c.y + hash(c.z))) & 15;
        let u = if h < 8 { d.x } else { d.y };
        let v = match h {
            0..4 => d.y,
            12 | 14 => d.x,
            _ => d.z,
        };
        let slope = if h & 1 == 0 { u } else { -u } + if h & 2 == 0 { v } else { -v };
        near.powi(4) * slope
    });
    32.0 * parts.sum::<f32>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_smooth_and_stays_in_its_range() {
        let mut random = Random::new(1);
        let (mut least, mut most) = (0.0_f32, 0.0_f32);
        for _ in 0..20_000 {
            let at = random.cube() * 50.0;
            let here = noise3(at);
            assert!((here - noise3(at + random.cube() * 0.001)).abs() < 0.02);
            assert!((noise1(at.x) - noise1(at.x + 0.001)).abs() < 0.02);
            assert!(here.abs() <= 1.0 && noise1(at.x).abs() <= 1.0);
            (least, most) = (least.min(here), most.max(here));
        }
        assert!(least < -0.7 && most > 0.7, "{least} {most}");
    }

    #[test]
    fn random_numbers_cover_their_range() {
        let mut random = Random::new(7);
        let numbers: Vec<f32> = (0..1000).map(|_| random.between([2.0, 4.0])).collect();
        assert!(numbers.iter().all(|n| (2.0..4.0).contains(n)));
        let middle = numbers.iter().sum::<f32>() / 1000.0;
        assert!((middle - 3.0).abs() < 0.1);
        assert!((0..100).all(|_| random.ball().length() <= 1.0));
    }
}

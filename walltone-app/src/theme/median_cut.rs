//! Modified median cut quantization, after the `quantize` npm package, which
//! in turn follows the Leptonica library.

const BITS: u32 = 5;
const SHIFT: u32 = 8 - BITS;
const SIDE: usize = 1 << BITS;
const MAX_ITERATIONS: usize = 1000;
/// This share of the colours is picked by population alone, the rest by
/// population times volume.
const BY_POPULATION: f64 = 0.75;

type Histogram = Vec<u64>;

#[derive(Clone)]
struct Cell {
    low: [i32; 3],
    high: [i32; 3],
    count: u64,
}

fn index(r: i32, g: i32, b: i32) -> usize {
    ((r as usize) << (2 * BITS)) + ((g as usize) << BITS) + b as usize
}

impl Cell {
    fn new(low: [i32; 3], high: [i32; 3], histogram: &Histogram) -> Self {
        let mut cell = Self { low, high, count: 0 };
        let mut count = 0;
        cell.each(|r, g, b| count += histogram[index(r, g, b)]);
        cell.count = count;
        cell
    }

    fn each(&self, mut visit: impl FnMut(i32, i32, i32)) {
        for r in self.low[0]..=self.high[0] {
            for g in self.low[1]..=self.high[1] {
                for b in self.low[2]..=self.high[2] {
                    visit(r, g, b);
                }
            }
        }
    }

    fn weight(&self) -> i64 {
        let volume: i64 =
            (0..3).map(|axis| i64::from(self.high[axis] - self.low[axis] + 1)).product();
        self.count as i64 * volume
    }

    fn average(&self, histogram: &Histogram) -> [u8; 3] {
        let size = f64::from(1u32 << SHIFT);
        if self.count == 0 {
            return [0, 1, 2]
                .map(|axis| (size * f64::from(self.low[axis] + self.high[axis] + 1) / 2.0) as u8);
        }
        let mut sums = [0.0; 3];
        self.each(|r, g, b| {
            let count = histogram[index(r, g, b)] as f64;
            for (sum, value) in sums.iter_mut().zip([r, g, b]) {
                *sum += count * (f64::from(value) + 0.5) * size;
            }
        });
        sums.map(|sum| (sum / self.count as f64) as u8)
    }

    /// Splits along the longest side, near the median.
    fn split(&self, histogram: &Histogram) -> (Self, Option<Self>) {
        if self.count == 1 {
            return (self.clone(), None);
        }
        let sizes = [0, 1, 2].map(|axis| self.high[axis] - self.low[axis] + 1);
        let longest = *sizes.iter().max().unwrap_or(&0);
        let axis = sizes.iter().position(|size| *size == longest).unwrap_or(0);

        let mut slices = [0u64; SIDE];
        self.each(|r, g, b| slices[[r, g, b][axis] as usize] += histogram[index(r, g, b)]);
        let mut partial = [0u64; SIDE];
        let mut total = 0;
        for i in self.low[axis]..=self.high[axis] {
            total += slices[i as usize];
            partial[i as usize] = total;
        }
        // Zero outside of the cell.
        let up_to =
            |i: i32| usize::try_from(i).ok().and_then(|i| partial.get(i)).copied().unwrap_or(0);
        let beyond = |i: i32| {
            if (self.low[axis]..=self.high[axis]).contains(&i) {
                total - up_to(i)
            } else {
                0
            }
        };

        let median = (self.low[axis]..=self.high[axis])
            .find(|i| up_to(*i) as f64 > total as f64 / 2.0)
            .unwrap_or(self.high[axis]);
        let left = median - self.low[axis];
        let right = self.high[axis] - median;
        let mut cut = if left <= right {
            (self.high[axis] - 1).min((f64::from(median) + f64::from(right) / 2.0) as i32)
        } else {
            self.low[axis].max((f64::from(median - 1) - f64::from(left) / 2.0) as i32)
        };
        while up_to(cut) == 0 && cut < self.high[axis] {
            cut += 1;
        }
        while beyond(cut) == 0 && up_to(cut - 1) != 0 {
            cut -= 1;
        }
        let (mut high, mut low) = (self.high, self.low);
        high[axis] = cut;
        low[axis] = cut + 1;
        (Self::new(self.low, high, histogram), Some(Self::new(low, self.high, histogram)))
    }
}

/// The most important colours first.
pub fn quantize(pixels: &[[u8; 3]], colors: usize) -> Vec<[u8; 3]> {
    let mut histogram: Histogram = vec![0; SIDE * SIDE * SIDE];
    let mut low = [i32::MAX; 3];
    let mut high = [0; 3];
    for pixel in pixels {
        let cell = pixel.map(|c| i32::from(c >> SHIFT));
        histogram[index(cell[0], cell[1], cell[2])] += 1;
        for axis in 0..3 {
            low[axis] = low[axis].min(cell[axis]);
            high[axis] = high[axis].max(cell[axis]);
        }
    }
    if pixels.is_empty() {
        return Vec::new();
    }

    let mut cells = vec![Cell::new(low, high, &histogram)];
    refine(&mut cells, &histogram, BY_POPULATION * colors as f64, |cell| cell.count as i64);
    // Largest first, which is also how ties are broken below.
    cells.sort_by_key(|cell| cell.count);
    cells.reverse();
    let target = colors as f64 - cells.len() as f64;
    refine(&mut cells, &histogram, target, Cell::weight);
    cells.sort_by_key(Cell::weight);
    cells.iter().rev().map(|cell| cell.average(&histogram)).collect()
}

/// Keeps splitting whichever cell ranks highest.
fn refine(cells: &mut Vec<Cell>, histogram: &Histogram, target: f64, rank: fn(&Cell) -> i64) {
    let mut count = 1;
    for _ in 0..MAX_ITERATIONS {
        cells.sort_by_key(rank);
        let Some(cell) = cells.pop() else { return };
        if cell.count == 0 {
            cells.push(cell);
            continue;
        }
        let (first, second) = cell.split(histogram);
        cells.push(first);
        if let Some(second) = second {
            cells.push(second);
            count += 1;
        }
        if f64::from(count) >= target {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_dominant_colors() {
        let mut pixels = vec![[200, 30, 30]; 600];
        pixels.extend(vec![[30, 30, 200]; 300]);
        pixels.extend(vec![[30, 200, 30]; 100]);
        let palette = quantize(&pixels, 4);
        for wanted in [[200, 30, 30], [30, 30, 200], [30, 200, 30]] {
            let near = |c: &[u8; 3]| c.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 8);
            assert!(palette.iter().any(near), "{wanted:?} is missing from {palette:?}");
        }
    }

    #[test]
    fn copes_with_degenerate_pictures() {
        assert!(quantize(&[], 8).is_empty());
        assert!(!quantize(&[[10, 20, 30]], 8).is_empty());
        assert!(!quantize(&[[10, 20, 30]; 5000], 128).is_empty());
    }
}

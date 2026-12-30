//! Wu's quantizer, which divides the colours where that reduces variance most.
//!
//! The `material-colors` crate has it as well, but rounds differently from the
//! JavaScript library that themes were generated with so far.

const BITS: u32 = 5;
const SIDE: usize = (1 << BITS) + 1;

/// Sums over all colours up to some corner: the number of pixels, their red,
/// green and blue, and the squares of those.
type Sums = [f64; 5];

#[derive(Clone, Copy)]
struct Cell {
    low: [usize; 3],
    high: [usize; 3],
}

struct Table(Vec<Sums>);

fn add(a: Sums, b: Sums, sign: f64) -> Sums {
    [0, 1, 2, 3, 4].map(|i| a[i] + sign * b[i])
}

/// How well one average colour can stand for these pixels.
fn concentration(sums: Sums) -> f64 {
    (sums[1] * sums[1] + sums[2] * sums[2] + sums[3] * sums[3]) / sums[0]
}

impl Table {
    fn new(pixels: &[[u8; 3]]) -> Self {
        let mut table = Self(vec![[0.0; 5]; SIDE * SIDE * SIDE]);
        for pixel in pixels {
            let [r, g, b] = pixel.map(|c| usize::from(c >> (8 - BITS)) + 1);
            let values = pixel.map(f64::from);
            let squares = values.iter().map(|v| v * v).sum();
            let cell = &mut table.0[Self::index([r, g, b])];
            *cell = add(*cell, [1.0, values[0], values[1], values[2], squares], 1.0);
        }
        for r in 1..SIDE {
            let mut area = [[0.0; 5]; SIDE];
            for g in 1..SIDE {
                let mut line = [0.0; 5];
                for b in 1..SIDE {
                    line = add(line, table.0[Self::index([r, g, b])], 1.0);
                    area[b] = add(area[b], line, 1.0);
                    table.0[Self::index([r, g, b])] =
                        add(table.0[Self::index([r - 1, g, b])], area[b], 1.0);
                }
            }
        }
        table
    }

    fn index([r, g, b]: [usize; 3]) -> usize {
        (r * SIDE + g) * SIDE + b
    }

    /// Everything inside of the cell.
    fn within(&self, cell: &Cell) -> Sums {
        let mut sums = [0.0; 5];
        for corner in 0..8 {
            let point = [0, 1, 2].map(|axis| {
                if corner >> axis & 1 == 0 {
                    cell.high[axis]
                } else {
                    cell.low[axis]
                }
            });
            let sign = if u32::count_ones(corner) % 2 == 0 { 1.0 } else { -1.0 };
            sums = add(sums, self.0[Self::index(point)], sign);
        }
        sums
    }

    fn variance(&self, cell: &Cell) -> f64 {
        let cells: usize = (0..3).map(|axis| cell.high[axis] - cell.low[axis]).product();
        if cells <= 1 {
            return 0.0;
        }
        let sums = self.within(cell);
        sums[4] - concentration(sums)
    }

    fn cut(&self, cell: &Cell) -> Option<(Cell, Cell)> {
        let whole = self.within(cell);
        let best = [0, 1, 2].map(|axis| {
            let mut best = (0.0, None);
            for position in cell.low[axis] + 1..cell.high[axis] {
                let mut part = *cell;
                part.high[axis] = position;
                let first = self.within(&part);
                let second = add(whole, first, -1.0);
                if first[0] == 0.0 || second[0] == 0.0 {
                    continue;
                }
                let score = concentration(first) + concentration(second);
                if score > best.0 {
                    best = (score, Some(position));
                }
            }
            best
        });
        let axis = if best[0].0 >= best[1].0 && best[0].0 >= best[2].0 {
            0
        } else if best[1].0 >= best[2].0 {
            1
        } else {
            2
        };
        let position = best[axis].1?;
        let (mut first, mut second) = (*cell, *cell);
        first.high[axis] = position;
        second.low[axis] = position;
        Some((first, second))
    }
}

pub fn quantize(pixels: &[[u8; 3]], colors: usize) -> Vec<[u8; 3]> {
    let table = Table::new(pixels);
    let mut cells = vec![(Cell { low: [0; 3], high: [SIDE - 1; 3] }, 0.0)];
    let mut next = 0;
    while cells.len() < colors {
        match table.cut(&cells[next].0) {
            Some((first, second)) => {
                cells[next] = (first, table.variance(&first));
                cells.push((second, table.variance(&second)));
            }
            None => cells[next].1 = 0.0,
        }
        next = 0;
        for (i, (_, variance)) in cells.iter().enumerate() {
            if *variance > cells[next].1 {
                next = i;
            }
        }
        if cells[next].1 <= 0.0 {
            break;
        }
    }
    cells
        .iter()
        .map(|(cell, _)| table.within(cell))
        .filter(|sums| sums[0] > 0.0)
        .map(|sums| [1, 2, 3].map(|i| super::color::round(sums[i] / sums[0]) as u8))
        .collect()
}

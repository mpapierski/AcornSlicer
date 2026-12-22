// SPDX-License-Identifier: AGPL-3.0-only
//! Weighted least squares fit of a cubic B-spline: Bambu Studio v02.09.02.62,
//! src/libslic3r/Geometry/{Curves,Bicubic}.hpp (Prusa Research, Bambu Lab and contributors).
//!
//! The fit is a QR decomposition with full pivoting of Eigen 3.3.7 (Gael Guennebaud, Benoit
//! Jacob and contributors, MPL-2.0) in single precision. Its sums run in lanes of four from
//! aligned addresses on, and only packets are fused, which decides the last digits.
use super::Point3;

const LANES: usize = 4;

/// `PiecewiseFittedCurve` over the height.
pub(super) struct Curve {
    coefficients: [Vec<f32>; 2],
    start: f32,
    segment: f32,
}

impl Curve {
    /// `fit_cubic_bspline()`
    pub fn fit(points: &[Point3], weights: &[f32], segments: usize) -> Self {
        let roots: Vec<f32> = weights.iter().map(|w| w.sqrt()).collect();
        let start = points[0][2];
        let segment = (points[points.len() - 1][2] - start) / segments as f32;
        let mut matrix = Matrix::new(points.len(), segments + 1);
        for (row, (point, &root)) in points.iter().zip(&roots).enumerate() {
            for (parameter, weight) in kernels(point[2], start, segment, segments + 1) {
                let cell = matrix.at(row, parameter);
                matrix.values[cell] = weight.mul_add(root, matrix.values[cell]);
            }
        }
        let qr = Qr::new(matrix);
        let coefficients = [0, 1].map(|axis| {
            qr.solve(points.iter().zip(&roots).map(|(point, root)| point[axis] * root).collect())
        });
        Self { coefficients, start, segment }
    }

    /// `get_fitted_value()`
    pub fn at(&self, z: f32) -> [f32; 2] {
        let mut out = [0.; 2];
        for (i, weight) in kernels(z, self.start, self.segment, self.coefficients[0].len()) {
            out = [0, 1].map(|axis| out[axis] + weight * self.coefficients[axis][i]);
        }
        out
    }
}

/// The parameters around a height with their weights. Those past the ends count for the ends.
fn kernels(z: f32, start: f32, segment: f32, count: usize) -> [(usize, f32); 4] {
    let right = ((z - start) / segment).floor() as i32;
    std::array::from_fn(|i| {
        let index = right - 1 + i as i32;
        let distance = ((index as f32).mul_add(segment, start) - z) / segment;
        (index.clamp(0, count as i32 - 1) as usize, kernel(distance))
    })
}

/// `CubicBSplineKernel`
fn kernel(x: f32) -> f32 {
    let cubic = |k: [f64; 4], x: f32| {
        let k = k.map(|v| (v / 6.) as f32);
        let squared = x * x;
        (squared * x).mul_add(k[3], squared.mul_add(k[2], x.mul_add(k[1], k[0])))
    };
    let x = x.abs();
    if x >= 2. {
        0.
    } else if x <= 1. {
        cubic([4., 0., -6., 3.], x)
    } else {
        cubic([1., -3., 3., -1.], x - 1.)
    }
}

/// Stored by columns; the first value is aligned.
struct Matrix {
    rows: usize,
    columns: usize,
    values: Vec<f32>,
}

impl Matrix {
    fn new(rows: usize, columns: usize) -> Self {
        Self { rows, columns, values: vec![0.; rows * columns] }
    }

    fn at(&self, row: usize, column: usize) -> usize {
        column * self.rows + row
    }

    /// The part of a column below a row.
    fn below(&self, row: usize, column: usize) -> std::ops::Range<usize> {
        self.at(row, column) + 1..(column + 1) * self.rows
    }
}

/// `first_default_aligned()`: values before the first aligned address.
fn unaligned(index: usize, size: usize) -> usize {
    (index.next_multiple_of(LANES) - index).min(size)
}

/// `predux()`
fn sum(p: [f32; LANES]) -> f32 {
    (p[0] + p[1]) + (p[2] + p[3])
}

/// The part of the products of columns with a reflector that runs in packets: aligned for the
/// reflector. The indexes are those of the first values.
fn lanes(column: usize, reflector: usize, depth: usize, columns: usize) -> std::ops::Range<usize> {
    if unaligned(column, depth) == depth || unaligned(reflector, columns) == columns {
        return 0..0;
    }
    let start = unaligned(reflector, depth);
    start..start + (depth - start) / LANES * LANES
}

/// The product of a column with a reflector: a row of `general_matrix_vector_product`.
fn project(column: &[f32], reflector: &[f32], lanes: std::ops::Range<usize>) -> f32 {
    let add = |total: f32, i: usize| total + column[i] * reflector[i];
    let mut total = (0..lanes.start).fold(0., add);
    if !lanes.is_empty() {
        let mut packet = [0_f32; LANES];
        for i in lanes.clone().step_by(LANES) {
            packet = std::array::from_fn(|l| column[i + l].mul_add(reflector[i + l], packet[l]));
        }
        total += sum(packet);
    }
    (lanes.end..reflector.len()).fold(total, add)
}

/// The sum of the products of two columns: two packets take turns.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let products: Vec<f32> = a.iter().zip(b).map(|(a, b)| a * b).collect();
    let (packets, rest) = products.as_chunks::<LANES>();
    let add = |a: [f32; LANES], b: &[f32; LANES]| std::array::from_fn(|i| a[i] + b[i]);
    let total = match packets {
        [] => return products.into_iter().reduce(|a, b| a + b).unwrap_or(0.),
        [only] => *only,
        [first, second, more @ ..] => {
            let (pairs, last) = more.as_chunks::<2>();
            let (mut total, mut other) = (*first, *second);
            for [a, b] in pairs {
                total = add(total, a);
                other = add(other, b);
            }
            last.iter().fold(add(total, &other), add)
        }
    };
    rest.iter().fold(sum(total), |total, v| total + v)
}

/// `FullPivHouseholderQR`
struct Qr {
    matrix: Matrix,
    factors: Vec<f32>,
    row_swaps: Vec<usize>,
    /// Where each parameter went.
    order: Vec<usize>,
    rank: usize,
}

impl Qr {
    fn new(mut m: Matrix) -> Self {
        let size = m.rows.min(m.columns);
        let precision = f32::EPSILON * size as f32;
        let mut factors = vec![0.; size];
        let mut row_swaps: Vec<_> = (0..size).collect();
        let mut order: Vec<_> = (0..m.columns).collect();
        let (mut biggest, mut most, mut pivots) = (0., 0_f32, size);
        for k in 0..size {
            let mut pivot = (m.values[m.at(k, k)].abs(), k, k);
            for column in k..m.columns {
                for row in k..m.rows {
                    let value = m.values[m.at(row, column)].abs();
                    if value > pivot.0 {
                        pivot = (value, row, column);
                    }
                }
            }
            let (value, row, column) = pivot;
            if k == 0 {
                biggest = value;
            }
            if value <= biggest * precision {
                pivots = k;
                break;
            }
            row_swaps[k] = row;
            order.swap(k, column);
            for c in k..m.columns {
                let (a, b) = (m.at(k, c), m.at(row, c));
                m.values.swap(a, b);
            }
            for r in 0..m.rows {
                let (a, b) = (m.at(r, k), m.at(r, column));
                m.values.swap(a, b);
            }
            let (factor, diagonal) = m.reflector(k);
            factors[k] = factor;
            let at = m.at(k, k);
            m.values[at] = diagonal;
            most = most.max(diagonal.abs());
            m.reflect(k, factor);
        }
        let least = most * precision;
        let significant = |&&k: &&usize| m.values[m.at(k, k)].abs() > least;
        let rank = (0..pivots).collect::<Vec<_>>().iter().filter(significant).count();
        Self { matrix: m, factors, row_swaps, order, rank }
    }

    /// `solve()` for one column.
    fn solve(&self, mut c: Vec<f32>) -> Vec<f32> {
        let m = &self.matrix;
        for k in 0..self.rank {
            c.swap(k, self.row_swaps[k]);
            let factor = self.factors[k];
            let (first, bottom) = c[k..].split_first_mut().expect("rank is at most the height");
            if bottom.is_empty() {
                *first *= 1. - factor;
            } else if factor != 0. {
                let essential = &m.values[m.below(k, k)];
                let along = dot(essential, bottom) + *first;
                *first -= factor * along;
                for (value, e) in bottom.iter_mut().zip(essential) {
                    *value -= factor * e * along;
                }
            }
        }
        m.solve_upper(&mut c[..self.rank]);
        let mut out = vec![0.; m.columns];
        for k in 0..self.rank {
            out[self.order[k]] = c[k];
        }
        out
    }
}

impl Matrix {
    /// `makeHouseholderInPlace()` below the diagonal: the factor and the new diagonal.
    fn reflector(&mut self, k: usize) -> (f32, f32) {
        let first = self.values[self.at(k, k)];
        let below = self.below(k, k);
        let tail = &mut self.values[below];
        let squared = dot(tail, tail);
        if squared <= f32::MIN_POSITIVE {
            tail.fill(0.);
            return (0., first);
        }
        let length = (first * first + squared).sqrt();
        let diagonal = if first >= 0. { -length } else { length };
        tail.iter_mut().for_each(|v| *v /= first - diagonal);
        ((diagonal - first) / diagonal, diagonal)
    }

    /// `applyHouseholderOnTheLeft()` to the columns after `k`.
    fn reflect(&mut self, k: usize, factor: f32) {
        let columns = k + 1..self.columns;
        if k + 1 == self.rows {
            for column in columns {
                let at = self.at(k, column);
                self.values[at] *= 1. - factor;
            }
            return;
        }
        if factor == 0. || columns.is_empty() {
            return;
        }
        let along = self.project(k);
        let essential: Vec<_> = self.values[self.below(k, k)].iter().map(|v| factor * v).collect();
        for (column, along) in columns.zip(along) {
            let at = self.at(k, column);
            let along = along + self.values[at];
            self.values[at] -= factor * along;
            let below = self.below(k, column);
            for (value, e) in self.values[below].iter_mut().zip(&essential) {
                *value -= along * e;
            }
        }
    }

    /// The products of the reflector `k` with each column after it, below the diagonal.
    fn project(&self, k: usize) -> Vec<f32> {
        let reflector = self.below(k, k);
        let first = self.at(k + 1, k + 1);
        let lanes = lanes(first, reflector.start, reflector.len(), self.columns - k - 1);
        let reflector = &self.values[reflector];
        let columns = k + 1..self.columns;
        columns.map(|c| project(&self.values[self.below(k, c)], reflector, lanes.clone())).collect()
    }

    /// `triangular_solve_vector` for the upper triangle, in panels from the end.
    fn solve_upper(&self, x: &mut [f32]) {
        /// `EIGEN_TUNE_TRIANGULAR_PANEL_WIDTH`
        const PANEL: usize = 8;
        let mut end = x.len();
        while end > 0 {
            let start = end.saturating_sub(PANEL);
            for i in (start..end).rev() {
                x[i] /= self.values[self.at(i, i)];
                for row in start..i {
                    x[row] -= x[i] * self.values[self.at(row, i)];
                }
            }
            if start > 0 {
                let (rest, panel) = x.split_at_mut(start);
                self.subtract(start, &panel[..end - start], rest);
            }
            end = start;
        }
    }

    /// Subtracts the columns from `first` on times `x` from the rows above them:
    /// `general_matrix_vector_product` for columns.
    fn subtract(&self, first: usize, x: &[f32], out: &mut [f32]) {
        let size = out.len();
        let step = (LANES - self.rows % LANES) % LANES;
        let offset = unaligned(self.at(0, first), size);
        let mut end = size / LANES * LANES;
        // Whether one column in four is aligned with the result, and the ones before it.
        let mut shifted = !step.is_multiple_of(LANES / 2);
        let mut skipped = 0;
        if offset == size {
            (end, shifted) = (0, false);
        } else if let Some(skip) = (0..LANES).find(|s| (offset + step * s).is_multiple_of(LANES)) {
            skipped = skip.min(x.len());
        } else {
            shifted = false;
        }
        let column = |i: usize| &self.values[self.at(0, first + i)..][..size];
        let fours = skipped + (x.len() - skipped) / 4 * 4;
        for i in (skipped..fours).step_by(4) {
            let order = if shifted && step == 1 { [0, 3, 2, 1] } else { [0, 1, 2, 3] };
            let factors = order.map(|o| -x[i + o]);
            let columns = order.map(|o| column(i + o));
            // Pairs of packets are fused if the columns are shifted.
            let fused = if shifted { end.saturating_sub(LANES) / (2 * LANES) * (2 * LANES) } else { 0 };
            for (row, value) in out.iter_mut().enumerate() {
                let products = || std::array::from_fn::<f32, 4, _>(|c| columns[c][row] * factors[c]);
                if row < fused {
                    for c in 0..4 {
                        *value = columns[c][row].mul_add(factors[c], *value);
                    }
                } else if row < end {
                    let [a, b, c, d] = products();
                    *value += (a + b) + (c + d);
                } else {
                    products().iter().for_each(|product| *value += product);
                }
            }
        }
        for i in (fours..x.len()).chain(0..skipped) {
            let (column, factor) = (column(i), -x[i]);
            for (row, value) in out.iter_mut().enumerate() {
                if row < end {
                    *value = column[row].mul_add(factor, *value);
                } else {
                    *value += column[row] * factor;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Curve;

    /// Results of Studio's `fit_cubic_bspline()`: a hash over all bits of the coefficients and
    /// a value of the curve.
    #[test]
    #[expect(clippy::excessive_precision, reason = "as Studio prints them")]
    fn fits_like_studio() {
        let cases = [
            (23, 5, 0xc3e6d194, [0.111382432, 1.02090347]),
            (61, 14, 0xd989af57, [0.15057905, 2.37610912]),
        ];
        for (count, segments, hash, middle) in cases {
            let number = |i: usize, scale: f32| i as f32 * scale;
            let point = |i| [number(i * i % 7, 0.1), number(i * 3 % 11, 0.3), 0.2_f32.mul_add(i as f32, 0.1)];
            let points: Vec<_> = (0..count).map(point).collect();
            let weights: Vec<_> =
                (0..count).map(|i| 1. / 0.1_f32.mul_add((i * 5 % 13) as f32, 0.1)).collect();
            let curve = Curve::fit(&points, &weights, segments);
            let bits = curve.coefficients.iter().flatten().map(|v| v.to_bits());
            let ours = bits.fold(0_u32, |h, b| h.wrapping_mul(31).wrapping_add(b));
            assert_eq!((ours, curve.at(points[count / 2][2])), (hash, middle));
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! The corners of the convex hull of a part, which Bambu Studio takes from Qhull 2015.2 in
//! `its_convex_hull()`. Points in the middle of an edge or a face are none.
//!
//! This is the same method, quickhull, with Qhull's limits for what still counts as flat, but
//! it is not a port: Qhull computes with rounded numbers and repairs the hull after each
//! point, by merging facets that are flat or turned inwards. Here it is exact on which side of
//! a facet a point is, so that nothing needs repair, and flat facets are merged at the end.
//!
//! So the corners can differ from Qhull's. Its limits are some 1e-13 mm, but a corner between
//! facets that are almost parallel can stand out by more and still be flat for one of the two.
//! Of 44,000 bodies made of rounded cylinders, spheres and edges, 112 had such a corner. It
//! stood out by less than 1e-6 mm, a tenth of a unit, and did not change where the body goes.
use std::cmp::Ordering;

type Vertex = [f32; 3];

/// A triangle of the hull, counter-clockwise from outside.
struct Facet {
    corners: [usize; 3],
    /// Across the edges from each corner to the next one.
    neighbours: [usize; 3],
    /// As long as twice the area.
    normal: [f64; 3],
    /// The sums of the magnitudes that `normal` was rounded from.
    magnitude: [f64; 3],
    /// The farthest point above this facet, from which `Hull::next` leads to others.
    outside: Option<usize>,
    removed: bool,
}

struct Hull<'a> {
    points: &'a [Vertex],
    facets: Vec<Facet>,
    /// By point: the next one that is outside of the same facet.
    next: Vec<Option<usize>>,
    /// By point of the last horizon: the new facets that end and start there.
    cone: Vec<[usize; 2]>,
    /// `qh.DISTround`
    roundoff: f64,
}

/// The corners of the hull of `points`, or nothing if they are all in one plane or not finite.
pub fn corners(points: &[Vertex]) -> Vec<Vertex> {
    let mut hull = Hull {
        points,
        facets: Vec::new(),
        next: vec![None; points.len()],
        cone: vec![[0; 2]; points.len()],
        roundoff: roundoff(points),
    };
    if !hull.start() {
        return Vec::new();
    }
    let mut facet = 0;
    while facet < hull.facets.len() {
        if let Some(farthest) = hull.facets[facet].outside {
            hull.add(facet, farthest);
        }
        facet += 1;
    }
    hull.corners()
}

/// `qh_maxmin()`, `qh_distround()`: the most by which Qhull expects a distance to be wrong.
fn roundoff(points: &[Vertex]) -> f64 {
    let sides: [f64; 3] = std::array::from_fn(|i| {
        points.iter().map(|p| f64::from(p[i].abs())).fold(0., f64::max)
    });
    let largest = sides.into_iter().fold(0., f64::max);
    let sum = (3f64.sqrt() * largest).min(sides.iter().sum());
    f64::EPSILON * (3. * sum * 1.01 + largest)
}

impl Hull<'_> {
    /// Four points that span a volume, and the points that are outside of it.
    fn start(&mut self) -> bool {
        let points = self.points;
        if !points.as_flattened().iter().all(|v| v.is_finite()) {
            return false;
        }
        let farthest = |distance: &dyn Fn(usize) -> f64| {
            let distances = (0..points.len()).map(|i| (distance(i), i));
            distances.max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, i)| i)
        };
        let apart = |i: usize, j: usize| minus(points[i], points[j]);
        let square = |v: [f64; 3]| dot(v, v);
        let Some(a) = farthest(&|i| -f64::from(points[i][0])) else { return false };
        let Some(b) = farthest(&|i| square(apart(i, a))) else { return false };
        let first = apart(b, a);
        let Some(c) = farthest(&|i| square(cross(first, apart(i, a)).0)) else { return false };
        let normal = cross(first, apart(c, a)).0;
        let Some(d) = farthest(&|i| dot(normal, apart(i, a)).abs()) else { return false };
        let (b, c) = match side([a, b, c, d].map(|i| points[i])) {
            Ordering::Less => (b, c),
            Ordering::Greater => (c, b),
            Ordering::Equal => return false,
        };
        self.push([a, b, c], [1, 2, 3]);
        self.push([b, a, d], [0, 3, 2]);
        self.push([c, b, d], [0, 1, 3]);
        self.push([a, c, d], [0, 2, 1]);
        self.assign(0..points.len(), 0);
        true
    }

    fn push(&mut self, corners: [usize; 3], neighbours: [usize; 3]) {
        let [a, b, c] = corners.map(|i| self.points[i]);
        let (normal, magnitude) = cross(minus(b, a), minus(c, a));
        let (outside, removed) = (None, false);
        self.facets.push(Facet { corners, neighbours, normal, magnitude, outside, removed });
    }

    /// How far `point` is above the plane of `facet`, times the length of the normal.
    fn above(&self, facet: usize, point: usize) -> f64 {
        dot(self.facets[facet].normal, minus(self.points[point], self.points[self.facets[facet].corners[0]]))
    }

    /// Whether `point`, which is so far `above()`, really is on the outer side of `facet`.
    fn sees(&self, facet: usize, point: usize, above: f64) -> bool {
        /// More than the rounding of a distance, as in Shewchuk's `orient3d()`.
        const ERROR: f64 = 8. * f64::EPSILON;
        let Facet { corners, magnitude, .. } = &self.facets[facet];
        let away = minus(self.points[point], self.points[corners[0]]);
        if above.abs() > ERROR * dot(*magnitude, away.map(f64::abs)) {
            return above > 0.;
        }
        let [a, b, c] = corners.map(|i| self.points[i]);
        side([a, b, c, self.points[point]]) == Ordering::Greater
    }

    /// `qh_partitionall()`, `qh_partitionpoint()`: gives each point to one of the facets from
    /// `first` on that it is above of. The others are inside, or as good as on the hull.
    fn assign(&mut self, points: impl Iterator<Item = usize>, first: usize) {
        // `qh.MINoutside`
        let limit = 4. * self.roundoff;
        // A plane, its limit and the farthest point yet.
        let mut planes: Vec<_> = self.facets[first..]
            .iter()
            .map(|f| (f.normal, self.points[f.corners[0]], limit * length(f.normal), 0.))
            .collect();
        for point in points {
            let position = self.points[point];
            for (facet, (normal, corner, limit, farthest)) in (first..).zip(&mut planes) {
                let above = dot(*normal, minus(position, *corner));
                if above < *limit || !self.sees(facet, point, above) {
                    continue;
                }
                let outside = &mut self.facets[facet].outside;
                if above > *farthest {
                    *farthest = above;
                    self.next[point] = outside.replace(point);
                } else if let Some(first) = *outside {
                    self.next[point] = self.next[first].replace(point);
                }
                break;
            }
        }
    }

    /// Replaces the facets that `point` sees, of which `facet` is one, by a cone.
    fn add(&mut self, facet: usize, point: usize) {
        self.facets[facet].removed = true;
        let (mut visible, mut next) = (vec![facet], 0);
        // From, to, and the facet and its edge on the other side.
        let mut horizon = Vec::new();
        while let Some(&seen) = visible.get(next) {
            next += 1;
            for i in 0..3 {
                let Facet { corners, neighbours, .. } = self.facets[seen];
                let other = neighbours[i];
                if self.facets[other].removed {
                    continue;
                }
                if self.sees(other, point, self.above(other, point)) {
                    self.facets[other].removed = true;
                    visible.push(other);
                    continue;
                }
                let (from, to) = (corners[i], corners[(i + 1) % 3]);
                let edge = self.facets[other].corners.iter().position(|c| *c == to);
                horizon.push((from, to, other, edge.expect("neighbours share an edge")));
            }
        }
        // The horizon is a closed line that visits each of its points once.
        let first = self.facets.len();
        for (facet, (from, to, other, edge)) in (first..).zip(&horizon) {
            self.cone[*to][0] = facet;
            self.cone[*from][1] = facet;
            self.facets[*other].neighbours[*edge] = facet;
        }
        for (from, to, other, _) in horizon {
            self.push([from, to, point], [other, self.cone[to][1], self.cone[from][0]]);
        }
        let mut left = Vec::new();
        for facet in visible {
            let mut next = self.facets[facet].outside.take();
            while let Some(outside) = next {
                next = self.next[outside];
                if outside != point {
                    left.push(outside);
                }
            }
        }
        self.assign(left.into_iter(), first);
    }

    /// The points in which three or more faces meet.
    fn corners(&self) -> Vec<Vertex> {
        // The largest facet of the face that each facet is part of. As in Qhull a face keeps
        // the plane of that one, since those of slivers are little more than rounding.
        let mut faces = vec![None; self.facets.len()];
        let size = |facet: &usize| length(self.facets[*facet].normal);
        let mut largest: Vec<_> = (0..faces.len()).filter(|&f| !self.facets[f].removed).collect();
        largest.sort_by(|a, b| size(b).total_cmp(&size(a)));
        let mut next = Vec::new();
        for face in largest {
            if faces[face].is_none() {
                faces[face] = Some(face);
                next.push(face);
            }
            while let Some(facet) = next.pop() {
                for other in self.facets[facet].neighbours {
                    if faces[other].is_none() && self.flat(other, face) {
                        faces[other] = Some(face);
                        next.push(other);
                    }
                }
            }
        }
        let mut edges = vec![0; self.points.len()];
        for (facet, face) in self.facets.iter().zip(&faces).filter(|(f, _)| !f.removed) {
            for (from, other) in facet.corners.into_iter().zip(facet.neighbours) {
                // The other facet counts the other end.
                edges[from] += usize::from(faces[other] != *face);
            }
        }
        std::iter::zip(self.points, edges).filter(|(_, edges)| *edges > 2).map(|(p, _)| *p).collect()
    }

    /// `qh_test_appendmerge()`: whether the centre of `facet` is not clearly below `face`.
    fn flat(&self, facet: usize, face: usize) -> bool {
        let above = self.facets[facet].corners.map(|corner| self.above(face, corner));
        above.iter().sum::<f64>() / 3. > -2. * self.roundoff * length(self.facets[face].normal)
    }
}

fn minus(a: Vertex, b: Vertex) -> [f64; 3] {
    std::array::from_fn(|i| f64::from(a[i]) - f64::from(b[i]))
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn length(v: [f64; 3]) -> f64 {
    dot(v, v).sqrt()
}

/// The cross product, and with sums of magnitudes in place of differences.
fn cross(a: [f64; 3], b: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let terms: [_; 3] = std::array::from_fn(|i| {
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        (a[j] * b[k], a[k] * b[j])
    });
    (terms.map(|(plus, minus)| plus - minus), terms.map(|(plus, minus)| plus.abs() + minus.abs()))
}

/// Whether the last point is above the others, which are counter-clockwise if seen from above.
/// Exact: a product of three floats fits in two doubles, and their sum is kept in parts that do
/// not overlap (Shewchuk's `GROW-EXPANSION`).
fn side([a, b, c, d]: [Vertex; 4]) -> Ordering {
    let mut sum: Vec<f64> = Vec::with_capacity(48);
    let mut add = |value: f64| {
        let mut carry = value;
        sum.retain_mut(|part| {
            let total = carry + *part;
            let rounded = total - carry;
            *part = (carry - (total - rounded)) + (*part - rounded);
            carry = total;
            *part != 0.
        });
        if carry != 0. {
            sum.push(carry);
        }
    };
    let mut determinant = |sign: f64, a: Vertex, b: Vertex, c: Vertex| {
        for (i, x) in a.into_iter().enumerate() {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            for (sign, y, z) in [(sign, b[j], c[k]), (-sign, b[k], c[j])] {
                let area = sign * f64::from(x) * f64::from(y);
                let volume = area * f64::from(z);
                add(area.mul_add(f64::from(z), -volume));
                add(volume);
            }
        }
    };
    determinant(1., b, c, d);
    determinant(-1., a, c, d);
    determinant(1., a, b, d);
    determinant(-1., a, b, c);
    sum.last().map_or(Ordering::Equal, |part| part.total_cmp(&0.))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOX: [Vertex; 8] = [
        [0., 0., 0.], [9., 0., 0.], [9., 7., 0.], [0., 7., 0.],
        [0., 0., 5.], [9., 0., 5.], [9., 7., 5.], [0., 7., 5.],
    ];

    fn sorted(mut points: Vec<Vertex>) -> Vec<Vertex> {
        points.sort_by(|a, b| a.partial_cmp(b).unwrap());
        points
    }

    #[test]
    fn corners_are_where_three_faces_meet() {
        // Inside, in a face and in an edge.
        let flat = [[3., 2., 1.], [4., 3., 5.], [9., 3., 5.]];
        assert_eq!(sorted(corners(&[&BOX[..], &flat].concat())), sorted(BOX.to_vec()));
        // More than rounding.
        let tip = [4., 3., 5.000001];
        assert_eq!(corners(&[&BOX[..], &[tip]].concat()).len(), 9);
    }

    /// Two points in an edge span a triangle without a width, which is flat with both faces.
    #[test]
    fn rounding_of_a_turned_part_is_no_corner() {
        let mut turned = BOX;
        for (corner, noise) in [(0, 2e-15), (1, 6.0000002e-15), (5, 4e-15)] {
            turned[corner][1] = noise;
        }
        let edge = [[5., 6.0000002e-15, 5.], [3., 2e-15, 5.]];
        assert_eq!(sorted(corners(&[&turned[..], &edge].concat())), sorted(turned.to_vec()));
    }

    #[test]
    fn a_flat_or_infinite_part_has_no_corners() {
        assert!(corners(&BOX[..4]).is_empty());
        assert!(corners(&[BOX[0]; 5]).is_empty());
        assert!(corners(&[]).is_empty());
        for wrong in [f32::NAN, f32::INFINITY] {
            assert!(corners(&[&BOX[..], &[[wrong, 1., 1.]]].concat()).is_empty());
        }
    }

    #[test]
    fn sides_are_exact() {
        let plane = [[0.1, 0.2, 0.3], [0.7, 0.2, 0.3], [0.1, 0.9, 0.3]];
        let side_of = |z: f32| side([plane[0], plane[1], plane[2], [40., 50., z]]);
        assert_eq!(side_of(0.3), Ordering::Equal);
        assert_eq!(side_of(0.3f32.next_up()), Ordering::Greater);
        assert_eq!(side_of(0.3f32.next_down()), Ordering::Less);
        // Products far apart in size.
        assert_eq!(side([BOX[0], BOX[1], BOX[2], [9., 9., 1e-30]]), Ordering::Greater);
    }
}

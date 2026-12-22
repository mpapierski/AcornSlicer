// SPDX-License-Identifier: AGPL-3.0-only
//! Nearest line of a set: Bambu Studio v02.09.02.62, src/libslic3r/AABBTreeIndirect.hpp and
//! AABBTreeLines.hpp (Prusa Research, Bambu Lab, Alec Jacobson's libigl and contributors). The
//! shape of the tree decides which of equally close lines is found.
use clipper6::point::{EPSILON, Vec2d, cross2};
use clipper6::sort::std_sort;
use clipper6::{BoundingBox, Line, Point, Polygon};

#[derive(Clone, Copy)]
struct Box2 {
    min: Vec2d,
    max: Vec2d,
}

impl Box2 {
    fn of([a, b]: [Vec2d; 2]) -> Self {
        let min = Vec2d::new(a.x.min(b.x), a.y.min(b.y));
        Self { min, max: Vec2d::new(a.x.max(b.x), a.y.max(b.y)) }
    }

    fn merge(self, b: Self) -> Self {
        let min = Vec2d::new(self.min.x.min(b.min.x), self.min.y.min(b.min.y));
        Self { min, max: Vec2d::new(self.max.x.max(b.max.x), self.max.y.max(b.max.y)) }
    }

    fn intersects(&self, b: &Self) -> bool {
        self.min.x <= b.max.x
            && self.min.y <= b.max.y
            && b.min.x <= self.max.x
            && b.min.y <= self.max.y
    }

    fn contains(&self, p: Vec2d) -> bool {
        (self.min.x..=self.max.x).contains(&p.x) && (self.min.y..=self.max.y).contains(&p.y)
    }

    fn squared_distance(&self, p: Vec2d) -> f64 {
        let outside = |min: f64, max: f64, v: f64| {
            if min > v {
                min - v
            } else if v > max {
                v - max
            } else {
                0.
            }
        };
        let x = outside(self.min.x, self.max.x, p.x);
        let y = outside(self.min.y, self.max.y, p.y);
        y.mul_add(y, x * x)
    }
}

#[derive(Clone, Copy)]
struct Item {
    line: usize,
    bounds: Box2,
    centroid: [f64; 2],
}

/// Closest line to a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub squared_distance: f64,
    pub line: usize,
    pub point: Vec2d,
}

pub struct LineTree {
    lines: Vec<[Vec2d; 2]>,
    /// Children of the node `i` are `2 i + 1` and `2 i + 2`. A leaf has the index of a line.
    nodes: Vec<Option<(Option<usize>, Box2)>>,
}

impl LineTree {
    pub fn new(lines: Vec<[Vec2d; 2]>) -> Self {
        let item = |(line, &[a, b]): (usize, &[Vec2d; 2])| {
            let centroid = (a + b) * 0.5;
            Item { line, bounds: Box2::of([a, b]), centroid: [centroid.x, centroid.y] }
        };
        let items = lines.iter().enumerate().map(item).collect();
        Self::over(lines, items)
    }

    fn over(lines: Vec<[Vec2d; 2]>, mut items: Vec<Item>) -> Self {
        let mut tree = Self { lines, nodes: Vec::new() };
        if !items.is_empty() {
            tree.nodes = vec![None; items.len().next_power_of_two() * 2 - 1];
            tree.build(&mut items, 0);
        }
        tree
    }

    /// The outlines of polygons.
    pub fn of_polygons(polygons: &[Polygon]) -> Self {
        let lines = polygons.iter().flat_map(Polygon::lines);
        Self::new(lines.map(|l| [l.a, l.b].map(Point::cast)).collect())
    }

    /// `intersections_with_line()`: whether a line crosses or touches any other.
    pub fn is_crossed_by(&self, line: &Line) -> bool {
        let ends = [line.a, line.b].map(Point::cast);
        !self.nodes.is_empty() && self.crossed(0, ends, &Box2::of(ends))
    }

    fn crossed(&self, node: usize, line: [Vec2d; 2], bounds: &Box2) -> bool {
        if let Some((Some(other), _)) = self.nodes[node] {
            return cross(line, self.lines[other]);
        }
        [node * 2 + 1, node * 2 + 2].into_iter().any(|child| {
            let (_, b) = self.nodes[child].expect("a node of the tree");
            b.intersects(bounds) && self.crossed(child, line, bounds)
        })
    }

    fn build(&mut self, items: &mut [Item], node: usize) {
        if let [item] = items {
            self.nodes[node] = Some((Some(item.line), item.bounds));
            return;
        }
        let bounds = items.iter().map(|i| i.bounds).reduce(Box2::merge).expect("not empty");
        let size = bounds.max - bounds.min;
        let dimension = usize::from(size.y > size.x);
        let center = (items.len() - 1) / 2;
        partition(items, dimension, center);
        self.nodes[node] = Some((None, bounds));
        let (left, right) = items.split_at_mut(center + 1);
        self.build(left, node * 2 + 1);
        self.build(right, node * 2 + 2);
    }

    pub fn closest(&self, point: Vec2d) -> Option<Hit> {
        let none = Hit { squared_distance: f64::INFINITY, line: usize::MAX, point };
        (!self.nodes.is_empty()).then(|| self.search(0, point, none))
    }

    fn search(&self, node: usize, point: Vec2d, best: Hit) -> Hit {
        let better = |a: Hit, b: Hit| if b.squared_distance < a.squared_distance { b } else { a };
        let bounds = |node: usize| self.nodes[node].expect("a node of the tree").1;
        if let Some((Some(line), _)) = self.nodes[node] {
            let (squared_distance, point) = nearest(self.lines[line], point);
            return better(best, Hit { squared_distance, line, point });
        }
        let children = [node * 2 + 1, node * 2 + 2];
        let mut best = best;
        let mut looked = [false; 2];
        for i in 0..2 {
            if bounds(children[i]).contains(point) {
                best = better(best, self.search(children[i], point, best));
                looked[i] = true;
            }
        }
        let distance = children.map(|c| bounds(c).squared_distance(point));
        let order = if distance[0] < distance[1] { [0, 1] } else { [1, 0] };
        for i in order {
            if !looked[i] && distance[i] < best.squared_distance {
                best = better(best, self.search(children[i], point, best));
            }
        }
        best
    }
}

/// A tree over lines in whole units, whose centroids are rounded towards zero.
pub struct UnitLineTree {
    lines: Vec<Line>,
    tree: LineTree,
}

impl UnitLineTree {
    pub fn new(lines: Vec<Line>) -> Self {
        let ends: Vec<_> = lines.iter().map(|l| [l.a, l.b].map(Point::cast)).collect();
        let item = |(line, &[a, b]): (usize, &[Vec2d; 2])| {
            let centroid = (a + b) * 0.5;
            let centroid = [centroid.x.trunc(), centroid.y.trunc()];
            Item { line, bounds: Box2::of([a, b]), centroid }
        };
        let items = ends.iter().enumerate().map(item).collect();
        Self { lines, tree: LineTree::over(ends, items) }
    }

    pub fn line(&self, index: usize) -> &Line {
        &self.lines[index]
    }

    pub fn closest(&self, point: Point) -> Option<usize> {
        self.tree.closest(point.cast()).map(|hit| hit.line)
    }

    fn node(&self, node: usize) -> (Option<usize>, Box2) {
        self.tree.nodes[node].expect("a node of the tree")
    }

    /// `intersections_with_line<true>()`: where `line` crosses others, from its start.
    pub fn crossings(&self, line: &Line) -> Vec<Point> {
        let mut found = Vec::new();
        if !self.lines.is_empty() {
            self.collect(0, line, &Box2::of([line.a, line.b].map(Point::cast)), &mut found);
        }
        let distance = |&p: &Point| ((p - line.a).cast().squared_norm(), p);
        let mut found: Vec<_> = found.iter().map(distance).collect();
        std_sort(&mut found, |a, b| a.0 < b.0);
        found.into_iter().map(|(_, p)| p).collect()
    }

    fn collect(&self, node: usize, line: &Line, bounds: &Box2, found: &mut Vec<Point>) {
        if let (Some(other), _) = self.node(node) {
            found.extend(line.intersection(&self.lines[other]));
            return;
        }
        for child in [node * 2 + 1, node * 2 + 2] {
            if self.node(child).1.intersects(bounds) {
                self.collect(child, line, bounds, found);
            }
        }
    }

    /// `outside()`: whether the point is outside closed outlines; None on an outline.
    pub fn is_outside(&self, point: Point) -> Option<bool> {
        if self.lines.is_empty() {
            return Some(true);
        }
        let point = point.cast();
        for axis in [0, 1] {
            let [above, below] = self.hits(0, [point.x, point.y], axis)?.map(|n| n % 2 == 1);
            if above == below {
                return Some(!above);
            }
        }
        None
    }

    /// Lines before and after the point along an axis; None if it is on one of them.
    fn hits(&self, node: usize, point: [f64; 2], axis: usize) -> Option<[usize; 2]> {
        let other = 1 - axis;
        if let (Some(line), _) = self.node(node) {
            let [a, b] = self.tree.lines[line].map(|p| [p.x, p.y]);
            if point[other] < a[other].min(b[other]) || point[other] >= a[other].max(b[other]) {
                return Some([0, 0]);
            }
            let before = Some([1, 0]);
            let after = Some([0, 1]);
            if point[axis] > a[axis].max(b[axis]) {
                return before;
            }
            if point[axis] < a[axis].min(b[axis]) {
                return after;
            }
            let t = (point[other] - a[other]) / (b[other] - a[other]);
            let crossing = t.mul_add(b[axis] - a[axis], a[axis]);
            return if point[axis] > crossing {
                before
            } else if point[axis] < crossing {
                after
            } else {
                None
            };
        }
        let mut hits = [0; 2];
        for child in [node * 2 + 1, node * 2 + 2] {
            let Box2 { min, max } = self.node(child).1;
            let (min, max) = ([min.x, min.y][other], [max.x, max.y][other]);
            if (min..=max).contains(&point[other]) {
                let [before, after] = self.hits(child, point, axis)?;
                hits = [hits[0] + before, hits[1] + after];
            }
        }
        Some(hits)
    }
}

/// In which order the tree over boxes visits those that contain a point:
/// `build_aabb_tree_over_expolygons()` and `traverse()`.
pub fn visiting_order(boxes: &[BoundingBox]) -> Vec<usize> {
    fn arrange(items: &mut [Item]) {
        if items.len() > 1 {
            let bounds = items.iter().map(|i| i.bounds).reduce(Box2::merge).expect("not empty");
            let size = bounds.max - bounds.min;
            let center = (items.len() - 1) / 2;
            partition(items, usize::from(size.y > size.x), center);
            let (left, right) = items.split_at_mut(center + 1);
            arrange(left);
            arrange(right);
        }
    }
    let item = |(line, b): (usize, &BoundingBox)| {
        let middle = |a: i32, b: i32| ((i64::from(a) + i64::from(b)) / 2) as f64;
        let centroid = [middle(b.min.x, b.max.x), middle(b.min.y, b.max.y)];
        Item { line, bounds: Box2 { min: b.min.cast(), max: b.max.cast() }, centroid }
    };
    let mut items: Vec<_> = boxes.iter().enumerate().map(item).collect();
    arrange(&mut items);
    items.into_iter().map(|item| item.line).collect()
}

/// `line_alg::intersection()`
fn cross([a, b]: [Vec2d; 2], [c, d]: [Vec2d; 2]) -> bool {
    let (v1, v2) = (b - a, d - c);
    let across = cross2(v1, v2);
    let apart = a - c;
    across.abs() >= EPSILON && {
        let within = |v: f64| (0. ..=1.).contains(&(v / across));
        within(cross2(v2, apart)) && within(cross2(v1, apart))
    }
}

/// `line_alg::distance_to_squared()` with the closest point.
fn nearest([a, b]: [Vec2d; 2], point: Vec2d) -> (f64, Vec2d) {
    let v = b - a;
    let va = point - a;
    let l2 = v.squared_norm();
    if l2 == 0. {
        return (va.squared_norm(), a);
    }
    let t = va.dot(v) / l2;
    if t <= 0. {
        (va.squared_norm(), a)
    } else if t >= 1. {
        ((point - b).squared_norm(), b)
    } else {
        ((v * t - va).squared_norm(), a + v * t)
    }
}

/// `partition_input()`: quickselect of the item `k` by its centroid.
fn partition(items: &mut [Item], dimension: usize, k: usize) {
    let (mut left, mut right) = (0, items.len() - 1);
    while left < right {
        let center = usize::midpoint(left, right);
        for (a, b) in [(left, center), (left, right), (center, right)] {
            if items[a].centroid[dimension] > items[b].centroid[dimension] {
                items.swap(a, b);
            }
        }
        let pivot = items[center].centroid[dimension];
        if right <= left + 2 {
            break;
        }
        let (mut i, mut j) = (left, right - 1);
        items.swap(center, j);
        loop {
            i += 1;
            while items[i].centroid[dimension] < pivot {
                i += 1;
            }
            j -= 1;
            while items[j].centroid[dimension] > pivot && i < j {
                j -= 1;
            }
            if i >= j {
                break;
            }
            items.swap(i, j);
        }
        items.swap(i, right - 1);
        match k.cmp(&i) {
            std::cmp::Ordering::Less => right = i - 1,
            std::cmp::Ordering::Equal => break,
            std::cmp::Ordering::Greater => left = i + 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_finds_what_a_full_scan_finds() {
        let mut state = 1_u64;
        let mut random = || {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            f64::from((state >> 40) as u32 % 1000)
        };
        let mut point = || Vec2d::new(random(), random());
        let lines: Vec<_> = (0..500).map(|_| [point(), point()]).collect();
        let tree = LineTree::new(lines.clone());
        for _ in 0..500 {
            let p = point();
            let scan = lines.iter().map(|&l| nearest(l, p).0).fold(f64::MAX, f64::min);
            assert_eq!(tree.closest(p).unwrap().squared_distance, scan);
        }
        assert_eq!(LineTree::new(vec![]).closest(point()), None);
    }
}

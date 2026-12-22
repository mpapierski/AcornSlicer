// SPDX-License-Identifier: AGPL-3.0-only
//! Vertical lines across an area and how the outline links their ends: the first half of
//! Bambu Studio v02.09.02.62, src/libslic3r/Fill/FillRectilinear.cpp (Prusa Research, Bambu
//! Lab and contributors). `SegmentIntersection` is `Crossing`, `SegmentedIntersectionLine`
//! is `Column` and `ExPolygonWithOffset` is `Outlines`. Links have no length limit, because
//! `Layer::make_fills()` computes it from a spacing that is still zero.
use clipper6::ex_polygon::{self, remove_sticks_ex};
use clipper6::multi_point::{remove_duplicate_points, rotate};
use clipper6::polygon::{remove_small, remove_sticks_all};
use clipper6::sort::std_sort;
use clipper6::{
    BoundingBox, DEFAULT_MITER_LIMIT, ExPolygon, JoinType, Point, Polygon, Polygons, SCALED_EPSILON,
    offset_with,
};

/// The area could not be scanned: `InfillFailedException`.
#[derive(Debug)]
pub struct Failed;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    OuterLow,
    OuterHigh,
    InnerLow,
    InnerHigh,
}

/// Where the outline goes on from a crossing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// To the column on the left or on the right.
    Across,
    /// Back to the same column, further up or down.
    Up,
    Down,
    /// Nowhere: the crossing stands for a pinched outline.
    Phony,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Invalid,
    Valid,
    /// Not to be extruded.
    TooLong,
}

#[derive(Clone, Copy, Debug)]
pub struct Link {
    pub to: Option<usize>,
    pub way: Way,
    pub quality: Quality,
}

/// Index into `Crossing::links`: the outline runs from the left to the right column.
pub const LEFT: usize = 0;
pub const RIGHT: usize = 1;

#[derive(Clone, Copy, Debug)]
pub struct Crossing {
    pub contour: usize,
    /// The segment that ends at this point of the contour.
    pub segment: usize,
    pub y: i32,
    /// The crossing is a point of the contour.
    at_vertex: bool,
    pub kind: Kind,
    pub links: [Link; 2],
    /// The column was drawn from here up to the next crossing.
    pub used_up: bool,
    /// The outline to the right was drawn.
    pub used_right: bool,
}

impl Crossing {
    pub fn is_inner(&self) -> bool {
        matches!(self.kind, Kind::InnerLow | Kind::InnerHigh)
    }

    pub fn is_low(&self) -> bool {
        matches!(self.kind, Kind::OuterLow | Kind::InnerLow)
    }

    /// The crossing of the neighbouring column.
    pub fn across(&self, side: usize) -> Option<usize> {
        self.links[side].to.filter(|_| self.links[side].way == Way::Across)
    }

    /// The crossing on the same column that the outline leads to.
    pub fn along(&self, way: Way) -> Option<(usize, Quality)> {
        let link = self.links.iter().find(|l| l.way == way)?;
        link.to.map(|to| (to, link.quality))
    }

    pub fn valid_along(&self, way: Way) -> Option<usize> {
        self.along(way).filter(|&(_, quality)| quality == Quality::Valid).map(|(to, _)| to)
    }
}

#[derive(Clone, Debug)]
pub struct Column {
    pub x: i32,
    /// From the bottom to the top.
    pub crossings: Vec<Crossing>,
}

impl Column {
    pub fn point(&self, crossing: usize) -> Point {
        Point { x: self.x, y: self.crossings[crossing].y }
    }
}

/// The area, turned so that the lines are vertical, with the outline that ends the lines and
/// the one that connects them.
pub struct Outlines {
    pub area: ExPolygon,
    contours: Polygons,
    outer: usize,
}

impl Outlines {
    pub fn new(area: &ExPolygon, angle: f32, outer: f32, inner: f32) -> Self {
        let [outer, inner] = [outer, inner].map(|offset| offset as i32);
        let mut area = area.clone();
        if angle != 0. {
            rotate(&mut area.contour.points, f64::from(angle));
            area.holes.iter_mut().for_each(|h| rotate(&mut h.points, f64::from(angle)));
        }
        remove_sticks_ex(&mut area);
        let grow = |src: &Polygons, delta: f32| {
            offset_with(src, delta, JoinType::Miter, DEFAULT_MITER_LIMIT)
        };
        let mut ends = if outer == 0 {
            ex_polygon::to_polygons(std::slice::from_ref(&area))
        } else {
            offset_with(&area, outer as f32, JoinType::Miter, DEFAULT_MITER_LIMIT)
        };
        let mut connections =
            if inner < 0 { grow(&ends, -((outer - inner) as f32)) } else { Polygons::new() };
        let smallest = 0.01 * f64::from(inner) * f64::from(inner);
        for polygons in [&mut ends, &mut connections] {
            remove_small(polygons, smallest);
            remove_sticks_all(polygons);
        }
        let outer = ends.len();
        ends.append(&mut connections);
        ends.iter_mut().for_each(|p| _ = remove_duplicate_points(&mut p.points));
        Self { area, contours: ends, outer }
    }

    /// The contours that end the lines, and those that connect them.
    pub fn contours(&self) -> &Polygons {
        &self.contours
    }

    pub fn rotated(&self, angle: f32) -> Self {
        let turned = |polygon: &Polygon| {
            let mut polygon = polygon.clone();
            rotate(&mut polygon.points, f64::from(angle));
            polygon
        };
        let holes = self.area.holes.iter().map(turned).collect();
        Self {
            area: ExPolygon { contour: turned(&self.area.contour), holes },
            contours: self.contours.iter().map(turned).collect(),
            outer: self.outer,
        }
    }

    /// Whether not a single line fits.
    pub fn is_empty(&self) -> bool {
        self.contours.len() == self.outer
    }

    pub fn bounding_box(&self) -> BoundingBox {
        self.area.contour.bounding_box()
    }

    /// `segment_length()`: along the contour from a point of `segment` to one of `other`.
    fn length(&self, contour: usize, [from, to]: [(usize, Point); 2]) -> f64 {
        let points = &self.contours[contour].points;
        let mut length = 0.;
        let mut last = from.1;
        let mut add = |p: Point| {
            length += (last - p).cast().norm();
            last = p;
        };
        if from.0 <= to.0 {
            points[from.0..to.0].iter().copied().for_each(&mut add);
        } else {
            points[from.0..].iter().chain(&points[..to.0]).copied().for_each(&mut add);
        }
        add(to.1);
        length
    }

    /// `measure_perimeter_horizontal_segment_length()`: from crossing `a` of the column
    /// `left` to crossing `b` of the next one.
    pub fn length_across(&self, columns: &[Column], left: usize, a: usize, b: usize) -> f64 {
        let end = |column: usize, i: usize| {
            let column = &columns[column];
            (column.crossings[i].segment, column.point(i))
        };
        let crossing = &columns[left].crossings[a];
        let mut ends = [end(left, a), end(left + 1, b)];
        if !crossing.is_low() {
            ends.reverse();
        }
        self.length(crossing.contour, ends)
    }

    /// Appends the contour from one crossing to another, without the first point.
    pub fn trace(&self, out: &mut Vec<Point>, from: &Crossing, to: &Crossing, x: i32, forward: bool) {
        let points = &self.contours[from.contour].points;
        let (a, b) = (from.segment, to.segment);
        match (forward, a.cmp(&b)) {
            (true, std::cmp::Ordering::Equal) => {}
            (true, std::cmp::Ordering::Less) => out.extend(&points[a..b]),
            (true, std::cmp::Ordering::Greater) => {
                out.extend(&points[a..]);
                out.extend(&points[..b]);
            }
            (false, std::cmp::Ordering::Less) => {
                out.extend(points[..a].iter().rev());
                out.extend(points[b..].iter().rev());
            }
            (false, _) => out.extend(points[b..a].iter().rev()),
        }
        out.push(Point { x, y: to.y });
    }

    /// `emit_perimeter_prev_next_segment()`: to the column on the given side.
    pub fn trace_across(&self, out: &mut Vec<Point>, columns: &[Column], [column, from, to]: [usize; 3], side: usize) {
        let other = &columns[if side == RIGHT { column + 1 } else { column - 1 }];
        let from = &columns[column].crossings[from];
        let forward = from.is_low() == (side == RIGHT);
        self.trace(out, from, &other.crossings[to], other.x, forward);
    }
}

/// `SegmentIntersection::pos()`: the quotient of `p / q`, rounded.
fn rounded(p: i64, q: i64) -> i32 {
    let half = q >> 1;
    ((if p < 0 { p - half } else { p + half }) / q) as i32
}

/// `slice_region_by_vertical_lines()`: `count` columns from `x0` on.
pub fn scan(outlines: &Outlines, count: usize, x0: i32, spacing: i32) -> Result<Vec<Column>, Failed> {
    let column = |i: usize| Column { x: x0 + i as i32 * spacing, crossings: Vec::new() };
    let mut columns: Vec<_> = (0..count).map(column).collect();
    let none = Link { to: None, way: Way::Across, quality: Quality::Valid };
    for (contour, polygon) in outlines.contours.iter().enumerate() {
        let points = &polygon.points;
        let len = points.len();
        if len < 2 {
            continue;
        }
        for segment in 0..len {
            let before = if segment == 0 { len - 1 } else { segment - 1 };
            let (p1, p2) = (points[before], points[segment]);
            let (l, r) = (p1.x.min(p2.x), p1.x.max(p2.x));
            let mut first = (l - x0) / spacing;
            while first * spacing + x0 < l {
                first += 1;
            }
            let mut last = (r - x0 + spacing) / spacing;
            while last * spacing + x0 > r {
                last -= 1;
            }
            for i in first.max(0)..=last.min(count as i32 - 1) {
                let column = &mut columns[i as usize];
                let x = column.x;
                let one_side = |a: Point, at: Point, b: Point| {
                    i64::from(a.x.wrapping_sub(at.x)) * i64::from(b.x.wrapping_sub(at.x)) > 0
                };
                let vertex = if p1.x == x {
                    // Vertical segments, and points that touch the line from one side.
                    let p0 = points[if before == 0 { len - 1 } else { before - 1 }];
                    if p2.x == x || one_side(p0, p1, p2) {
                        continue;
                    }
                    Some(p1.y)
                } else if p2.x == x {
                    let p3 = points[if segment + 1 == len { 0 } else { segment + 1 }];
                    if one_side(p3, p2, p1) {
                        continue;
                    }
                    Some(p2.y)
                } else {
                    None
                };
                let y = vertex.unwrap_or_else(|| {
                    let sign = if p2.x > p1.x { 1 } else { -1 };
                    let q = i64::from(p2.x - p1.x) * sign;
                    let p = i64::from(x - p1.x) * sign * i64::from(p2.y - p1.y);
                    rounded(p + i64::from(p1.y) * q, q)
                });
                let kind = match (contour < outlines.outer, p2.x > p1.x) {
                    (true, true) => Kind::OuterLow,
                    (true, false) => Kind::OuterHigh,
                    (false, true) => Kind::InnerLow,
                    (false, false) => Kind::InnerHigh,
                };
                column.crossings.push(Crossing {
                    contour,
                    segment,
                    y,
                    at_vertex: vertex.is_some(),
                    kind,
                    links: [none; 2],
                    used_up: false,
                    used_right: false,
                });
            }
        }
    }
    for column in &mut columns {
        let crossings = &mut column.crossings;
        std_sort(crossings, |l, r| {
            if l.y == r.y && l.contour == r.contour { l.kind < r.kind } else { l.y < r.y }
        });
        pair_up(crossings);
        remove_repeated(crossings);
    }
    if columns.iter().all(|c| is_valid(&c.crossings)) { Ok(columns) } else { Err(Failed) }
}

/// `adjust_sort_for_segment_intersections()`: swaps crossings that lie closer than the
/// rounding error and are in an impossible order.
fn pair_up(crossings: &mut [Crossing]) {
    let mut stack: Vec<Kind> = Vec::new();
    let mut visited = vec![false; crossings.len()];
    // Studio clears the candidates only after a possible crossing.
    let mut candidates: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < crossings.len() {
        let kind = crossings[i].kind;
        let possible = match stack.last() {
            None => kind == Kind::OuterLow,
            Some(top) => match kind {
                Kind::OuterLow => false,
                Kind::OuterHigh => *top == Kind::OuterLow,
                Kind::InnerLow => matches!(top, Kind::OuterLow | Kind::InnerHigh),
                Kind::InnerHigh => *top == Kind::InnerLow,
            },
        };
        if possible {
            if crossings[i].is_low() {
                stack.push(kind);
            } else {
                stack.pop();
            }
            candidates.clear();
            i += 1;
            continue;
        }
        visited[i] = true;
        let near = |j: &usize| {
            !visited[*j] && f64::from((crossings[*j].y - crossings[i].y).abs()) < SCALED_EPSILON
        };
        candidates.extend((i + 1..crossings.len()).filter(near));
        if let Some(other) = candidates.iter().copied().find(|&j| !visited[j]) {
            visited[other] = true;
            crossings.swap(i, other);
        } else {
            i += 1;
        }
    }
}

/// Points of the contour on the line cross it twice; a part of the contour along the line
/// crosses it at both ends.
fn remove_repeated(crossings: &mut Vec<Crossing>) {
    let mut kept: Vec<Crossing> = Vec::with_capacity(crossings.len());
    for &crossing in crossings.iter() {
        if let Some(last) = kept.last_mut()
            && crossing.contour == last.contour
            && crossing.at_vertex
            && last.at_vertex
        {
            if crossing.y == last.y {
                continue;
            }
            if crossing.kind == last.kind {
                if !crossing.is_low() {
                    *last = crossing;
                }
                continue;
            }
        }
        kept.push(crossing);
    }
    *crossings = kept;
}

/// Whether every outer pair encloses inner pairs only.
fn is_valid(crossings: &[Crossing]) -> bool {
    let mut rest = crossings;
    while let [first, tail @ ..] = rest {
        let Some(end) = tail.iter().position(|c| !c.is_inner()) else { return false };
        let inside = &tail[..end];
        let paired = match inside {
            [] => true,
            [low, .., high] => low.kind == Kind::InnerLow && high.kind == Kind::InnerHigh,
            _ => false,
        };
        if first.kind != Kind::OuterLow || tail[end].kind != Kind::OuterHigh {
            return false;
        }
        if !paired || end % 2 != 0 {
            return false;
        }
        rest = &tail[end + 1..];
    }
    true
}

/// `connect_segment_intersections_by_contours()`: finds the crossing before and after each
/// one along its contour. `connect` allows lines to be joined along the contour.
pub fn link(outlines: &Outlines, columns: &mut [Column], connect: bool) {
    for i in 0..columns.len() {
        for j in 0..columns[i].crossings.len() {
            let links = links(outlines, columns, i, j, connect);
            columns[i].crossings[j].links = links;
        }
        // An invalid link is invalid from both of its ends.
        let crossings = &mut columns[i].crossings;
        for j in 0..crossings.len() {
            for side in [LEFT, RIGHT] {
                let Link { to, way, quality } = crossings[j].links[side];
                if let Some(to) = to
                    && matches!(way, Way::Up | Way::Down)
                    && quality == Quality::Invalid
                {
                    crossings[to].links[side].quality = Quality::Invalid;
                }
            }
        }
    }
}

fn links(outlines: &Outlines, columns: &[Column], i: usize, j: usize, connect: bool) -> [Link; 2] {
    let column = &columns[i].crossings;
    let this = &column[j];
    let len = outlines.contours[this.contour].points.len() as i64;
    // Segments from this crossing to another one: before it on the left, after it on the right.
    let distance = |other: &Crossing, side: usize| {
        let ahead = other.segment as i64 - this.segment as i64;
        let d = if (side == RIGHT) == this.is_low() { ahead } else { -ahead };
        if d < 0 { d + len } else { d }
    };
    let mut same = [false; 2];
    let mut links = [LEFT, RIGHT].map(|side| {
        let neighbor = if side == LEFT { i.checked_sub(1) } else { Some(i + 1) };
        let neighbor = neighbor.and_then(|n| columns.get(n));
        let mut best = (i64::from(i32::MAX), None);
        for (k, other) in neighbor.iter().flat_map(|n| n.crossings.iter().enumerate()) {
            if other.contour == this.contour && other.kind == this.kind {
                let d = distance(other, side);
                if d < best.0 {
                    best = (d, Some(k));
                }
            }
        }
        for (k, other) in column.iter().enumerate() {
            if k != j && other.contour == this.contour && other.kind != this.kind {
                let d = distance(other, side);
                if d < best.0 {
                    best = (d, Some(k));
                    same[side] = true;
                }
            }
        }
        let to = best.1;
        let way = match to {
            Some(k) if same[side] => if k < j { Way::Down } else { Way::Up },
            _ => Way::Across,
        };
        // An outline along the column may only skip outer crossings.
        let skips_inner = |k: usize| column[j.min(k) + 1..j.max(k)].iter().any(Crossing::is_inner);
        let quality = match to {
            Some(k) if same[side] && skips_inner(k) => Quality::Invalid,
            _ => Quality::Valid,
        };
        Link { to, way, quality }
    });
    if same == [true; 2] && links[LEFT].way == links[RIGHT].way {
        links.iter_mut().for_each(|l| l.quality = Quality::Invalid);
    }
    if !connect {
        for link in links.iter_mut().filter(|l| l.quality == Quality::Valid) {
            link.quality = Quality::TooLong;
        }
    }
    links
}

/// `pinch_contours_insert_phony_outer_intersections()`: where the outer outline squeezes the
/// inner one into two loops on one column, the column ends and starts again in between.
pub fn split_pinched(columns: &mut [Column]) {
    for i in 1..columns.len() {
        let crossings = &columns[i].crossings;
        let pinched = |&j: &usize| {
            crossings[j].kind == Kind::InnerHigh
                && crossings[j + 1].kind == Kind::InnerLow
                && {
                    let up = crossings[j].along(Way::Up).map_or(-1, |(to, _)| to as i64);
                    let down = crossings[j + 1].along(Way::Down).map_or(-1, |(to, _)| to as i64);
                    down + 1 != up
                }
        };
        let after: Vec<_> = (1..crossings.len().max(1) - 1).filter(pinched).collect();
        if after.is_empty() {
            continue;
        }
        let nowhere = Link { to: None, way: Way::Phony, quality: Quality::Invalid };
        let phony = |kind, y| Crossing {
            contour: usize::MAX,
            segment: usize::MAX,
            y,
            at_vertex: true,
            kind,
            links: [nowhere; 2],
            used_up: false,
            used_right: false,
        };
        let mut split = Vec::with_capacity(crossings.len() + 2 * after.len());
        let mut moved = Vec::with_capacity(crossings.len());
        for (j, &crossing) in crossings.iter().enumerate() {
            moved.push(split.len());
            split.push(crossing);
            if after.contains(&j) {
                let y = (crossing.y + crossings[j + 1].y) / 2;
                split.extend([Kind::OuterHigh, Kind::OuterLow].map(|kind| phony(kind, y)));
            }
        }
        columns[i].crossings = split;
        let follow = |crossing: &mut Crossing, side: usize, ways: &[Way]| {
            let link = &mut crossing.links[side];
            if ways.contains(&link.way) {
                link.to = link.to.map(|to| moved[to]);
            }
        };
        for crossing in &mut columns[i].crossings {
            [LEFT, RIGHT].iter().for_each(|&s| follow(crossing, s, &[Way::Up, Way::Down]));
        }
        for crossing in &mut columns[i - 1].crossings {
            follow(crossing, RIGHT, &[Way::Across]);
        }
        for crossing in columns.get_mut(i + 1).iter_mut().flat_map(|c| &mut c.crossings) {
            follow(crossing, LEFT, &[Way::Across]);
        }
    }
}

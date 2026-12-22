// SPDX-License-Identifier: AGPL-3.0-only
//! Areas that grow into the areas next to them: Bambu Studio v02.09.02.62,
//! src/libslic3r/RegionExpansion.{hpp,cpp} (Prusa Research, Bambu Lab and contributors).
use crate::aabb_lines::visiting_order;
use crate::clip2::{Clipper, Fill, Operation, P, offset_square};
use crate::scale;
use clipper6::sort::std_sort;
use clipper6::{
    BoundingBox, CLIPPER_OFFSET_SHORTEST_EDGE_FACTOR, ClipType, ClipperOffset, EndType, ExPolygon,
    ExPolygons, JoinType, Paths, Point, PolyFillType, PolyType, Polygon, Polygons, SCALED_EPSILON,
    clip_clipper_polygons_with_subject_bbox, union_ex, union_safety_offset_ex,
};

/// `RegionExpansionParameters`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parameters {
    tiny_expansion: f32,
    /// Each wave.
    step: f32,
    /// Waves after the first one.
    other_steps: usize,
    max_inflation: f32,
}

impl Parameters {
    /// At most `max_steps` waves, about `step` each, that reach `full` in total.
    pub fn new(full: f32, step: f32, max_steps: usize) -> Self {
        let mut tiny = (0.25 * full).min(0.05_f32 / 1e-5_f32);
        let mut steps = (((full - tiny) / step).ceil() as usize).min(max_steps);
        let mut each = (full - tiny) / steps as f32;
        let too_small = |each: f32, tiny: f32| 0.25 * f64::from(each) < f64::from(tiny);
        if steps > 1 && too_small(each, tiny) {
            steps = ((f64::from(full - tiny) / (4. * f64::from(tiny))).floor() as usize).max(1);
            each = (full - tiny) / steps as f32;
        }
        if too_small(each, tiny) || steps == 1 {
            tiny = 0.2 * full;
            each = 0.8 * full;
        }
        let reach = (steps as f32).mul_add(each, tiny);
        Self {
            tiny_expansion: tiny,
            step: each,
            other_steps: steps - 1,
            max_inflation: (f64::from(reach) * 1.1) as f32,
        }
    }
}

/// `WaveSeed`: a piece of the outline of a source that runs along a boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct Seed {
    pub source: usize,
    pub boundary: usize,
    pub path: Vec<Point>,
}

/// `RegionExpansionEx`: what a source gains in a boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct Expansion<T> {
    pub area: T,
    pub source: usize,
    pub boundary: usize,
}

/// `std::sort` of values that `std_sort` cannot copy.
pub fn sort_by<T>(items: &mut Vec<T>, less: impl Fn(&T, &T) -> bool) {
    let mut order: Vec<_> = (0..items.len()).collect();
    std_sort(&mut order, |&a, &b| less(&items[a], &items[b]));
    let mut taken: Vec<_> = std::mem::take(items).into_iter().map(Some).collect();
    items.extend(order.into_iter().filter_map(|i| taken[i].take()));
}

/// `zpoint64_lower()`.
fn key(p: P) -> (i64, i64, i64) {
    (p.x, p.y, p.z)
}

/// `merge_splits()`: joins the two pieces of a ring that was cut at its first point.
fn merge_splits(paths: &mut Vec<Vec<P>>, splits: &mut [(P, Option<usize>)]) {
    let mut i = 0;
    while i < paths.len() {
        let (Some(&front), Some(&back)) = (paths[i].first(), paths[i].last()) else {
            i += 1;
            continue;
        };
        if paths[i].len() < 2 || front == back {
            i += 1;
            continue;
        }
        let find = |p: P| {
            let at = splits.partition_point(|s| key(s.0) < key(p));
            splits.get(at).is_some_and(|s| s.0 == p).then_some(at)
        };
        let (at, from_front) = match find(front) {
            Some(at) => (Some(at), true),
            None => (find(back), false),
        };
        let Some(at) = at else {
            i += 1;
            continue;
        };
        let (point, other) = splits[at];
        let Some(other) = other else {
            splits[at].1 = Some(i);
            i += 1;
            continue;
        };
        // The last path takes the place of this one.
        let mut path = paths.swap_remove(i);
        let target = &mut paths[other];
        if target[0] == point {
            if from_front {
                target.reverse();
            } else {
                std::mem::swap(target, &mut path);
            }
        } else if !from_front {
            path.reverse();
        }
        target.append(&mut path);
    }
}

fn contours(ex: &ExPolygon) -> impl Iterator<Item = &Polygon> {
    std::iter::once(&ex.contour).chain(&ex.holes)
}

/// `sample_in_expolygons()`.
fn containing(expolygons: &[ExPolygon], sample: Point) -> Option<usize> {
    let inflated = |ex: &ExPolygon| ex.contour.bounding_box().inflated(SCALED_EPSILON.trunc());
    let boxes: Vec<_> = expolygons.iter().map(inflated).collect();
    let mut order = visiting_order(&boxes).into_iter();
    order.find(|&i| boxes[i].contains(sample) && expolygons[i].contains(sample, true))
}

/// `wave_seeds()`, sorted by boundary and source.
pub fn seeds(sources: &[ExPolygon], boundaries: &[ExPolygon], params: &Parameters) -> Vec<Seed> {
    if sources.is_empty() || boundaries.is_empty() {
        return Vec::new();
    }
    let mut clipper = Clipper::new(Operation::Intersection, Fill::NonZero);
    clipper.crossings = Some(Vec::new());
    let first_source = 1 + boundaries.len() as i64;
    for (z, boundary) in (1..).zip(boundaries) {
        for ring in contours(boundary) {
            clipper.add_clip(ring.points.iter().map(|&p| P::new(p, z)));
        }
    }
    let mut splits = Vec::new();
    for (z, source) in (first_source..).zip(sources) {
        for (i, ring) in contours(source).enumerate() {
            let ring: Vec<_> = ring.points.iter().map(|&p| P::new(p, z)).collect();
            let expansion = f64::from(params.tiny_expansion);
            for mut path in offset_square(&ring, if i == 0 { expansion } else { -expansion }) {
                path.push(path[0]);
                path.iter_mut().for_each(|p| p.z = z);
                splits.push((path[0], None));
                clipper.add_open_subject(path);
            }
        }
    }
    std_sort(&mut splits, |a, b| key(a.0) < key(b.0));
    let solution = clipper.execute();
    let mut paths = solution.closed;
    paths.extend(solution.open);
    merge_splits(&mut paths, &mut splits);

    let last_source = first_source + sources.len() as i64;
    let crossing = |p: P| {
        let [boundary, source] = solution.crossings[usize::try_from(-p.z - 1).ok()?];
        let valid = (1..first_source).contains(&boundary)
            && (first_source..last_source).contains(&source);
        valid.then_some([boundary - 1, source - first_source])
    };
    let mut out = Vec::new();
    for path in paths {
        let (front, back) = (path[0], path[path.len() - 1]);
        let ids = crossing(front).or_else(|| crossing(back)).or_else(|| {
            let boundary = containing(boundaries, front.point())?;
            Some([boundary as i64, front.z - first_source])
        });
        if let Some([boundary, source]) = ids.map(|ids| ids.map(|i| i as usize)) {
            out.push(Seed { source, boundary, path: path.into_iter().map(P::point).collect() });
        }
    }
    sort_by(&mut out, |a, b| (a.boundary, a.source) < (b.boundary, b.source));
    out
}

/// `wavefront_clip()`.
fn clip_wave(wave: &Paths, clip: &[Polygon]) -> Paths {
    let mut clipper = clipper6::Clipper::<Point>::new();
    clipper.add_paths(wave.iter().map(Vec::as_slice), PolyType::Subject, true);
    clipper.add_paths(clip.iter().map(|p| p.points.as_slice()), PolyType::Clip, true);
    let mut out = Paths::new();
    let positive = PolyFillType::Positive;
    clipper.execute(ClipType::Intersection, &mut out, positive, positive);
    out
}

/// `propagate_wave_from_boundary()`.
fn wave(seeds: &[Seed], boundary: &ExPolygon, params: &Parameters) -> Polygons {
    let arc = scale(0.1);
    let shortest = f64::from(params.step) * CLIPPER_OFFSET_SHORTEST_EDGE_FACTOR;
    let mut offsetter = ClipperOffset::new(2., arc, shortest);
    let mut offset = |path: &[Point], end_type, delta: f32| {
        offsetter.clear();
        offsetter.add_path(path, JoinType::Round, end_type);
        let mut out = Paths::new();
        offsetter.execute(&mut out, f64::from(delta));
        out
    };
    let mut extents = BoundingBox::default();
    seeds.iter().flat_map(|s| &s.path).for_each(|&p| extents.merge_point(p));
    let bounds = extents.inflated(f64::from(params.max_inflation));
    let clip = clip_clipper_polygons_with_subject_bbox(boundary, &bounds, false);
    let mut paths = Paths::new();
    for Seed { path, .. } in seeds {
        let is_ring = path.first() == path.last();
        let end_type = if is_ring { EndType::ClosedLine } else { EndType::OpenRound };
        paths.extend(offset(path, end_type, params.step));
    }
    let mut paths = clip_wave(&paths, &clip);
    for _ in 0..params.other_steps {
        let mut next = Paths::new();
        for path in &paths {
            let ccw = clipper6::clipper::orientation(path);
            let delta = if ccw { params.step } else { -params.step };
            let mut grown = offset(path, EndType::ClosedPolygon, delta);
            if !ccw {
                grown.iter_mut().for_each(|path| path.reverse());
            }
            next.extend(grown);
        }
        paths = clip_wave(&next, &clip);
    }
    paths.into_iter().map(Polygon::from).collect()
}

/// `propagate_waves()` from sorted seeds.
pub fn propagate(
    seeds: &[Seed],
    boundaries: &[ExPolygon],
    params: &Parameters,
) -> Vec<Expansion<Polygons>> {
    let same = |a: &Seed, b: &Seed| (a.boundary, a.source) == (b.boundary, b.source);
    let waves = seeds.chunk_by(same).map(|seeds| {
        let Seed { source, boundary, .. } = seeds[0];
        Expansion { area: wave(seeds, &boundaries[boundary], params), source, boundary }
    });
    waves.filter(|wave| !wave.area.is_empty()).collect()
}

/// `propagate_waves_ex()`.
pub fn propagate_ex(
    seeds: &[Seed],
    boundaries: &[ExPolygon],
    params: &Parameters,
) -> Vec<Expansion<ExPolygon>> {
    let mut out = Vec::new();
    for Expansion { mut area, source, boundary } in propagate(seeds, boundaries, params) {
        let areas = match &mut area[..] {
            [single] => vec![ExPolygon { contour: std::mem::take(single), holes: Vec::new() }],
            _ => union_ex(&area),
        };
        out.extend(areas.into_iter().map(|area| Expansion { area, source, boundary }));
    }
    out
}

/// `merge_expansions_into_expolygons()`.
pub fn merge(sources: ExPolygons, mut expanded: Vec<Expansion<Polygon>>) -> ExPolygons {
    sort_by(&mut expanded, |a, b| a.source < b.source);
    let mut expanded = expanded.into_iter().peekable();
    let mut out = Vec::new();
    for (i, source) in sources.into_iter().enumerate() {
        let mut parts = Vec::new();
        while let Some(expansion) = expanded.next_if(|e| e.source == i) {
            parts.push(expansion.area);
        }
        if parts.is_empty() {
            out.push(source);
            continue;
        }
        let sample = source.contour.points[0];
        parts.extend(contours(&source).cloned());
        let mut merged = union_safety_offset_ex(&parts);
        match merged.len() {
            0 => {}
            1 => out.append(&mut merged),
            _ => out.extend(containing(&merged, sample).map(|i| merged.swap_remove(i))),
        }
    }
    out
}

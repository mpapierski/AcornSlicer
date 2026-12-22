//! Boundary to the polygon backend. All public coordinates are integer µm.
//! Preserve winding, but normalize loop start and collection order so geometry
//! fingerprints don't depend on Clipper's traversal order.
mod fine;
mod median;
pub(crate) use median::select_median;
use clipper2_rust::{ClipType, Clipper64, ClipperOffset, EndType, FillRule, JoinType, Paths64, Point64};
pub(crate) use fine::{FinePolygons, FineRegions};
use pipeline::Result;

pub type Point = [i64; 2];
pub type Ring = Vec<Point>;
pub type Segment = [Point; 2];

pub(crate) fn cross(a: Point, b: Point, p: Point) -> i128 {
    i128::from(b[0] - a[0]) * i128::from(p[1] - a[1]) - i128::from(b[1] - a[1]) * i128::from(p[0] - a[0])
}

pub(crate) fn twice_area(ring: &[Point]) -> i128 {
    ring.windows(2).map(|p| cross(ring[0], p[0], p[1])).sum()
}

/// Projected area of normalized material with oppositely wound holes.
pub fn area_mm2(regions: &[Ring]) -> f64 {
    regions.iter().map(|r| twice_area(r)).sum::<i128>() as f64 / 2e6
}

fn paths(rings: &[Ring]) -> Paths64 {
    scaled_paths(rings, 1)
}

fn scaled_paths<'a>(rings: impl IntoIterator<Item = &'a Ring>, scale: i64) -> Paths64 {
    rings
        .into_iter()
        .map(|r| {
            r.iter()
                .map(|&[x, y]| Point64::new(x * scale, y * scale))
                .collect()
        })
        .collect()
}

fn canonical(paths: Paths64) -> Vec<Ring> {
    let mut rings: Vec<_> = paths
        .into_iter()
        .filter(|r| r.len() >= 3)
        .map(|p| {
            let mut r: Ring = p.into_iter().map(|p| [p.x, p.y]).collect();
            let start = r.iter().enumerate().min_by_key(|(_, p)| **p).unwrap().0;
            r.rotate_left(start);
            r
        })
        .collect();
    rings.sort_unstable();
    rings
}

pub fn normalize(input: &[Ring]) -> Result<Vec<Ring>> {
    Ok(canonical(positive_union(input)?))
}

/// Rings of our own stages. Their holes are oriented, so a clockwise ring
/// that no outer ring surrounds must not become material.
fn positive_union(input: &[Ring]) -> Result<Paths64> {
    union(input, FillRule::Positive)
}

/// Studio v02.09.02.62, TriangleMeshSlicer.cpp:1957 and 2168-2173. The
/// regular slicing mode unions the loops of a layer with `pftNonZero`. The
/// import turns the mesh as a whole, so a body can stay inside out, and its
/// clockwise loops are material too.
fn loop_union(loops: &[Ring]) -> Result<Paths64> {
    union(loops, FillRule::NonZero)
}

/// The material that the loops of one layer enclose. Outer rings come out
/// counter-clockwise whatever the direction of their loops.
pub(crate) fn loop_material(loops: &[Ring]) -> Result<Vec<Ring>> {
    Ok(canonical(loop_union(loops)?))
}

fn union(input: &[Ring], rule: FillRule) -> Result<Paths64> {
    if input.is_empty() {
        return Ok(vec![]);
    }
    let mut clip = Clipper64::new();
    clip.add_subject(&paths(input));
    let mut result = vec![];
    if !clip.execute(ClipType::Union, rule, &mut result, None) {
        return Err("Polygon union failed".into());
    }
    Ok(result)
}

// Clipper 6.2.9 BuildResult2 starts a clockwise hole with a flat
// minimum at its left vertex. Clipper2 opens one vertex later.
// A repeated minimum elsewhere does not change the selected edge.
fn restore_hole_start(contour: &mut [Point]) {
    let n = contour.len();
    let [x, y] = contour[n - 1];
    let [prev_x, prev_y] = contour[n - 2];
    if y == prev_y && x < prev_x && contour.iter().all(|p| p[1] >= y) && twice_area(contour) < 0 {
        contour.rotate_right(1);
    }
}

/// Restore the PolyTree opening where Studio reads ExPolygon contours
/// in order (bridge samples and post-gap infill simplification). Keep
/// the published masks canonical.
pub(crate) fn scan_expolygon_contours(input: &[Ring]) -> Result<Vec<Ring>> {
    let mut contours = scan_contours(input)?;
    for contour in &mut contours {
        restore_hole_start(contour);
    }
    Ok(contours)
}

/// Restore local sweep order without changing canonical cached regions.
pub(crate) fn scan_contours(input: &[Ring]) -> Result<Vec<Ring>> {
    Ok(positive_union(input)?
        .into_iter()
        .filter(|r| r.len() >= 3)
        .map(|p| p.into_iter().map(|p| [p.x, p.y]).collect())
        .collect())
}

/// Studio v02.09.02.62, TriangleMeshSlicer::make_expolygons. Keep
/// nanometres local to this offset pair. Rounding the intermediate contour
/// moves otherwise unchanged edges, especially on nearly parallel walls.
pub(crate) fn close_slices(material: Vec<Ring>, radius: i64) -> Result<Vec<Ring>> {
    if radius == 0 || material.is_empty() {
        return Ok(material);
    }
    offset_chain_nm(&material, &[radius * 1000, -radius * 1000])
}

/// Apply successive signed offsets before returning to the object grid.
/// Positive distances expand material, negative ones erode it.
pub(crate) fn offset_chain_nm(material: &[Ring], offsets_nm: &[i64]) -> Result<Vec<Ring>> {
    let mut work = scaled_paths(material, 1000);
    for &delta in offsets_nm {
        let mut offset = ClipperOffset::new(3., 0., false, false);
        offset.add_paths(&work, JoinType::Miter, EndType::Polygon);
        offset.execute(delta as f64, &mut work);
        if offset.error_code() != 0 {
            return Err("Polygon offset sequence failed".into());
        }
    }
    let rings: Vec<_> = work
        .into_iter()
        .map(|ring| {
            ring.into_iter()
                .map(|p| [p.x, p.y].map(|v| (v as f64 / 1000.).round() as i64))
                .collect()
        })
        .collect();
    normalize(&rings)
}

// ExPolygon::simplify_p and MultiPoint::_douglas_peucker. Keep a
// repeated first point for the initial split. Distances are to the
// segment, including when both ends are identical.
pub(crate) fn simplify_contour(r: &mut Ring, tolerance: f64) {
    let result = douglas_peucker(r, tolerance, true);
    if result.len() >= 3 && twice_area(&result).signum() == twice_area(r).signum() {
        *r = result;
    }
}

/// Studio uses the same segment-distance split for the straight parts
/// between fitted arcs. Those spans retain both endpoints.
pub(crate) fn douglas_peucker(r: &[Point], tolerance: f64, closed: bool) -> Ring {
    let mut result = Ring::with_capacity(r.len());
    visit_simplified(r, tolerance, closed, |i| result.push(r[i]));
    result
}

/// Report source indices so the same splits can be applied on a second
/// lattice without recovering point identity from rounded coordinates.
pub(crate) fn visit_simplified(
    r: &[Point],
    tolerance: f64,
    closed: bool,
    mut keep: impl FnMut(usize),
) {
    let n = r.len();
    if n < 3 {
        (0..n).for_each(keep);
        return;
    }
    let mut stack = vec![if closed { n } else { n - 1 }];
    let mut start = 0;
    while let Some(&end) = stack.last() {
        let a = r[start].map(|x| x as f64);
        let b = r[end % n].map(|x| x as f64);
        let mut d = tolerance.powi(2);
        let mut farthest = None;
        for (i, p) in r[start + 1..end].iter().enumerate() {
            let dd = distance2(p.map(|x| x as f64), a, b);
            if dd > d {
                farthest = Some(start + 1 + i);
                d = dd;
            }
        }
        if let Some(i) = farthest {
            stack.push(i);
        } else {
            keep(start);
            start = end;
            stack.pop();
        }
    }
    if !closed {
        keep(n - 1);
    }
}

/// Both inputs are normalized material with oppositely wound holes.
fn boolean(a: &[Ring], b: &[Ring], op: ClipType) -> Result<Vec<Ring>> {
    Ok(canonical(clip_paths(&paths(a), &paths(b), op)?))
}

fn clip_paths(a: &Paths64, b: &Paths64, op: ClipType) -> Result<Paths64> {
    let mut clip = Clipper64::new();
    clip.add_subject(a);
    clip.add_clip(b);
    let mut result = vec![];
    if !clip.execute(op, FillRule::Positive, &mut result, None) {
        return Err("Polygon clipping failed".into());
    }
    Ok(result)
}

/// Studio Fill.cpp expands a narrow region by SCALED_EPSILON (0.1 µm)
/// before intersecting it with the lower internal region. Keep this
/// sub-grid operation private and scale the lower mask once per layer.
pub(crate) struct BandContact(FinePolygons);

impl BandContact {
    pub(crate) fn from_grid(fine: &FineRegions) -> Self {
        Self(fine.polygons())
    }

    pub(crate) fn new(lower: &[Ring]) -> Self {
        Self(FinePolygons::new(lower))
    }

    pub(crate) fn touches(&self, part: &[Ring]) -> Result<bool> {
        if self.0.is_empty() || part.is_empty() {
            return Ok(false);
        }
        Ok(!FinePolygons::new(part)
            .safety()?
            .intersection(&self.0)?
            .is_empty())
    }
}

pub fn intersection(a: &[Ring], b: &[Ring]) -> Result<Vec<Ring>> {
    if a.is_empty() || b.is_empty() {
        return Ok(vec![]);
    }
    boolean(a, b, ClipType::Intersection)
}

pub fn difference(a: &[Ring], b: &[Ring]) -> Result<Vec<Ring>> {
    if a.is_empty() || b.is_empty() {
        return Ok(a.to_vec());
    }
    boolean(a, b, ClipType::Difference)
}

pub struct Insets(ClipperOffset);
impl Insets {
    pub fn new(rings: &[Ring]) -> Self {
        Self::with_miter_limit(rings, 2.)
    }
    pub fn with_miter_limit(rings: &[Ring], limit: f64) -> Self {
        let mut offset = ClipperOffset::new(limit, 0., false, false);
        offset.add_paths(&paths(rings), JoinType::Miter, EndType::Polygon);
        Self(offset)
    }
    pub fn at(&mut self, distance: i64) -> Result<Vec<Ring>> {
        self.at_um(distance as f64)
    }
    /// Keep a fractional inset until Clipper rounds the resulting vertices.
    pub fn at_um(&mut self, distance: f64) -> Result<Vec<Ring>> {
        let mut result = vec![];
        self.0.execute(-distance, &mut result);
        if self.0.error_code() != 0 {
            return Err("Polygon offset failed".into());
        }
        Ok(canonical(result))
    }
}

/// Round joins bound the expansion at sharp corners, unlike a miter.
pub fn expand(rings: &[Ring], distance: i64) -> Result<Vec<Ring>> {
    let mut offset = ClipperOffset::new(2., 1., false, false);
    offset.add_paths(&paths(rings), JoinType::Round, EndType::Polygon);
    let mut result = vec![];
    offset.execute(distance as f64, &mut result);
    if offset.error_code() != 0 {
        return Err("Polygon expansion failed".into());
    }
    Ok(canonical(result))
}

pub(crate) fn simplify_open(line: &Ring, tolerance: f64) -> Ring {
    let path = paths(std::slice::from_ref(line));
    clipper2_rust::ramer_douglas_peucker(&path[0], tolerance)
        .into_iter()
        .map(|p| [p.x, p.y])
        .collect()
}

/// Nominal footprint of an open extrusion, including its end caps.
pub(crate) fn stroke_area(line: &Ring, diameter: i64) -> Result<Vec<Ring>> {
    let mut offset = ClipperOffset::new(2., 1., false, false);
    offset.add_paths(
        &paths(std::slice::from_ref(line)),
        JoinType::Round,
        EndType::Round,
    );
    let mut result = vec![];
    offset.execute(diameter as f64 / 2., &mut result);
    if offset.error_code() != 0 {
        return Err("Stroke offset failed".into());
    }
    Ok(canonical(result))
}

pub enum Pattern {
    Sparse { center_nm: i64, step_nm: i64, full: bool },
    /// The caller fitted the pitch and adjusted the bead width together.
    Fitted {
        step_nm: i64,
    },
    /// Fitted row positions and contours both use the 10 nm working grid.
    FittedGrid {
        step: i64,
    },
    Solid,
}

/// Generate parallel lines and intersect all at once, including holes.
/// Swap the two axes on odd layers. Return independent, open segments.
pub fn lines(
    rings: &[Ring],
    vertical: bool,
    line: crate::bead::Line,
    pattern: Pattern,
) -> Result<Vec<Segment>> {
    line.validate()?;
    let width = line.width_um;
    if matches!(pattern, Pattern::Sparse { step_nm: 0, .. }) || rings.is_empty() {
        return Ok(vec![]);
    }
    let (a, b) = (vertical as usize, (!vertical) as usize);
    let mut min = [i64::MAX; 2];
    let mut max = [i64::MIN; 2];
    for p in rings.iter().flatten() {
        for i in 0..2 {
            min[i] = min[i].min(p[i]);
            max[i] = max[i].max(p[i]);
        }
    }
    let span = max[b] - min[b];
    // Sparse grid adapted from Bambu Studio v02.09.02.62, FillRectilinear::
    // fill_surface_by_lines and Fill::_adjust_solid_spacing (AGPL-3.0-only).
    // Stay on the object grid as each layer, island or fill mask changes.
    // Carry fractional micrometres through the multiplication, then snap once.
    let (start, step, count) = match pattern {
        Pattern::Sparse { center_nm, step_nm, full: false } => {
            let phase = (center_nm - min[b] * 1000).rem_euclid(step_nm);
            (phase, step_nm, (span * 1000 - phase + step_nm - 1) / step_nm)
        }
        Pattern::Sparse { step_nm, full: true, .. } => {
            let width = span * 1000;
            let gaps = width / step_nm;
            let step = (width / gaps.max(1)).clamp(step_nm, (step_nm * 6 + 2) / 5);
            (step / 2, step, (width + step - 1) / step)
        }
        Pattern::FittedGrid { step } => (
            ((step + 10) / 2) * 1000,
            step * 1000,
            (span + step - 1) / step,
        ),
        Pattern::Fitted { step_nm } => {
            // FillRectilinear::fill_surface_by_lines offsets the first row
            // by (line_spacing + SCALED_EPSILON) / 2 in integer units.
            const UNIT_NM: i64 = 1000 / FinePolygons::UNITS_PER_UM;
            const EPSILON_NM: i64 = 100;
            let first_nm = (step_nm + EPSILON_NM) / (2 * UNIT_NM) * UNIT_NM;
            (first_nm, step_nm, (span * 1000 + step_nm - 1) / step_nm)
        }
        Pattern::Solid if span < width => return Ok(vec![]),
        Pattern::Solid => (0, 0, 1 + (span - width + line.pitch_um - 1) / line.pitch_um),
    };
    if count > 100_000 {
        return Err("Too many infill lines on one layer".into());
    }
    let mut lines = Vec::with_capacity(count as usize);
    for i in 0..count {
        let t = min[b]
            + match pattern {
                Pattern::Sparse { .. } | Pattern::FittedGrid { .. } | Pattern::Fitted { .. } => {
                    (start + i * step + 500) / 1000
                }
                // Fit both outside strokes against the boundary and distribute
                // the remainder so no interior pitch exceeds the nominal spacing.
                Pattern::Solid if count == 1 => span / 2,
                Pattern::Solid => width / 2 + i * (span - width) / (count - 1),
            };
        let point = |u| {
            if vertical {
                Point64::new(t, u)
            } else {
                Point64::new(u, t)
            }
        };
        lines.push(vec![point(min[a] - 1), point(max[a] + 1)]);
    }
    let mut segments = clip_lines(rings, &lines)?;
    segments.sort_unstable_by_key(|[p, q]| (p[b], p[a], q[a]));
    Ok(segments)
}

/// Project the bounds onto the scanline axes, then clip directly against
/// the original rings. No rotated copy of the object or its holes is needed.
pub fn angled_lines(rings: &[Ring], degrees: u16, line: crate::bead::Line) -> Result<Vec<Segment>> {
    line.validate()?;
    if rings.is_empty() {
        return Ok(vec![]);
    }
    let (sin, cos) = f64::from(degrees % 180).to_radians().sin_cos();
    let project = |[x, y]: Point| [x as f64 * cos + y as f64 * sin, y as f64 * cos - x as f64 * sin];
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in rings.iter().flatten() {
        for (i, v) in project(*p).into_iter().enumerate() {
            lo[i] = lo[i].min(v);
            hi[i] = hi[i].max(v);
        }
    }
    let span = (hi[1] - lo[1] - line.width_um as f64).max(0.);
    // Bridge strands should not be crowded together to fit a leftover gap.
    let gaps = (span / line.pitch_um as f64).round() as usize;
    if gaps >= 100_000 {
        return Err("Too many bridge lines on one layer".into());
    }
    let mut lines = Vec::with_capacity(gaps + 1);
    for i in 0..=gaps {
        let t = (lo[1] + hi[1]) / 2. + (i as f64 - gaps as f64 / 2.) * line.pitch_um as f64;
        let point = |s: f64| {
            Point64::new(
                (s * cos - t * sin).round() as i64,
                (s * sin + t * cos).round() as i64,
            )
        };
        lines.push(vec![point(lo[0] - 2.), point(hi[0] + 2.)]);
    }
    let mut segments = clip_lines(rings, &lines)?;
    for pair in &mut segments {
        if project(pair[0])[0] > project(pair[1])[0] {
            pair.swap(0, 1);
        }
    }
    segments.sort_unstable_by_key(|[a, b]| {
        let [along, across] = project(*a);
        let row = ((across - (lo[1] + hi[1]) / 2.) / line.pitch_um as f64 + gaps as f64 / 2.).round();
        (row as i64, along.round() as i64, *a, *b)
    });
    Ok(segments)
}

/// True only if no portion of the open segment lies outside the region.
/// Used to trim an optional bridge landing without cutting into solid fill.
pub fn covers(rings: &[Ring], [a, b]: Segment) -> Result<bool> {
    covers_path(rings, &[a, b])
}

pub(crate) fn covers_path(rings: &[Ring], line: &[Point]) -> Result<bool> {
    let mut clip = Clipper64::new();
    clip.add_open_subject(&vec![
        line.iter().map(|&[x, y]| Point64::new(x, y)).collect(),
    ]);
    clip.add_clip(&paths(rings));
    let mut outside = vec![];
    if !clip.execute(
        ClipType::Difference,
        FillRule::NonZero,
        &mut vec![],
        Some(&mut outside),
    ) {
        return Err("Segment coverage intersection failed".into());
    }
    Ok(outside.is_empty())
}

/// A travel can end just inside a sloping boundary. Keep the intersection on
/// the fine grid so rounding the cut to the endpoint doesn't erase the crossing.
pub(crate) fn intersects(rings: &[Ring], [a, b]: Segment) -> Result<bool> {
    if rings.is_empty() || a == b {
        return Ok(false);
    }
    const SCALE: i64 = FinePolygons::UNITS_PER_UM;
    let point = |[x, y]: Point| Point64::new(x * SCALE, y * SCALE);
    let line = vec![vec![point(a), point(b)]];
    let inside = clip_open_paths(&scaled_paths(rings, SCALE), &line, ClipType::Intersection)?;
    Ok(inside
        .iter()
        .any(|path| path.windows(2).any(|p| p[0] != p[1])))
}

/// Keep consecutive edges together, including across the canonical start
/// of a contour. Disconnected fragments stay separate extrusion paths.
pub(crate) fn clip_contour(ring: &Ring, region: &[Ring]) -> Result<Vec<Ring>> {
    let mut subject = ring.clone();
    subject.push(ring[0]);
    let mut clip = Clipper64::new();
    clip.add_open_subject(&paths(&[subject]));
    clip.add_clip(&paths(region));
    let mut pieces = vec![];
    if !clip.execute(
        ClipType::Intersection,
        FillRule::NonZero,
        &mut vec![],
        Some(&mut pieces),
    ) {
        return Err("Shell contour intersection failed".into());
    }
    let mut pieces: Vec<Ring> = pieces
        .into_iter()
        .filter(|p| p.len() >= 2)
        .map(|p| p.into_iter().map(|p| [p.x, p.y]).collect())
        .collect();
    if let Some(i) = pieces.iter().position(|p| p.last() == ring.first())
        && let Some(j) = pieces.iter().position(|p| p.first() == ring.first())
        && i != j
    {
        let tail = std::mem::take(&mut pieces[j]);
        pieces[i].extend(tail.into_iter().skip(1));
        pieces.remove(j);
    }
    pieces.sort_unstable();
    Ok(pieces)
}

pub(crate) fn inside(rings: &[Ring], [a, b]: Segment) -> Result<Vec<Segment>> {
    let line = vec![vec![Point64::new(a[0], a[1]), Point64::new(b[0], b[1])]];
    clip_lines(rings, &line)
}

/// Group each hole with its innermost containing island. Material islands
/// inside holes stay independent, including during narrow-fill testing.
pub(crate) fn components(rings: &[Ring]) -> Vec<Vec<Ring>> {
    let mut groups: Vec<_> = rings
        .iter()
        .filter(|r| twice_area(r) > 0)
        .map(|r| vec![r.clone()])
        .collect();
    groups.sort_by_key(|g| twice_area(&g[0]));
    for hole in rings.iter().filter(|r| twice_area(r) < 0) {
        if let Some(group) = groups.iter_mut().find(|g| contains(&g[0], hole[0])) {
            group.push(hole.clone());
        }
    }
    groups
}

pub(crate) fn contains(ring: &[Point], p: Point) -> bool {
    let mut inside = false;
    for [a, b] in edges(ring) {
        let c = cross(a, b, p);
        if c == 0 && (0..2).all(|i| (a[i].min(b[i])..=a[i].max(b[i])).contains(&p[i])) {
            return true;
        }
        if (a[1] > p[1]) != (b[1] > p[1]) && (c > 0) == (b[1] > a[1]) {
            inside = !inside;
        }
    }
    inside
}

fn clip_lines(rings: &[Ring], lines: &Paths64) -> Result<Vec<Segment>> {
    trim_lines(rings, lines, ClipType::Intersection)
}

/// Clip independent straight edges in one kernel call. Splits at holes
/// stay separate, including when several pieces belong to the same row.
pub(crate) fn clip_segments(
    rings: &[Ring],
    edges: impl Iterator<Item = Segment>,
    inside: bool,
) -> Result<Vec<Segment>> {
    let lines = edges
        .map(|edge| edge.map(|[x, y]| Point64::new(x, y)).to_vec())
        .collect();
    trim_lines(
        rings,
        &lines,
        if inside {
            ClipType::Intersection
        } else {
            ClipType::Difference
        },
    )
}

/// Keep traversal through a clipped polyline for direction-sensitive votes.
pub(crate) fn clip_guides(rings: &[Ring], guides: &[Ring]) -> Result<Vec<Ring>> {
    Ok(clip_open(rings, &paths(guides), ClipType::Intersection)?
        .into_iter()
        .map(|line| line.into_iter().map(|p| [p.x, p.y]).collect())
        .collect())
}

fn clip_open(rings: &[Ring], lines: &Paths64, op: ClipType) -> Result<Paths64> {
    clip_open_paths(&paths(rings), lines, op)
}

fn clip_open_paths(regions: &Paths64, lines: &Paths64, op: ClipType) -> Result<Paths64> {
    let mut clip = Clipper64::new();
    clip.add_open_subject(lines);
    clip.add_clip(regions);
    let mut result = vec![];
    if !clip.execute(op, FillRule::NonZero, &mut vec![], Some(&mut result)) {
        return Err("Open path clipping failed".into());
    }
    Ok(result)
}

fn trim_lines(rings: &[Ring], lines: &Paths64, op: ClipType) -> Result<Vec<Segment>> {
    let result = clip_open(rings, lines, op)?;
    let mut segments = Vec::with_capacity(result.len());
    for line in result {
        if let (Some(p), Some(q)) = (line.first(), line.last())
            && p != q
        {
            let (p, q) = ([p.x, p.y], [q.x, q.y]);
            segments.push([p.min(q), p.max(q)]);
        }
    }
    Ok(segments)
}

pub(crate) fn edges(ring: &[Point]) -> impl Iterator<Item = Segment> + '_ {
    ring.iter()
        .zip(ring.iter().cycle().skip(1))
        .map(|(&a, &b)| [a, b])
}

type XY = [f64; 2];
pub(crate) fn sub([x, y]: XY, [u, v]: XY) -> XY {
    [x - u, y - v]
}
fn dot(a: XY, b: XY) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
pub(crate) fn along(p: XY, d: XY, t: f64) -> XY {
    [p[0] + d[0] * t, p[1] + d[1] * t]
}
pub(crate) fn distance2(p: XY, a: XY, b: XY) -> f64 {
    let v = sub(b, a);
    let len = dot(v, v);
    let t = if len == 0. {
        0.
    } else {
        (dot(sub(p, a), v) / len).clamp(0., 1.)
    };
    let delta = sub(p, along(a, v, t));
    dot(delta, delta)
}

/// Strict overlap of a disk and a finite track. Pass the sum of their
/// diameters, or just the track diameter for a point. Preserve odd widths
/// and reject tangency identically in either traversal direction.
pub(crate) fn point_in_capsule(p: Point, [a, b]: Segment, diameter: i64) -> bool {
    if diameter <= 0 {
        return false;
    }
    let reach = (diameter as u64).div_ceil(2);
    if (0..2).any(|i| p[i].abs_diff(p[i].clamp(a[i].min(b[i]), a[i].max(b[i]))) >= reach) {
        return false;
    }
    let delta = |q: Point| {
        [
            i128::from(q[0]) - i128::from(a[0]),
            i128::from(q[1]) - i128::from(a[1]),
        ]
    };
    let [x, y] = delta(p);
    let [u, v] = delta(b);
    let projection = x * u + y * v;
    let length2 = u * u + v * v;
    let diameter2 = i128::from(diameter).pow(2);
    if projection <= 0 {
        return 4 * (x * x + y * y) < diameter2;
    }
    if projection >= length2 {
        return 4 * ((x - u).pow(2) + (y - v).pow(2)) < diameter2;
    }
    // At the cut limit (10^11 µm), a cross product fits in i128 but
    // squaring it can exceed 128 bits. Compare high words first.
    let product = |a: u128, b: u128| {
        let (low, high) = a.carrying_mul(b, 0);
        (high, low)
    };
    let twice_cross = 2 * (x * v - y * u).unsigned_abs();
    product(twice_cross, twice_cross) < product(diameter2 as u128, length2 as u128)
}

pub(crate) fn crosses([a, b]: Segment, [c, d]: Segment) -> bool {
    let opposite = |p, q, x, y| cross(p, q, x).signum() * cross(p, q, y).signum() < 0;
    opposite(a, b, c, d) && opposite(c, d, a, b)
}
/// Squared minimum separation, including crossings inside both segments.
pub(crate) fn segment_distance2([a, b]: Segment, [c, d]: Segment) -> f64 {
    if crosses([a, b], [c, d]) {
        return 0.;
    }
    let [a, b, c, d] = [a, b, c, d].map(|p| p.map(|x| x as f64));
    distance2(a, c, d)
        .min(distance2(b, c, d))
        .min(distance2(c, a, b))
        .min(distance2(d, a, b))
}

pub(crate) fn closer_than([a, b]: Segment, [c, d]: Segment, gap: i64) -> bool {
    if (0..2)
        .any(|i| a[i].max(b[i]) + gap <= c[i].min(d[i]) || c[i].max(d[i]) + gap <= a[i].min(b[i]))
    {
        return false;
    }
    segment_distance2([a, b], [c, d]) < (gap as f64).powi(2)
}

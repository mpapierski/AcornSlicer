//! Boundary to the polygon backend. All public coordinates are integer µm.
//! Preserve winding, but normalize loop start and collection order so geometry
//! fingerprints don't depend on Clipper's traversal order.
use clipper2_rust::{ClipType, Clipper64, ClipperOffset, EndType, FillRule, JoinType, Paths64, Point64};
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
    rings
        .iter()
        .map(|r| r.iter().map(|&[x, y]| Point64::new(x, y)).collect())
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
    if input.is_empty() {
        return Ok(vec![]);
    }
    let mut clip = Clipper64::new();
    clip.add_subject(&paths(input));
    let mut result = vec![];
    // Only positive winding is material. An orphan clockwise hole must never
    // become a new solid if a surrounding contour failed to close.
    if !clip.execute(ClipType::Union, FillRule::Positive, &mut result, None) {
        return Err("Polygon union failed".into());
    }
    Ok(canonical(result))
}

/// Both inputs are normalized material with oppositely wound holes.
fn boolean(a: &[Ring], b: &[Ring], op: ClipType) -> Result<Vec<Ring>> {
    let mut clip = Clipper64::new();
    clip.add_subject(&paths(a));
    clip.add_clip(&paths(b));
    let mut result = vec![];
    if !clip.execute(op, FillRule::Positive, &mut result, None) {
        return Err("Polygon clipping failed".into());
    }
    Ok(canonical(result))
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
    Fitted { step_nm: i64 },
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
        Pattern::Fitted { step_nm } => (step_nm / 2, step_nm, (span * 1000 + step_nm - 1) / step_nm),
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
                Pattern::Sparse { .. } | Pattern::Fitted { .. } => (start + i * step + 500) / 1000,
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

pub(crate) fn intersects(rings: &[Ring], [a, b]: Segment) -> Result<bool> {
    if rings.is_empty() {
        return Ok(false);
    }
    let line = vec![vec![Point64::new(a[0], a[1]), Point64::new(b[0], b[1])]];
    Ok(!clip_lines(rings, &line)?.is_empty())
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
    let lines = edges.map(|edge| edge.map(|[x, y]| Point64::new(x, y)).to_vec()).collect();
    trim_lines(rings, &lines, if inside { ClipType::Intersection } else { ClipType::Difference })
}

fn trim_lines(rings: &[Ring], lines: &Paths64, op: ClipType) -> Result<Vec<Segment>> {
    let mut clip = Clipper64::new();
    clip.add_open_subject(lines);
    clip.add_clip(&paths(rings));
    let mut result = vec![];
    if !clip.execute(
        op,
        FillRule::NonZero,
        &mut vec![],
        Some(&mut result),
    ) {
        return Err("Infill clipping failed".into());
    }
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

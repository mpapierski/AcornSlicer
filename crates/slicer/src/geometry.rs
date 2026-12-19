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
        let mut offset = ClipperOffset::new(2., 0., false, false);
        offset.add_paths(&paths(rings), JoinType::Miter, EndType::Polygon);
        Self(offset)
    }
    pub fn at(&mut self, distance: i64) -> Result<Vec<Ring>> {
        let mut result = vec![];
        self.0.execute(-(distance as f64), &mut result);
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

pub enum Pattern {
    Sparse(u8),
    Solid,
}

/// Generate a centered set of lines and intersect all at once, including holes.
/// Swap the two axes on odd layers. Return independent, open segments.
pub fn lines(
    rings: &[Ring],
    vertical: bool,
    line: crate::bead::Line,
    pattern: Pattern,
) -> Result<Vec<Segment>> {
    line.validate()?;
    let width = line.width_um;
    if matches!(pattern, Pattern::Sparse(0)) || rings.is_empty() {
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
    let pitch = line.pitch_um * 100;
    let span = max[b] - min[b];
    if span < width {
        return Ok(vec![]);
    }
    let count = match pattern {
        Pattern::Sparse(pct) => 1 + (span - width) * i64::from(pct) / pitch,
        Pattern::Solid => 1 + (span - width + line.pitch_um - 1) / line.pitch_um,
    };
    if count > 100_000 {
        return Err("Too many infill lines on one layer".into());
    }
    let mut lines = Vec::with_capacity(count as usize);
    for i in 0..count {
        let t = min[b]
            + match pattern {
                Pattern::Sparse(pct) => {
                    let pct = i64::from(pct);
                    (span * pct + (2 * i + 1 - count) * pitch) / (2 * pct)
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
    let mut clip = Clipper64::new();
    clip.add_open_subject(&vec![vec![Point64::new(a[0], a[1]), Point64::new(b[0], b[1])]]);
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

fn clip_lines(rings: &[Ring], lines: &Paths64) -> Result<Vec<Segment>> {
    let mut clip = Clipper64::new();
    clip.add_open_subject(lines);
    clip.add_clip(&paths(rings));
    let mut result = vec![];
    if !clip.execute(
        ClipType::Intersection,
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

// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted 2026-12-20 from Bambu Studio v02.09.02.62, FillRectilinear.cpp
//! (Bambu Lab, Prusa Research, Alessandro Ranellucci and contributors).
//! See the parent module for provenance. Use indices into immutable rows
//! rather than cross-linked pointers. Only the walk owns consumption state.

mod lattice;
#[cfg(test)]
use super::ConnectInfill;
use super::{ConnectedInfill, Return, Walk};
use crate::{
    InfillPaths, Point, Regions, Ring, Segment, WallPaths,
    bead::Line,
    geometry::{self, Insets},
};
pub(crate) use lattice::SparseGrid;
use pipeline::Result;

#[derive(Clone, Copy)]
struct Sweep {
    vertical: bool,
}

impl Sweep {
    // At 0° Studio rotates into the scan frame by -90° and -180° on
    // alternating layers. Keeping signs matters for the left-to-right walk.
    fn local(self, [x, y]: Point) -> Point {
        if self.vertical { [-x, -y] } else { [y, -x] }
    }

    fn object(self, [x, y]: Point) -> Point {
        if self.vertical { [-x, -y] } else { [-y, x] }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Id {
    row: usize,
    index: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quality {
    Valid,
    TooLong,
    Invalid,
}

#[derive(Clone, Copy)]
struct Link {
    to: Id,
    quality: Quality,
}

#[derive(Clone, Copy)]
struct Hit {
    y: i64,
    ring: usize,
    // Index of the vertex at the end of the edge in winding order.
    edge: usize,
    low: bool,
    vertex: bool,
    // Only the two extreme inner crossings of a stroke are traversable.
    stroke: Option<usize>,
    links: [Option<Link>; 2],
}

struct Row {
    x: i64,
    hits: Vec<Hit>,
}

struct Stroke {
    ends: [Id; 2],
    anchors: [Point; 2],
}

struct Graph {
    // On the native lattice the rows and all contour coordinates are
    // still in 10 nm units when the walk chooses between two returns.
    lattice: bool,
    rows: Vec<Row>,
    rings: Vec<Ring>,
    n_outer: usize,
    strokes: Vec<Stroke>,
    // Only the accepted replacements for otherwise vetoed solid turns.
    fitted: std::collections::BTreeMap<(Id, Id), Ring>,
}

struct Landing<'a> {
    supported: &'a dyn Fn(Point) -> bool,
    splits: &'a mut usize,
}

struct Turns<'a> {
    landing: Option<Landing<'a>>,
    line: Line,
    max_step: i64,
    limit: Option<f64>,
    allowance: i64,
    fit_um: u32,
    same_row: bool,
    monotonic: bool,
}

#[cfg(test)]
pub(super) fn connect(
    stage: &ConnectInfill,
    clips: &InfillPaths,
    area: &Regions,
    walls: &WallPaths,
) -> Result<ConnectedInfill> {
    use pipeline::Stage;
    let boundary = super::Boundary::Object(pipeline::Artifact::new(area.clone()));
    walk_sparse(
        &stage.walk(),
        clips,
        &stage.inset().run(&boundary)?,
        Some((walls, stage.overlap_um + i64::from(stage.deviation_um))),
        None,
    )
}

pub(super) fn walk_sparse(
    policy: &Walk,
    clips: &InfillPaths,
    contours: &super::SparseContours,
    guard: Option<(&WallPaths, i64)>,
    returns: Option<&mut Vec<Return>>,
) -> Result<ConnectedInfill> {
    let empty = WallPaths { loops: vec![] };
    let (walls, allowance) = guard.unwrap_or((&empty, 0));
    let turns = Turns {
        landing: None,
        line: policy.line,
        max_step: policy.max_step,
        limit: policy.limit_um.map(f64::from),
        allowance,
        fit_um: 0,
        same_row: true,
        monotonic: false,
    };
    // ExPolygonWithOffset uses miter limit 3 and filters short edges.
    // Keep both sparse contours on Studio's grid through the second
    // inset. Rounding the first contour can change a guide for the
    // layer above, even when it leaves the number of turns unchanged.
    let (mut graph, sweep) = offset_graph(
        Rows::Object(&clips.segments),
        contours.outer.working_rings().to_vec(),
        contours.inner.working_rings().to_vec(),
        policy.inset,
        geometry::FinePolygons::UNITS_PER_UM,
    )?;
    graph.link(&turns, sweep, walls)?;
    Ok(graph.walk(sweep, policy.line.width_um, None, returns))
}

/// The same coordinate system is used for a bridge contour and its clips.
#[derive(Hash)]
pub(crate) enum BridgeGrid {
    Object(Regions),
    Working(geometry::FineRegions),
}

enum Rows<'a> {
    Object(&'a [Segment]),
    Working(&'a [Segment]),
    Lattice(Sweep, Vec<Row>),
}

/// Bridges use the full-density rectilinear walk with no link length cap.
/// The two offsets use nominal spacing, before fitting the last row.
pub(crate) fn bridge_turns(
    clips: &[Segment],
    area: &BridgeGrid,
    nominal: Line,
    fitted: Line,
    supported: &dyn Fn(Point) -> bool,
    splits: &mut usize,
) -> Result<ConnectedInfill> {
    let turns = Turns {
        landing: Some(Landing { supported, splits }),
        line: fitted,
        max_step: fitted.pitch_um + 1,
        limit: None,
        allowance: 0,
        fit_um: 0,
        same_row: true,
        monotonic: false,
    };
    let walls = WallPaths { loops: vec![] };
    match area {
        BridgeGrid::Object(area) => grid_turns(clips, area, &walls, nominal, turns),
        BridgeGrid::Working(area) => fine_turns(
            Rows::Working(clips),
            area.polygons(),
            &walls,
            nominal,
            turns,
        ),
    }
}

fn grid_turns(
    clips: &[Segment],
    area: &Regions,
    walls: &WallPaths,
    nominal: Line,
    turns: Turns<'_>,
) -> Result<ConnectedInfill> {
    // Bridge landing tests and monotonic bottom turns already use the
    // object grid. Round the cumulative offset once. For example, the
    // 22.5 + 202.5 µm offsets of a 450 µm pitch otherwise become 226
    // and swallow the first and last row of an exact multiple. Studio's
    // half-pitch plus epsilon needs one interior grid point here.
    let outer = (nominal.pitch_um + 10) / 20;
    let core = ((nominal.pitch_um - 1) / 2).max(outer);
    let rings = Insets::new(area).at(outer)?;
    let inside = Insets::new(&rings).at(core - outer)?;
    walk_offsets(Rows::Object(clips), walls, rings, inside, core, 1, turns)
}

pub(crate) enum RowBoundary<'a> {
    Monotonic(&'a Regions),
    Fitted(&'a Regions),
    Native(&'a geometry::FineRegions),
}

/// Full-density internal rectilinear fill uses the same scan conversion
/// as a bridge, with a printed-wall veto in place of landing checks.
pub(crate) fn fitted_turns(
    clips: &InfillPaths,
    boundary: RowBoundary<'_>,
    walls: &WallPaths,
    nominal: Line,
    fitted: Line,
    clearance: crate::solid::TurnClearance,
) -> Result<ConnectedInfill> {
    // Fill.cpp 799–811 reads Fill::spacing before assigning the island's
    // value (871). The default is zero, i.e. no contour length limit.
    // The turn was inset using nominal spacing, before the fitted bead
    // grew by half the pitch difference on the wall side.
    let turns = Turns {
        landing: None,
        line: fitted,
        max_step: fitted.pitch_um + 1,
        limit: None,
        allowance: clearance.allowance_um + (fitted.pitch_um - nominal.pitch_um) / 2,
        fit_um: clearance.fit_um,
        same_row: true,
        monotonic: matches!(boundary, RowBoundary::Monotonic(_)),
    };
    let area = match boundary {
        RowBoundary::Monotonic(area) => {
            return grid_turns(&clips.segments, area, walls, nominal, turns);
        }
        RowBoundary::Fitted(area) => geometry::FinePolygons::new(area),
        RowBoundary::Native(area) => area.polygons(),
    };
    fine_turns(Rows::Object(&clips.segments), area, walls, nominal, turns)
}

fn fine_turns(
    clips: Rows<'_>,
    area: geometry::FinePolygons,
    walls: &WallPaths,
    nominal: Line,
    turns: Turns<'_>,
) -> Result<ConnectedInfill> {
    // ExPolygonWithOffset uses miter limit 3 and filters short edges.
    // Keep fitted solid contours and crossings on the same working grid.
    // Rounding the inner boundary early can admit a whole extra row.
    let pitch = nominal.pitch_um as f64;
    let edge = area.grow(-0.05 * pitch)?;
    let core = edge.grow(-0.45 * pitch)?;
    let scale = geometry::FinePolygons::UNITS_PER_UM;
    walk_offsets(
        clips,
        walls,
        edge.into_working_rings(),
        core.into_working_rings(),
        nominal.pitch_um * scale / 2,
        scale,
        turns,
    )
}

fn walk_offsets(
    clips: Rows<'_>,
    walls: &WallPaths,
    rings: Regions,
    inside: Regions,
    inset: i64,
    scale: i64,
    turns: Turns<'_>,
) -> Result<ConnectedInfill> {
    let (mut graph, sweep) = offset_graph(clips, rings, inside, inset, scale)?;
    graph.link(&turns, sweep, walls)?;
    if turns.monotonic {
        Ok(graph.monotonic(sweep, turns.line.width_um))
    } else {
        Ok(graph.walk(sweep, turns.line.width_um, turns.landing, None))
    }
}

fn offset_graph(
    clips: Rows<'_>,
    mut rings: Regions,
    inside: Regions,
    inset: i64,
    scale: i64,
) -> Result<(Graph, Sweep)> {
    // ExPolygonWithOffset filters out offset debris smaller than 1% of
    // the squared inset. Area is twice the signed area in our kernel.
    let significant =
        |ring: &Ring| geometry::twice_area(ring).abs() * 50 >= i128::from(inset).pow(2);
    rings.retain(significant);
    let n_outer = rings.len();
    rings.extend(inside.into_iter().filter(significant));
    let (mut graph, sweep) = prepare(clips, rings, n_outer, scale);
    graph.sparse_strokes()?;
    Ok((graph, sweep))
}

/// Same contour walk, with the original clips as the outer anchors.
/// Dense rows that graze the inset still have to be printed. Keep them
/// whole, and never return along a row around a hole or across a void.
pub(crate) fn solid_turns(
    line: Line,
    segments: &[Segment],
    area: &Regions,
    walls: &WallPaths,
) -> Result<Option<Vec<Ring>>> {
    if segments.len() < 2 {
        return Ok(None);
    }
    let rings = Insets::new(area).at((line.pitch_um + 1) / 2)?;
    let tolerance = line.pitch_um / 40;
    let rings = crate::resolution::simplify_contours(rings, line.width_um, tolerance as u32)?;
    let (mut graph, sweep) = prepare(Rows::Object(segments), rings, 0, 1);
    let mut untouched = Vec::new();
    for &segment in segments {
        let [a, b] = segment.map(|p| sweep.local(p));
        let [lo, hi] = [a.min(b), a.max(b)];
        let Ok(row) = graph.rows.binary_search_by_key(&lo[0], |r| r.x) else {
            return Ok(None);
        };
        let hits = &mut graph.rows[row].hits;
        let first = hits.partition_point(|h| h.y < lo[1]);
        let end = hits.partition_point(|h| h.y <= hi[1]);
        // Require an unambiguous entry and exit. A long tapered end can
        // lose material if trimmed back to a distant contour crossing.
        if lo[0] != hi[0]
            || end <= first + 1
            || !(end - first).is_multiple_of(2)
            || hits[first..end]
                .as_chunks::<2>()
                .0
                .iter()
                .any(|pair| !pair[0].low || pair[1].low || pair[0].y >= pair[1].y)
            || hits[first].y - lo[1] > 3 * line.pitch_um
            || hi[1] - hits[end - 1].y > 3 * line.pitch_um
        {
            untouched.push(segment.to_vec());
            continue;
        }
        let ends = [first, end - 1].map(|index| Id { row, index });
        for id in ends {
            if hits[id.index].stroke.replace(graph.strokes.len()).is_some() {
                return Ok(None);
            }
        }
        graph.strokes.push(Stroke {
            ends,
            anchors: [lo, hi],
        });
    }
    graph.link(
        &Turns {
            landing: None,
            line,
            max_step: line.pitch_um + 1,
            limit: Some(3. * line.pitch_um as f64),
            allowance: tolerance,
            fit_um: 0,
            same_row: false,
            monotonic: false,
        },
        sweep,
        walls,
    )?;
    let mut paths = graph.walk(sweep, line.width_um, None, None);
    paths.chains.extend(untouched);
    Ok(
        (paths.turns > 0 && paths.turns + paths.chains.len() == segments.len())
            .then_some(paths.chains),
    )
}

fn scan_rows(rows: Rows<'_>, scale: i64) -> (Sweep, Vec<Row>) {
    let (segments, row_scale) = match rows {
        Rows::Object(s) => (s, scale),
        Rows::Working(s) => (s, 1),
        Rows::Lattice(sweep, rows) => return (sweep, rows),
    };
    let first = segments[0];
    let sweep = Sweep {
        vertical: first[0][0] == first[1][0],
    };
    let mut rows = Vec::new();
    for &[a, _] in segments {
        let x = sweep.local(a)[0] * row_scale;
        if rows.last().is_none_or(|r: &Row| r.x != x) {
            rows.push(Row {
                x,
                hits: Vec::new(),
            });
        }
    }
    if sweep.vertical {
        rows.reverse();
    }
    (sweep, rows)
}

fn prepare(rows: Rows<'_>, mut rings: Regions, n_outer: usize, scale: i64) -> (Graph, Sweep) {
    let lattice = matches!(rows, Rows::Lattice(..));
    let (sweep, rows) = scan_rows(rows, scale);
    for point in rings.iter_mut().flatten() {
        *point = sweep.local(*point);
    }
    let mut graph = Graph {
        lattice,
        rows,
        rings,
        n_outer,
        strokes: Vec::new(),
        fitted: Default::default(),
    };
    graph.crossings();
    if scale != 1 {
        // Keep ring indices intact. A hit can refer to either edge of a
        // short corner even when its endpoints share the same µm cell.
        let um = |x: i64| (x as f64 / scale as f64).round() as i64;
        for row in &mut graph.rows {
            row.x = um(row.x);
            for hit in &mut row.hits {
                hit.y = um(hit.y);
            }
        }
        for p in graph.rings.iter_mut().flatten() {
            *p = p.map(um);
        }
    }
    (graph, sweep)
}

impl Graph {
    fn hit(&self, id: Id) -> &Hit {
        &self.rows[id.row].hits[id.index]
    }

    fn point(&self, id: Id) -> Point {
        [self.rows[id.row].x, self.hit(id).y]
    }

    // slice_region_by_vertical_lines. Intersect both contours on the
    // same rows. Skip tangencies, keep endpoint identity for vertical
    // edges, and round signed rational crossings half away from zero.
    fn crossings(&mut self) {
        for (ring, points) in self.rings.iter().enumerate() {
            let n = points.len();
            for edge in 0..n {
                let [x0, y0] = points[(edge + n - 1) % n];
                let [x1, y1] = points[edge];
                if x0 == x1 {
                    continue;
                }
                let lo = self.rows.partition_point(|r| r.x < x0.min(x1));
                let hi = self.rows.partition_point(|r| r.x <= x0.max(x1));
                for row in &mut self.rows[lo..hi] {
                    let x = row.x;
                    if (x == x0
                        && (points[(edge + n - 2) % n][0] - x).signum() == (x1 - x).signum())
                        || (x == x1
                            && (points[(edge + 1) % n][0] - x).signum() == (x0 - x).signum())
                    {
                        continue;
                    }
                    let q = i128::from((x1 - x0).abs());
                    let p = i128::from(y0) * q + i128::from((x - x0).abs()) * i128::from(y1 - y0);
                    row.hits.push(Hit {
                        y: ((p + p.signum() * (q / 2)) / q) as i64,
                        ring,
                        edge,
                        low: x1 > x0,
                        vertex: x == x0 || x == x1,
                        stroke: None,
                        links: [None; 2],
                    });
                }
            }
        }
        for line in &mut self.rows {
            let hits = &mut line.hits;
            hits.sort_by_key(|h| (h.y, h.ring, !h.low));
            // A scan coincident with an edge has two endpoint events.
            // Keep the outside end. Vertices hit by both incident edges
            // contribute a single event.
            hits.dedup_by(|b, a| {
                if a.ring != b.ring || !a.vertex || !b.vertex {
                    return false;
                }
                if a.y == b.y {
                    return true;
                }
                if a.low == b.low {
                    if !a.low {
                        *a = *b;
                    }
                    return true;
                }
                false
            });
        }
    }

    fn sparse_strokes(&mut self) -> Result<()> {
        let n_outer = self.n_outer;
        for (row, line) in self.rows.iter_mut().enumerate() {
            let hits = &mut line.hits;
            // Rounding can put two distinct contours at the same coordinate.
            // Restore outer low, (inner low, inner high)*, outer high order.
            let mut inside = false;
            let mut inner = false;
            let mut begin = 0;
            for i in 0..hits.len() {
                let valid = |h: &Hit| match (inside, inner) {
                    (false, _) => h.ring < n_outer && h.low,
                    (true, false) => (h.ring >= n_outer) == h.low,
                    (true, true) => h.ring >= n_outer && !h.low,
                };
                if !valid(&hits[i]) {
                    let Some(j) = (i + 1..hits.len())
                        .take_while(|&j| hits[j].y == hits[i].y)
                        .find(|&j| valid(&hits[j]))
                    else {
                        return Err("Invalid sparse contour intersection order".into());
                    };
                    hits.swap(i, j);
                }
                if hits[i].ring >= n_outer {
                    inner = hits[i].low;
                    continue;
                }
                inside = hits[i].low;
                if inside {
                    begin = i;
                } else if begin + 1 < i {
                    // Outer-only chords graze the boundary and are consumed
                    // without extrusion. Interior inner pairs stay on one row.
                    let ends = [begin + 1, i - 1].map(|index| Id { row, index });
                    for end in ends {
                        hits[end.index].stroke = Some(self.strokes.len());
                    }
                    let anchors = [begin, i].map(|k| [line.x, hits[k].y]);
                    self.strokes.push(Stroke { ends, anchors });
                }
            }
            if inside {
                return Err("Unclosed sparse contour intersection".into());
            }
        }
        Ok(())
    }

    // Visit exactly the intervening contour vertices, including across
    // the seam. Both distance measurement and extrusion use this iterator.
    fn arc(&self, from: Id, to: Id, right: bool) -> impl Iterator<Item = Point> + '_ {
        let a = self.hit(from);
        let b = self.hit(to);
        let ring = &self.rings[a.ring];
        let n = ring.len();
        let forward = a.low == right;
        let len = edge_distance(a.edge, b.edge, n, forward);
        (0..len)
            .map(move |i| {
                ring[if forward {
                    (a.edge + i) % n
                } else {
                    (a.edge + n - 1 - i) % n
                }]
            })
            .chain(std::iter::once(self.point(to)))
    }

    // LayerRegion::simplify_path projects curves only after scheduling.
    // Keep contour costs on the original links and always emit the actual
    // path that passed the wall check.
    fn append_turn(&self, path: &mut Ring, from: Id, to: Id, right: bool) {
        if let Some(curve) = self.fitted.get(&(from, to)) {
            path.extend_from_slice(curve);
        } else {
            path.push(self.point(from));
            path.extend(self.arc(from, to, right));
        }
    }

    fn length(&self, from: Id, to: Id, right: bool) -> f64 {
        // FillRectilinear.cpp:47–79, 626–649. Studio sums in polygon
        // winding order even when the extrusion walks the other way.
        let (from, to, right) = if self.lattice && self.hit(from).low != right {
            (to, from, self.hit(to).low)
        } else {
            (from, to, right)
        };
        let mut p = self.point(from);
        self.arc(from, to, right)
            .map(|q| {
                let [x, y] = [0, 1].map(|i| (p[i] - q[i]) as f64);
                let d = if self.lattice {
                    (x * x + y * y).sqrt()
                } else {
                    x.hypot(y)
                };
                p = q;
                d
            })
            .sum()
    }

    // connect_segment_intersections_by_contours. Rank by *edge count*
    // along the winding, before testing length. An equal-distance hit
    // on an adjacent row wins over a return to the same row.
    fn candidate(&self, from: Id, right: bool, turns: &Turns) -> Option<Link> {
        let a = self.hit(from);
        let n = self.rings[a.ring].len();
        let other = if right {
            Some(from.row + 1)
        } else {
            from.row.checked_sub(1)
        };
        let mut best = None;
        let mut cost = usize::MAX;
        for row in other.into_iter().chain(turns.same_row.then_some(from.row)) {
            let Some(line) = self.rows.get(row) else {
                continue;
            };
            // Empty rows aren't stored by the clipping port. Never bridge
            // an absent scanline by treating its neighbours as consecutive.
            if (self.rows[from.row].x - line.x).abs() > turns.max_step {
                continue;
            }
            let same = row == from.row;
            for (index, b) in line.hits.iter().enumerate() {
                if a.ring != b.ring || (a.low == b.low) == same {
                    continue;
                }
                let d = edge_distance(a.edge, b.edge, n, a.low == right);
                if d < cost {
                    cost = d;
                    best = Some(Id { row, index });
                }
            }
        }
        let to = best?;
        // A solid turn must stay in the strip between the two adjacent
        // rows. A detour around a re-entrant corner could overlap a row
        // which still has its original free end.
        if !turns.same_row || (turns.monotonic && from.row != to.row) {
            let (a, b) = (self.point(from)[0], self.point(to)[0]);
            if self
                .arc(from, to, right)
                .any(|[x, _]| x < a.min(b) || x > a.max(b))
            {
                return None;
            }
        }
        let mut quality = Quality::Valid;
        if from.row == to.row {
            // An outside return may skip outer crossings only.
            let (lo, hi) = (from.index.min(to.index), from.index.max(to.index));
            if self.rows[from.row].hits[lo + 1..hi]
                .iter()
                .any(|h| h.ring >= self.n_outer)
            {
                quality = Quality::Invalid;
            }
        }
        Some(Link { to, quality })
    }

    fn link(&mut self, turns: &Turns, sweep: Sweep, walls: &WallPaths) -> Result<()> {
        for row in 0..self.rows.len() {
            for index in 0..self.rows[row].hits.len() {
                let from = Id { row, index };
                if self.hit(from).ring < self.n_outer {
                    continue;
                }
                let mut links = [false, true].map(|right| self.candidate(from, right, turns));
                // Both directions return to the same side of one line.
                if let [Some(a), Some(b)] = links
                    && a.to.row == row
                    && b.to.row == row
                    && (a.to.index < index) == (b.to.index < index)
                {
                    for link in links.iter_mut().flatten() {
                        link.quality = Quality::Invalid;
                    }
                }
                for (side, slot) in links.iter_mut().enumerate() {
                    let Some(link) = slot else { continue };
                    if link.quality == Quality::Invalid {
                        continue;
                    }
                    let right = side == 1;
                    if turns
                        .limit
                        .is_some_and(|max| self.length(from, link.to, right) > max)
                    {
                        link.quality = Quality::TooLong;
                    } else if !walls.loops.is_empty()
                        && self.hit(from).stroke.is_some()
                        && self.hit(link.to).stroke.is_some()
                        && !self.clear_walls(from, link.to, right, turns, sweep, walls)?
                    {
                        link.quality = Quality::Invalid;
                    }
                }
                self.rows[row].hits[index].links = links;
            }
            // Same-line invalidation is symmetric. Both ends index the
            // same side, as the crossing direction changes on the return.
            for index in 0..self.rows[row].hits.len() {
                for (side, link) in self.rows[row].hits[index].links.into_iter().enumerate() {
                    if let Some(link) = link
                        && link.to.row == row
                        && link.quality == Quality::Invalid
                        && let Some(back) = &mut self.rows[row].hits[link.to.index].links[side]
                    {
                        back.quality = Quality::Invalid;
                    }
                }
            }
        }
        Ok(())
    }

    // The projected wall can approach a connector more closely than the
    // polygon that generated the infill. Check the actual printable chords.
    fn clear_walls(
        &mut self,
        from: Id,
        to: Id,
        right: bool,
        turns: &Turns,
        sweep: Sweep,
        walls: &WallPaths,
    ) -> Result<bool> {
        let clear = |[a, b]: Segment| {
            let edge = [sweep.object(a), sweep.object(b)];
            super::clears_walls(walls, edge, turns.line, turns.allowance)
        };
        let mut start = self.point(from);
        if self.arc(from, to, right).all(|end| {
            let edge = [start, end];
            start = end;
            clear(edge)
        }) {
            return Ok(true);
        }

        // Studio's LayerRegion::simplify_path fits solid fill as well as
        // walls. If the polygonal turn failed, try a single complete arc
        // between adjacent rows. Preserve both crossings and require the
        // projected chords to pass the same wall and material checks.
        if turns.fit_um == 0
            || 2 * i64::from(turns.fit_um) >= turns.line.width_um
            || from.row.abs_diff(to.row) != 1
        {
            return Ok(false);
        }
        let mut points = vec![self.point(from)];
        points.extend(self.arc(from, to, right));
        points.dedup();
        let reverse = from.row > to.row;
        if reverse {
            points.reverse();
        }
        let tolerance = f64::from(turns.fit_um);
        let arcs = crate::classic::wall_arcs(&points, tolerance);
        let [arc] = arcs.as_slice() else {
            return Ok(false);
        };
        if arc.start != 0 || arc.end + 1 != points.len() {
            return Ok(false);
        }
        let Some(mut path) = arc.chords(&points, tolerance) else {
            return Ok(false);
        };
        if !path
            .array_windows()
            .all(|&[a, b]| a[0] < b[0] && clear([a, b]))
            || !geometry::covers_path(&self.rings[..self.n_outer], &path)?
        {
            return Ok(false);
        }
        if reverse {
            path.reverse();
        }
        self.fitted.insert((from, to), path);
        Ok(true)
    }

    // Only the validated turns can be deposited.
    fn turn_side(&self, from: Id, to: Id) -> Option<bool> {
        self.hit(from)
            .links
            .iter()
            .enumerate()
            .find_map(|(side, link)| {
                let link = link.as_ref()?;
                (link.to == to && link.quality == Quality::Valid).then_some(side == 1)
            })
    }

    // FillMonotonic uses the same inset graph but consumes rows in region
    // order. A turn must lead directly to the chosen entry of the next row.
    fn monotonic(&self, sweep: Sweep, width_um: i64) -> ConnectedInfill {
        let mut result = ConnectedInfill {
            width_um,
            chains: vec![],
            turns: 0,
        };
        let Some(first) = self.strokes.first() else {
            return result;
        };
        // FillRectilinear::vertical_run_bottom / vertical_run_top. Follow
        // reciprocal contour links across successive strokes on the same
        // scanline before finding the row overlaps that constrain ordering.
        let mut groups = Vec::new();
        let mut start = 0;
        for (i, [a, b]) in self.strokes.array_windows().enumerate() {
            let from = a.ends[1];
            let to = b.ends[0];
            if from.row != to.row
                || self.turn_side(from, to).is_none()
                || self.turn_side(to, from).is_none()
            {
                groups.push(start..i + 1);
                start = i + 1;
            }
        }
        groups.push(start..self.strokes.len());
        let rows: Vec<_> = groups
            .iter()
            .map(|g| {
                [
                    self.strokes[g.start].anchors[0],
                    self.strokes[g.end - 1].anchors[1],
                ]
                .map(|p| sweep.object(p))
            })
            .collect();
        let endpoint = |g: usize, high: bool| {
            if high {
                self.strokes[groups[g].end - 1].ends[1]
            } else {
                self.strokes[groups[g].start].ends[0]
            }
        };
        let crossings: Vec<_> = (0..groups.len())
            .map(|g| [false, true].map(|high| sweep.object(self.point(endpoint(g, high)))))
            .collect();
        let ordered = crate::skin::traversal::schedule(
            &rows,
            width_um,
            sweep.object(first.anchors[0]),
            crate::skin::traversal::Opening::Studio(&crossings),
            |a, back, b, next| {
                let from = endpoint(a, !back);
                let to = endpoint(b, next);
                // montonous_region_path_length prices valid contour
                // links before arc fitting. Keep the free-end transfer
                // cost when only a later projection restores continuity.
                self.turn_side(from, to)
                    .filter(|_| !self.fitted.contains_key(&(from, to)))
                    .map(|side| self.length(from, to, side) as f32)
            },
        );
        let mut order = Vec::with_capacity(self.strokes.len());
        for (id, reverse) in ordered {
            let group = groups[id].clone();
            if reverse {
                order.extend(group.rev().map(|i| (i, true)));
            } else {
                order.extend(group.map(|i| (i, false)));
            }
        }
        let mut path = vec![];
        for (i, &(id, reverse)) in order.iter().enumerate() {
            let row = &self.strokes[id];
            let entry = usize::from(reverse);
            let from = row.ends[1 - entry];
            if path.is_empty() {
                path.push(row.anchors[entry]);
            }
            let next = order
                .get(i + 1)
                .map(|&(j, back)| self.strokes[j].ends[usize::from(back)]);
            let turn = next.and_then(|to| self.turn_side(from, to).map(|right| (right, to)));
            if let Some((right, to)) = turn {
                self.append_turn(&mut path, from, to, right);
                result.turns += 1;
            } else {
                path.push(row.anchors[1 - entry]);
                finish(&mut result, std::mem::take(&mut path), sweep);
            }
        }
        result
    }

    // FillRectilinear.cpp, traverse_graph_generate_polylines. Once
    // both adjacent rows are usable, a tie goes to the preceding row.
    fn prefer_next(&self, from: Id, prev: Id, next: Id) -> bool {
        let edge = self.hit(from).edge;
        // On one straight contour edge, consecutive rows have the same
        // arc length. Projecting each row and crossing independently to µm
        // can manufacture a shorter link. One grid unit is the maximum
        // difference between adjacent rounded steps of a uniform pitch.
        if !self.lattice
            && self.hit(prev).edge == edge
            && self.hit(next).edge == edge
            && (self.rows[from.row].x - self.rows[prev.row].x)
                .abs_diff(self.rows[next.row].x - self.rows[from.row].x)
                <= 1
        {
            return false;
        }
        self.length(from, next, true) < self.length(from, prev, false)
    }

    // traverse_graph_generate_polylines. A stroke consumes the whole
    // interval between its outer crossings. Only its first and last
    // inner crossings can be entered from another row.
    fn walk(
        &self,
        sweep: Sweep,
        width_um: i64,
        mut landing: Option<Landing<'_>>,
        mut returns: Option<&mut Vec<Return>>,
    ) -> ConnectedInfill {
        let mut result = ConnectedInfill {
            width_um,
            chains: Vec::new(),
            turns: 0,
        };
        let mut used = vec![false; self.strokes.len()];
        let mut right_used: Vec<_> = self
            .rows
            .iter()
            .map(|r| vec![false; r.hits.len()])
            .collect();
        for (start, stroke) in self.strokes.iter().enumerate() {
            if used[start] {
                continue;
            }
            let mut path = vec![stroke.anchors[0]];
            let mut enter = stroke.ends[0];
            loop {
                let id = self.hit(enter).stroke.unwrap();
                used[id] = true;
                let run = &self.strokes[id];
                let end = usize::from(self.hit(enter).low);
                let from = run.ends[end];
                let mut choice = None;
                let mut outside = None;
                for (side, link) in self.hit(from).links.iter().enumerate() {
                    let Some(Link { to, quality }) = *link else {
                        continue;
                    };
                    let right = side == 1;
                    let dest = self.hit(to);
                    if to.row == from.row {
                        if (to.index > from.index) == (end == 1)
                            && quality != Quality::Invalid
                            && dest.stroke.is_some_and(|s| !used[s])
                        {
                            outside = Some((to, right, quality));
                        }
                        continue;
                    }
                    // Both incident horizontal edges are consumed even
                    // when only one is selected. Store each at its left end.
                    let left = if right { from } else { to };
                    let taken = std::mem::replace(&mut right_used[left.row][left.index], true);
                    if taken || quality != Quality::Valid || !dest.stroke.is_some_and(|s| !used[s])
                    {
                        continue;
                    }
                    if choice.is_none_or(|(prev, _, _)| self.prefer_next(from, prev, to)) {
                        choice = Some((to, right, quality));
                    }
                }
                // Horizontal first. Only if neither is usable can we
                // continue on the same scanline around e.g. a hole.
                let Some((to, right, quality)) = choice.or(outside) else {
                    path.push(run.anchors[end]);
                    finish(&mut result, path, sweep);
                    break;
                };
                // Select and consume the same contour link as Studio before
                // applying the landing test. Restarting from the low end
                // of the next row would also discard its supported return.
                // A failed link exposes both original outer anchors to
                // landing and trimming. Never emit any part of that turn.
                if let Some(check) = &mut landing
                    && std::iter::once(self.point(from))
                        .chain(self.arc(from, to, right))
                        .any(|p| !(check.supported)(sweep.object(p)))
                {
                    *check.splits += 1;
                    path.push(run.anchors[end]);
                    finish(&mut result, path, sweep);
                    let dest = self.hit(to);
                    let next = &self.strokes[dest.stroke.unwrap()];
                    path = vec![next.anchors[usize::from(!dest.low)]];
                    enter = to;
                    continue;
                }
                if quality == Quality::TooLong {
                    path.push(self.point(from));
                    finish(&mut result, path, sweep);
                    path = vec![self.point(to)];
                } else {
                    if let Some(returns) = &mut returns {
                        // Record the actual chosen links, never infer them
                        // from the direction of a fitted chord. On the µm
                        // grid a hit may coincide with a contour vertex.
                        let first =
                            path.len() - usize::from(path.last() == Some(&self.point(from)));
                        for p in std::iter::once(self.point(from)).chain(self.arc(from, to, right))
                        {
                            if path.last() != Some(&p) {
                                path.push(p);
                            }
                        }
                        let dest = self.hit(to);
                        let next = &self.strokes[dest.stroke.unwrap()];
                        returns.push(Return {
                            chain: result.chains.len(),
                            first,
                            last: path.len() - 1,
                            anchors: [run.anchors[end], next.anchors[usize::from(!dest.low)]]
                                .map(|p| sweep.object(p)),
                        });
                    } else {
                        self.append_turn(&mut path, from, to, right);
                    }
                    result.turns += 1;
                }
                enter = to;
            }
        }
        result
    }
}

fn edge_distance(a: usize, b: usize, n: usize, forward: bool) -> usize {
    if forward {
        (b + n - a) % n
    } else {
        (a + n - b) % n
    }
}

fn finish(result: &mut ConnectedInfill, mut path: Vec<Point>, sweep: Sweep) {
    path.dedup();
    if path.len() > 1 {
        for p in &mut path {
            *p = sweep.object(*p);
        }
        result.chains.push(path);
    }
}

#[test]
fn straight_turns_on_either_bank_of_a_sloping_hole_break_ties_before_projection() {
    // Clockwise in the scan frame, with two parallel sloping edges.
    let hole = vec![[-3000, -900], [-3000, 100], [3000, 900], [3000, -100]];
    let compare = |last| {
        let mut graph = Graph {
            lattice: false,
            rows: [-1001, 0, last].map(|x| Row { x, hits: vec![] }).into(),
            rings: vec![hole.clone()],
            n_outer: 0,
            strokes: vec![],
            fitted: Default::default(),
        };
        graph.crossings();
        [0, 1].map(|index| {
            let [prev, from, next] = [0, 1, 2].map(|row| Id { row, index });
            assert!(graph.length(from, next, true) < graph.length(from, prev, false));
            graph.prefer_next(from, prev, next)
        })
    };
    assert_eq!(compare(1000), [false, false]);
    // A genuinely shorter turn still wins.
    assert_eq!(compare(900), [true, true]);
}

#[test]
fn fitted_solid_return_rechecks_printed_chords_and_can_be_reversed() {
    // The short wall is 319 µm from a polygonal return. Projecting
    // through the three crossings bows the return slightly away from it.
    let turn = |fit_um, wall_y, reverse, cutout| {
        let outer = vec![[-500, -600], [900, -600], [900, 600], [-500, 600]];
        let inset = vec![[-100, -5], [200, 10], [500, -5], [500, 400], [-100, 400]];
        let mut rings = vec![outer];
        if cutout {
            rings.push(vec![[75, 6], [75, 15], [125, 15], [125, 6]]);
        }
        let mut graph = Graph {
            lattice: false,
            rows: [0, 400].map(|x| Row { x, hits: vec![] }).into(),
            n_outer: rings.len(),
            rings: {
                rings.push(inset);
                rings
            },
            strokes: vec![],
            fitted: Default::default(),
        };
        graph.crossings();
        let sweep = Sweep { vertical: true };
        let wall = [[100, -600], [110, -600], [110, wall_y], [100, wall_y]];
        let walls = WallPaths {
            loops: vec![crate::Wall {
                points: wall.map(|p| sweep.object(p)).to_vec(),
                depth: 1,
                width_um: 400,
            }],
        };
        let turns = Turns {
            landing: None,
            line: Line {
                width_um: 400,
                pitch_um: 400,
            },
            max_step: 401,
            limit: None,
            allowance: 78,
            fit_um,
            same_row: true,
            monotonic: false,
        };
        let [from, to] = if reverse { [1, 0] } else { [0, 1] }.map(|row| Id { row, index: 1 });
        if !graph
            .clear_walls(from, to, !reverse, &turns, sweep, &walls)
            .unwrap()
        {
            return None;
        }
        let mut result = Vec::new();
        graph.append_turn(&mut result, from, to, !reverse);
        assert!(
            result
                .array_windows()
                .all(|edge| geometry::edges(&wall).all(|w| !geometry::closer_than(*edge, w, 320)))
        );
        Some(result)
    };
    assert!(turn(0, -314, false, false).is_none());
    let path = turn(12, -314, false, false).unwrap();
    assert_eq!(path.first(), Some(&[0, 0]));
    assert_eq!(path.last(), Some(&[400, 0]));
    assert!(path.len() > 3);
    assert_eq!(
        path,
        turn(12, -314, true, false)
            .unwrap()
            .into_iter()
            .rev()
            .collect::<Ring>()
    );
    assert!(turn(12, -312, false, false).is_none());
    assert!(turn(12, -314, false, true).is_none());
}

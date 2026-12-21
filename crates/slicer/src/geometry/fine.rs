// SPDX-License-Identifier: AGPL-3.0-only
//! Local working precision for operations whose intermediate intersections
//! affect the next offset. Adapted from Bambu Studio v02.09.02.62,
//! ClipperUtils.hpp/.cpp and ClipperOffset::AddPath (Bambu Lab,
//! Prusa Research, Angus Johnson and contributors).
mod candidate;
mod offset;
mod outline;
mod waves;
use super::{
    ClipType, ClipperOffset, EndType, JoinType, Paths64, Point, Point64, Ring, clip_paths,
    normalize, paths, scaled_paths,
};
use pipeline::Result;

const SCALE: i64 = 100;
const SAFETY: f64 = 10.;

fn object_grid(p: Point) -> Point {
    p.map(|x| (x as f64 / SCALE as f64).round() as i64)
}

fn short_edge(a: &Point64, b: &Point64, delta: f64) -> bool {
    ((a.x - b.x) as f64).powi(2) + ((a.y - b.y) as f64).powi(2) < (delta * 0.005).powi(2)
}

fn remove_short_edges(ring: &mut Vec<Point64>, delta: f64) {
    while ring.len() > 1 && short_edge(&ring[0], ring.last().unwrap(), delta) {
        ring.pop();
    }
    ring.dedup_by(|a, b| short_edge(a, b, delta));
}

fn simplify_cut(contour: &mut Ring) {
    super::restore_hole_start(contour);
    super::simplify_contour(contour, 2.5 * SCALE as f64);
}

/// Canonical 10 nm rings for hashing between geometric operations. These
/// coordinates stay opaque. Convert to the object grid before exposing
/// outlines in the preview or turning them into extrusion paths.
#[derive(Clone, Default, Hash)]
pub struct FineRegions(Vec<Ring>);

impl FineRegions {
    /// Voronoi segment sites in working units. Only trace on this grid.
    /// The resulting path coordinates must return to the object grid.
    pub(crate) fn working_rings(&self) -> &[Ring] {
        &self.0
    }
    pub(crate) fn from_normalized_ticks(rings: Vec<Ring>) -> Self {
        Self(rings)
    }
    pub(crate) fn from_regions(rings: &[Ring]) -> Self {
        FinePolygons::new(rings).grid()
    }

    /// Clipped neighbours must start with the source union's scan order.
    pub(crate) fn scan(&self) -> Result<FinePolygons> {
        super::positive_union(&self.0).map(FinePolygons)
    }

    pub(crate) fn polygons(&self) -> FinePolygons {
        FinePolygons(paths(&self.0))
    }

    pub(crate) fn bytes(&self) -> usize {
        self.0.capacity() * size_of::<Ring>()
            + self
                .0
                .iter()
                .map(|r| r.capacity() * size_of::<Point>())
                .sum::<usize>()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn simplified(self, tolerance_um: f64) -> Result<Self> {
        self.simplify_from(tolerance_um, super::scan_contours)
    }

    /// PerimeterGenerator.cpp:1392–1418. The result of the post-gap
    /// difference is a collection of ExPolygons. ExPolygon::simplify_p
    /// repeats each opening point to start the closed Douglas-Peucker split.
    pub(crate) fn simplified_fill(self, tolerance_um: f64) -> Result<Self> {
        self.simplify_from(tolerance_um, super::scan_expolygon_contours)
    }

    fn simplify_from(
        self,
        tolerance_um: f64,
        scan: fn(&[Ring]) -> Result<Vec<Ring>>,
    ) -> Result<Self> {
        if tolerance_um == 0. {
            return Ok(self);
        }
        let mut reduced = scan(&self.0)?;
        for ring in &mut reduced {
            super::simplify_contour(ring, tolerance_um * SCALE as f64);
        }
        let result = super::normalize(&reduced)?;
        // Keep the original material if a ring vanishes.
        Ok(if result.len() == self.0.len() {
            Self(result)
        } else {
            self
        })
    }

    /// Test individual signed contours in squared working units.
    pub(crate) fn retain_by_area(&mut self, keep: impl Fn(i128) -> bool) {
        self.0.retain(|ring| keep(super::twice_area(ring)));
    }

    pub(crate) fn components(&self) -> impl Iterator<Item = Self> {
        super::components(&self.0).into_iter().map(Self)
    }

    /// Lift only complete, unmodified islands of an object-grid selection.
    /// Require a unique match for the outer ring and every hole together.
    /// A trimmed island, a new hole or a component split invalidates it.
    pub(crate) fn whole_components(&self, selection: &[Ring]) -> Result<Option<Self>> {
        Ok(self.partition_components(selection)?.map(|(kept, _)| kept))
    }

    /// Keep a promoted island and its holes together. The complement
    /// comes from the same source, without a second boolean difference.
    pub(crate) fn partition_components(&self, selection: &[Ring]) -> Result<Option<(Self, Self)>> {
        let mut matches: std::collections::BTreeMap<_, _> = super::components(selection)
            .into_iter()
            .map(|component| (component, None))
            .collect();
        if matches.keys().map(Vec::len).sum::<usize>() != selection.len() {
            return Ok(None);
        }
        let mut remaining = Vec::new();
        for part in self.components() {
            let projected = part.polygons().into_regions()?;
            if projected.len() != part.working_rings().len() {
                // In particular a sub-µm hole can vanish during projection.
                return Ok(None);
            }
            let groups = super::components(&projected);
            let [group] = groups.as_slice() else {
                return Ok(None);
            };
            if let Some(slot) = matches.get_mut(group) {
                if slot.replace(part).is_some() {
                    return Ok(None);
                }
            } else {
                remaining.push(part);
            }
        }
        let Some(parts) = matches.into_values().collect::<Option<Vec<_>>>() else {
            return Ok(None);
        };
        let result = Self::combine(parts);
        // Verify the assembly too. Adjacent projected islands can merge.
        let mut expected = selection.to_vec();
        expected.sort_unstable();
        Ok((result.polygons().into_regions()? == expected)
            .then(|| (result, Self::combine(remaining))))
    }

    /// Merge disjoint islands without a new polygon operation.
    pub(crate) fn combine(parts: Vec<Self>) -> Self {
        let mut rings: Vec<_> = parts.into_iter().flat_map(|part| part.0).collect();
        rings.sort_unstable();
        Self(rings)
    }
}

/// Working geometry local to the kernel. Store the canonical representation
/// in stage outputs instead of relying on Clipper's vertex order.
pub(crate) struct FinePolygons(Paths64);

impl FinePolygons {
    pub(crate) const UNITS_PER_UM: i64 = SCALE;

    /// Union the contour strips on the working grid and rotate the
    /// padded outline back into the object frame before cleanup.
    pub(crate) fn from_sections(
        sections: &[Ring],
        restore: impl Fn(Point) -> Point,
    ) -> Result<Self> {
        let paths = clip_paths(&paths(sections), &vec![], ClipType::Union)?;
        Ok(Self(paths).safety()?.project(restore))
    }

    pub(crate) fn project(mut self, rotate: impl Fn(Point) -> Point) -> Self {
        for p in self.0.iter_mut().flatten() {
            [p.x, p.y] = rotate([p.x, p.y]);
        }
        self
    }

    /// FillRectilinear.cpp 454–490 rotates an ExPolygon. The first inset
    /// offsets its holes separately even if rounding flipped their winding
    /// (ClipperUtils::offset_expolygon_inner). Restore only known holes.
    pub(crate) fn project_bridge(mut self, rotate: impl Fn(Point) -> Point) -> Result<FineRegions> {
        let xy = |p: Point64| [p.x, p.y];
        let area = |ring: &[Point64]| {
            ring.windows(2)
                .map(|pair| super::cross(xy(ring[0]), xy(pair[0]), xy(pair[1])))
                .sum::<i128>()
        };
        let mut flipped = Vec::new();
        for (i, ring) in self.0.iter_mut().enumerate() {
            let hole = area(ring) < 0;
            for p in ring.iter_mut() {
                [p.x, p.y] = rotate(xy(*p));
            }
            if hole && area(ring) > 0 {
                ring.reverse();
                flipped.push(i);
            }
        }
        if !flipped.is_empty() {
            let fixed = super::canonical(self.0.clone());
            // If rounding collapsed, merged or crossed boundaries, keep
            // the original projection and let ordinary clipping resolve it.
            if normalize(&fixed)? == fixed {
                return Ok(FineRegions(fixed));
            }
            for i in flipped {
                self.0[i].reverse();
            }
        }
        Ok(self.grid())
    }

    /// TriangleMeshSlicer::make_expolygons closes the positive contours on
    /// the working grid. The final union also chooses the scan origin that
    /// ExPolygon::simplify_p uses for its initial Douglas–Peucker split.
    pub(crate) fn close_cuts(cuts: &[Ring], radius_um: u32) -> Result<Self> {
        let closed = offset::close(super::positive_union(cuts)?, radius_um)?;
        let work = clip_paths(&closed, &vec![], ClipType::Union)?;
        let mut rings = Vec::with_capacity(work.len());
        for path in work {
            let mut contour: Ring = path.into_iter().map(|p| [p.x, p.y]).collect();
            if contour.len() > 3 {
                simplify_cut(&mut contour);
            }
            rings.push(contour);
        }
        Ok(Self(super::positive_union(&rings)?))
    }

    /// Keep a scan's intersection topology until its links refer to
    /// particular edges. Project the whole graph together afterwards.
    pub(crate) fn into_working_rings(self) -> Vec<Ring> {
        super::canonical(self.0)
    }

    /// Keep the original order for offsetting but reject intersecting
    /// outlines or holes that would change under the positive winding rule.
    pub(crate) fn preserves_boundaries(&self) -> Result<bool> {
        let rings = super::canonical(self.0.clone());
        Ok(normalize(&rings)? == rings)
    }

    pub(crate) fn grid(self) -> FineRegions {
        FineRegions(self.into_working_rings())
    }

    /// PerimeterGenerator::process_classic subtracts the footprint of each
    /// accepted extrusion *run*. ExtrusionPath::polygons_covered_by_width
    /// uses square joins, open butt ends and a 0.1 µm safety allowance.
    /// Round end caps here would eat into the adjacent fill at every turn
    /// where the gap width changes. Physical bead validation is separate.
    pub(crate) fn gap_footprint(points: &[Point], width_um: i64) -> Result<Vec<Ring>> {
        Self::covered_by_runs([points], width_um as f64)?.into_regions()
    }

    /// The same open-stroke rule applies to row spacing for monotonic
    /// residuals. Union the footprints before snapping the resulting cut.
    pub(crate) fn covered_by_runs<'a>(
        runs: impl IntoIterator<Item = &'a [Point]>,
        width_um: f64,
    ) -> Result<Self> {
        let radius = width_um * SCALE as f64 / 2. + SAFETY;
        let mut offset = ClipperOffset::new(0., 0., false, false);
        for points in runs {
            let mut path: Vec<_> = points
                .iter()
                .map(|&[x, y]| Point64::new(x * SCALE, y * SCALE))
                .collect();
            path.dedup_by(|a, b| short_edge(a, b, radius));
            offset.add_path(&path, JoinType::Square, EndType::Butt);
        }
        let mut out = vec![];
        offset.execute(radius, &mut out);
        if offset.error_code() != 0 {
            return Err("Gap footprint offset failed".into());
        }
        Ok(Self(out))
    }

    pub(crate) fn from_grids<'a>(grids: impl Iterator<Item = &'a FineRegions>) -> Self {
        Self(scaled_paths(grids.flat_map(FineRegions::working_rings), 1))
    }

    /// Keep adjacent boundaries separate until the margin has been applied.
    pub(crate) fn append(&mut self, other: Self) {
        self.0.extend(other.0);
    }

    pub(crate) fn group_margin(self) -> Result<Self> {
        offset::group_margin(self.0).map(Self)
    }

    pub(crate) fn new(rings: &[Ring]) -> Self {
        Self::from_rings(rings)
    }

    pub(crate) fn from_rings<'a>(rings: impl IntoIterator<Item = &'a Ring>) -> Self {
        Self(scaled_paths(rings, SCALE))
    }

    pub(crate) fn into_regions(self) -> Result<Vec<Ring>> {
        self.projected_regions()
    }

    pub(crate) fn projected_regions(&self) -> Result<Vec<Ring>> {
        let rings: Vec<_> = self
            .0
            .iter()
            .map(|path| path.iter().map(|p| object_grid([p.x, p.y])).collect())
            .collect();
        normalize(&rings)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn intersection(&self, clip: &Self) -> Result<Self> {
        clip_paths(&self.0, &clip.0, ClipType::Intersection).map(Self)
    }

    /// The bridge direction vote samples every vertex of this intersection.
    /// Resolve shared-edge scan events while both operands are still available.
    pub(crate) fn candidate_intersection(&self, source: &Self) -> Result<Self> {
        let mut clipped = self.intersection(source)?;
        candidate::restore(&self.0, &source.0, &mut clipped.0);
        Ok(clipped)
    }

    pub(crate) fn difference(&self, clip: &Self) -> Result<Self> {
        clip_paths(&self.0, &clip.0, ClipType::Difference).map(Self)
    }

    pub(crate) fn union(&self, other: &Self) -> Result<Self> {
        clip_paths(&self.0, &other.0, ClipType::Union).map(Self)
    }

    pub(crate) fn safety(&self) -> Result<Self> {
        self.offset(SAFETY)
    }

    pub(crate) fn close(&self) -> Result<Self> {
        self.safety()?.offset(-SAFETY)
    }

    /// Close a bridge mask in its supplied contour order.
    pub(crate) fn miter_close(self) -> Result<Self> {
        offset::miter_close(self.0).map(Self)
    }

    pub(crate) fn grow(&self, um: f64) -> Result<Self> {
        self.offset(um * SCALE as f64)
    }

    /// Classic wall centres and the fill opening use the same Clipper 6
    /// miter rule as slice closing, retaining normals on shallow corners.
    pub(crate) fn miter(&self, um: f64) -> Result<Self> {
        offset::miter(&self.0, um * SCALE as f64).map(Self)
    }

    /// PrintObject::discover_vertical_shells. Open narrow solid regions,
    /// fill short sparse gaps and retain 20% expansion. Combining the
    /// outward passes avoids snapping the tip of a taper between offsets.
    pub(crate) fn shell(&self, spacing_um: f64) -> Result<Self> {
        offset::shell(&self.0, spacing_um).map(Self)
    }

    // ClipperUtils.cpp, clip_clipper_polygons_with_subject_bbox. Keep the
    // neighbours of every vertex in the box plus any possible corner crossing.
    // Evaluate the reduced ring in scan order, including its closing edge.
    pub(crate) fn adjacent(&self, subject: &FineRegions) -> Self {
        let part = subject.working_rings();
        let Some(&first) = part.iter().flatten().next() else {
            return Self(vec![]);
        };
        let (mut lo, mut hi) = (first, first);
        for p in part.iter().flatten() {
            for i in 0..2 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        // Use SCALED_EPSILON (0.1 µm) on the same grid as the neighbouring cuts.
        lo = lo.map(|v| v - SAFETY as i64);
        hi = hi.map(|v| v + SAFETY as i64);
        let sides = |p: Point64| {
            let (x, y) = (p.x, p.y);
            (x < lo[0]) as u8
                | ((x > hi[0]) as u8) << 1
                | ((y < lo[1]) as u8) << 2
                | ((y > hi[1]) as u8) << 3
        };
        let mut result = vec![];
        for src in &self.0 {
            if src.len() < 3 {
                continue;
            }
            let last = src[src.len() - 1];
            let mut prev = sides(last);
            let mut here = sides(src[0]);
            let mut reduced = vec![];
            for pair in src.windows(2) {
                let next = sides(pair[1]);
                if (prev & here & next) == 0 {
                    reduced.push(pair[0]);
                    prev = here;
                }
                here = next;
            }
            if let Some(&first) = reduced.first()
                && (prev & here & sides(first)) == 0
            {
                reduced.push(last);
            }
            if reduced.len() >= 3 {
                result.push(reduced);
            }
        }
        Self(result)
    }

    pub(crate) fn grow_scan(self, um: f64) -> Result<Self> {
        self.offset_scan(um * SCALE as f64)
    }

    pub(crate) fn safety_scan(self) -> Result<Self> {
        self.offset_scan(SAFETY)
    }

    /// ClipperUtils raw_offset. The input is already in Clipper scan order.
    /// Offset each boundary independently, in its own winding direction,
    /// then combine the results with the non-zero fill rule. Reduced
    /// adjacent contours may overlap outside the subject box. Grouping
    /// their offsets, or normalizing first, can erase a bridge bank.
    fn offset_scan(self, delta: f64) -> Result<Self> {
        use clipper2_rust::{Clipper64, FillRule, is_positive};
        let mut clip = Clipper64::new();
        for mut ring in self.0 {
            let outer = is_positive(&ring);
            remove_short_edges(&mut ring, delta);
            if ring.len() < 3 {
                continue;
            }
            let mut offset = ClipperOffset::new(3., 0., false, !outer);
            offset.add_path(&ring, JoinType::Miter, EndType::Polygon);
            let mut out = vec![];
            offset.execute(if outer { delta } else { -delta }, &mut out);
            if offset.error_code() != 0 {
                return Err("Adjacent ring offset failed".into());
            }
            clip.add_subject(&out);
        }
        let mut work = vec![];
        if !clip.execute(ClipType::Union, FillRule::NonZero, &mut work, None) {
            return Err("Adjacent ring union failed".into());
        }
        Ok(Self(work))
    }

    fn offset(&self, delta: f64) -> Result<Self> {
        let join = JoinType::Miter;
        let mut offset = ClipperOffset::new(3., 0., false, false);
        let mut result = vec![];
        // ClipperUtils sets ShortestEdgeLength to 0.5% of the offset.
        // On very narrow slivers even one such edge can produce a long
        // artificial miter. Walk from the start of the sweep, including
        // the implicit closing edge.
        let min = delta.abs() * 0.005;
        if min > 1. {
            let mut work = clip_paths(&self.0, &vec![], ClipType::Union)?;
            for ring in &mut work {
                remove_short_edges(ring, delta);
            }
            work.retain(|p| p.len() >= 3);
            offset.add_paths(&work, join, EndType::Polygon);
        } else {
            offset.add_paths(&self.0, join, EndType::Polygon);
        }
        offset.execute(delta, &mut result);
        if offset.error_code() != 0 {
            return Err("Fine polygon offset failed".into());
        }
        Ok(Self(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rotate_45([x, y]: Point) -> Point {
        let scale = std::f64::consts::FRAC_1_SQRT_2;
        [(x + y) as f64, (y - x) as f64].map(|v| (v * scale).round() as i64)
    }

    fn bridge_square(hole: Ring) -> FinePolygons {
        let mut rings = vec![vec![
            [-400_000, -400_000],
            [400_000, -400_000],
            [400_000, 400_000],
            [-400_000, 400_000],
        ]];
        if !hole.is_empty() {
            rings.push(hole);
        }
        FinePolygons(paths(&rings))
    }

    #[test]
    fn bridge_rotation_keeps_a_thin_hole_through_both_insets() {
        // Studio 02.09.02.62, 400 µm pitch. Intersections on Y=300 in
        // working units. Shifting the last vertex by one tick avoids the flip.
        let crossings = |area: &FinePolygons| {
            let mut xs: Vec<_> = crate::geometry::clip_segments(
                &super::super::canonical(area.0.clone()),
                std::iter::once([[-600_000, 300], [600_000, 300]]),
                true,
            )
            .unwrap()
            .into_iter()
            .flatten()
            .map(|p| p[0])
            .collect();
            xs.sort_unstable();
            xs
        };
        let probe = |hole| {
            let rotated = bridge_square(hole).project_bridge(rotate_45).unwrap();
            let outer = rotated.polygons().grow(-20.).unwrap();
            let inner = outer.grow(-180.).unwrap();
            (crossings(&outer), crossings(&inner))
        };
        assert_eq!(
            probe(vec![]),
            (vec![-562557, 562557], vec![-537101, 537101])
        );
        assert_eq!(
            probe(vec![[0, 0], [5, 1000], [1, 170]]),
            (
                vec![-562557, -2538, 3145, 562557],
                vec![-537101, -28094, 28724, 537101],
            )
        );
        assert_eq!(
            probe(vec![[0, 0], [5, 1000], [2, 170]]),
            (
                vec![-562557, -2539, 3142, 562557],
                vec![-537101, -28122, 28687, 537101],
            )
        );
    }

    #[test]
    fn bridge_rotation_does_not_reverse_ambiguous_holes() {
        for hole in [
            vec![[0, 0], [1, 310], [1, 155]],           // collapsed
            vec![[0, 0], [5, 1000], [1, 170], [1, 30]], // self-crossing after rounding
        ] {
            let before = bridge_square(hole.clone()).project(rotate_45).grid();
            let after = bridge_square(hole).project_bridge(rotate_45).unwrap();
            assert_eq!(before.working_rings(), after.working_rings());
        }
    }

    #[test]
    fn lifting_whole_islands_preserves_holes_and_rejects_partial_matches() {
        let outer = vec![[0, 0], [4000, 0], [4000, 4000], [0, 4000]];
        let hole = vec![[500, 500], [500, 3500], [3500, 3500], [3500, 500]];
        let island = vec![[1000, 1000], [2000, 1000], [2000, 2000], [1000, 2000]];
        let shifted = FinePolygons::new(&[outer.clone(), hole.clone(), island])
            .project(|[x, y]| [x + 37, y - 21])
            .grid();
        let wanted = vec![outer.clone(), hole.clone()];
        let part = shifted.whole_components(&wanted).unwrap().unwrap();
        assert_eq!(part.polygons().into_regions().unwrap(), wanted);
        assert!(
            part.working_rings()
                .iter()
                .flatten()
                .all(|p| p[0].rem_euclid(SCALE) == 37)
        );
        assert!(
            shifted
                .whole_components(std::slice::from_ref(&outer))
                .unwrap()
                .is_none()
        );
        // A 0.4 µm slit disappears in projection. An outer-only subset
        // does not prove that the original slit is still part of the mask.
        let slit = vec![[500, 500], [500, 3500], [501, 3500], [501, 500]];
        let narrow = FinePolygons::new(&[outer.clone(), slit])
            .project(|[x, y]| {
                [
                    match x {
                        50_000 => 49_980,
                        50_100 => 50_020,
                        _ => x,
                    },
                    y,
                ]
            })
            .grid();
        assert_eq!(
            narrow.polygons().into_regions().unwrap(),
            std::slice::from_ref(&outer)
        );
        assert!(
            narrow
                .whole_components(std::slice::from_ref(&outer))
                .unwrap()
                .is_none()
        );
        let mut trimmed = hole;
        trimmed[0][0] += 1;
        assert!(
            shifted
                .whole_components(&[outer, trimmed])
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn post_gap_simplification_starts_at_the_expolygon_hole_opening() {
        let outer = vec![
            [-800000, -800000],
            [800000, -800000],
            [800000, 800000],
            [-800000, 800000],
        ];
        let mut hole = vec![
            [0, 1000],
            [0, 200000],
            [400000, 200000],
            [400000, 0],
            [600, 0],
        ];
        // Clipper 6.2.9 BuildResult2, then ExPolygon::simplify_p.
        let expected = vec![[600, 0], [0, 200000], [400000, 200000], [400000, 0]];
        let expected = super::super::normalize(&[outer.clone(), expected]).unwrap();
        for _ in 0..hole.len() {
            let cut = FineRegions(vec![outer.clone(), hole.clone()]);
            assert_eq!(cut.clone().simplified_fill(12.5).unwrap().0, expected);
            assert_eq!(cut.clone().simplified_fill(0.).unwrap().0, cut.0);
            hole.rotate_left(1);
        }
    }

    #[test]
    fn horizontal_hole_minimum_opens_at_the_left_end_before_simplification() {
        // A 1 µm chamfer below the 2.5 µm simplification threshold.
        // Clipper 6.2.9 keeps [40, 0] while removing [0, 100].
        let mut hole = vec![[0, 100], [0, 2000], [4000, 2000], [4000, 0], [40, 0]];
        simplify_cut(&mut hole);
        assert_eq!(hole, [[40, 0], [0, 2000], [4000, 2000], [4000, 0]]);

        let mut exterior = vec![[4000, 100], [4000, 2000], [0, 2000], [0, 0], [3960, 0]];
        simplify_cut(&mut exterior);
        assert_eq!(exterior, [[4000, 100], [4000, 2000], [0, 2000], [0, 0]]);
    }

    #[test]
    fn closing_preserves_a_new_crossing_until_after_intersection() {
        // Checked with Studio's Clipper 6.2.9 on a sloping shoulder.
        // Snapping before clipping leaves an uninterrupted 3.37 mm edge.
        let mut ring = vec![
            [0, 0],
            [4000, 0],
            [4000, 4800],
            [3650, 5100],
            [400, 4200],
            [0, 4200],
        ];
        let expected = vec![
            [0, 0],
            [4000, 0],
            [4000, 4800],
            [3650, 5100],
            [1810, 4590],
            [400, 4200],
            [0, 4200],
        ];
        for _ in 0..ring.len() {
            let material = FinePolygons::new(std::slice::from_ref(&ring));
            let closed = material.close().unwrap();
            let cut = closed
                .intersection(&material)
                .unwrap()
                .into_regions()
                .unwrap();
            assert_eq!(cut.as_slice(), std::slice::from_ref(&expected));
            ring.rotate_left(1);
        }
    }

    #[test]
    fn a_short_spike_cannot_set_the_slope_of_a_large_offset() {
        let thin = vec![
            [0, 0],
            [2000, 0],
            [2000, 2000],
            [1000, 2000],
            [999, 2001],
            [0, 2000],
        ];
        let square = vec![[0, 0], [2000, 0], [2000, 2000], [0, 2000]];
        let grow = |ring| {
            FinePolygons::new(&[ring])
                .grow(500.)
                .unwrap()
                .into_regions()
                .unwrap()
        };
        assert_eq!(grow(thin), grow(square));
    }
}
